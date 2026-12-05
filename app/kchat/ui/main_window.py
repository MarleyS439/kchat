"""Janela principal do KChat."""
from __future__ import annotations

import os
import shutil
import subprocess
import time
from typing import Dict, List, Optional

from PyQt6.QtCore import QEvent, QProcess, QSettings, QSize, QStringListModel, Qt, QTimer, pyqtSignal
from PyQt6.QtGui import QAction, QCloseEvent, QIcon, QKeySequence
from PyQt6.QtWidgets import (
    QApplication, QCompleter, QFileDialog, QHBoxLayout, QLabel, QLineEdit, QListWidget, QListWidgetItem,
    QMainWindow, QMenu, QMessageBox, QProgressBar, QSplitter, QSystemTrayIcon, QToolButton, QVBoxLayout, QWidget,
)

from kchat import APP_ID, APP_NAME, APP_VERSION, ICON_PATH, IS_TEST, autostart, media
from kchat.bluetooth import (
    STATE_BLOCKED, STATE_NO_ADAPTER, STATE_NO_SERVICE, STATE_OFF, STATE_ON, BluetoothMonitor,
)
from kchat.core_process import CoreClient
from kchat.i18n import _, ngettext
from kchat.messages import Message, MessageStore, RoomModel
from kchat.ui import theme
from kchat.ui.dialogs import Banner, JoinChannelDialog, NewChatDialog, SendFileDialog, SettingsDialog
from kchat.ui.globe import GlobeWindow
from kchat.ui.message_view import MessageView

ROLE_KEY = Qt.ItemDataRole.UserRole + 10
ROLE_PERSON = Qt.ItemDataRole.UserRole + 11

SLASH_COMMANDS = [
    "/mesh", "/net", "/j", "/tp", "/nick", "/dm", "/chat", "/close", "/npub", "/who", "/relays", "/relay",
    "/globe", "/blescan", "/tor", "/pow", "/fav", "/block", "/unblock", "/files", "/accept", "/reject",
    "/clear", "/slap", "/help",
]
MAX_INPUT_CHARS = 4000


def _kind_icon(kind: str) -> QIcon:
    return {
        "mesh": theme.icon("network-bluetooth", "preferences-system-bluetooth", "bluetooth"),
        "ble_dm": theme.icon("im-user", "user-identity"),
        "nostr_dm": theme.icon("im-user-online", "im-user", "user-identity"),
        "geo": theme.icon("globe", "applications-internet", "internet-services"),
    }.get(kind, theme.icon("dialog-messages"))


class ChatInput(QLineEdit):
    """Campo de mensagem com histórico (↑/↓) e autocompletar de comandos."""

    image_pasted = pyqtSignal(object)  # QImage
    escape_pressed = pyqtSignal()

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setMaxLength(MAX_INPUT_CHARS)
        self.setClearButtonEnabled(True)
        self._history: List[str] = []
        self._hist_idx: Optional[int] = None
        completer = QCompleter(QStringListModel(SLASH_COMMANDS), self)
        completer.setCaseSensitivity(Qt.CaseSensitivity.CaseInsensitive)
        completer.setCompletionMode(QCompleter.CompletionMode.PopupCompletion)
        self.setCompleter(completer)

    def remember(self, text: str):
        if text and (not self._history or self._history[-1] != text):
            self._history.append(text)
            del self._history[:-100]
        self._hist_idx = None

    def keyPressEvent(self, e):
        if e.matches(QKeySequence.StandardKey.Paste):
            md = QApplication.clipboard().mimeData()
            if md is not None and md.hasImage() and not md.hasText():
                self.image_pasted.emit(QApplication.clipboard().image())
                return
        if e.key() == Qt.Key.Key_Escape:
            self.escape_pressed.emit()
        popup = self.completer().popup()
        if popup and popup.isVisible():
            return super().keyPressEvent(e)
        if e.key() == Qt.Key.Key_Up and self._history:
            self._hist_idx = len(self._history) - 1 if self._hist_idx is None else max(0, self._hist_idx - 1)
            self.setText(self._history[self._hist_idx])
            return
        if e.key() == Qt.Key.Key_Down and self._hist_idx is not None:
            self._hist_idx += 1
            if self._hist_idx >= len(self._history):
                self._hist_idx = None
                self.clear()
            else:
                self.setText(self._history[self._hist_idx])
            return
        super().keyPressEvent(e)


class MainWindow(QMainWindow):
    def __init__(self):
        super().__init__()
        self.setWindowTitle(APP_NAME)
        self.setWindowIcon(QIcon(ICON_PATH) if os.path.exists(ICON_PATH) else theme.icon("dialog-messages"))
        self.resize(1180, 760)
        # Normal mantém o arquivo da 1.0 (~/.config/KChat/KChat.conf); a de teste usa outro.
        self.settings = QSettings("KChat", APP_ID if IS_TEST else "KChat")
        self.prefs = {
            "notify": self.settings.value("prefs/notify", True, type=bool),
            "tray": self.settings.value("prefs/tray", False, type=bool),
            "tray_icon": self.settings.value("prefs/tray_icon", "symbolic", type=str),
        }
        self.state: dict = {}
        self.unread: Dict[str, int] = {}
        self._rooms_signature = None
        self._people_signature = None
        self._quitting = False
        self._last_file_saved = ""
        self._dismissed_files: set = set()
        self._bt_state = ""
        self._pending_switch: Optional[tuple] = None   # (sala, instante) até o núcleo confirmar
        self._recorder = None          # VoiceRecorder (criado no primeiro uso)
        self._player = None            # AudioPlayer
        self._rx_last = 0.0
        self.globe: Optional[GlobeWindow] = None   # criado no primeiro uso
        self._globe_signature = None
        self._settings_dlg: Optional[SettingsDialog] = None     # enquanto estiver aberto
        self.setAcceptDrops(True)
        media.cleanup_outgoing()

        self.model = RoomModel(self)
        self.store = MessageStore(self.model)

        self._build_ui()
        self._build_actions()
        self._build_tray()

        self.core = CoreClient(self)
        self.core.connected.connect(self._on_core_connected)
        self.core.disconnected.connect(self._on_core_disconnected)
        self.core.fatal.connect(self._on_core_fatal)
        self.core.already_running.connect(self._on_already_running)
        self.core.state_changed.connect(self._on_state)
        self.core.messages_received.connect(self._on_messages)
        self.core.note_received.connect(self._on_note)
        self.core.dm_alert.connect(self._on_dm_alert)
        self.core.file_saved.connect(self._on_file_saved)
        self.core.room_cleared.connect(self.store.clear)
        self.core.blescan_result.connect(self._on_blescan)
        self.core.transfer_update.connect(self._on_transfer)
        self.core.globe_data.connect(self._on_globe_data)
        self.view.play_requested.connect(self._play_audio)

        self.bt = BluetoothMonitor(self)
        self.bt.state_changed.connect(self._on_bt_state)

        self._restore_geometry()
        self._set_connecting()
        QTimer.singleShot(0, self._startup)

    # ================================================================ UI
    def _build_ui(self):
        splitter = QSplitter(Qt.Orientation.Horizontal)
        self.splitter = splitter

        # ---- Barra lateral: identidade + salas
        side = QWidget()
        sl = QVBoxLayout(side)
        sl.setContentsMargins(8, 8, 4, 8)
        sl.setSpacing(6)

        me = QHBoxLayout()
        self.avatar = QLabel()
        self.avatar.setFixedSize(36, 36)
        self.avatar.setAlignment(Qt.AlignmentFlag.AlignCenter)
        me.addWidget(self.avatar)
        names = QVBoxLayout()
        names.setSpacing(0)
        self.nick_lbl = QLabel("…")
        f = self.nick_lbl.font()
        f.setBold(True)
        f.setPointSizeF(f.pointSizeF() * 1.1)
        self.nick_lbl.setFont(f)
        names.addWidget(self.nick_lbl)
        self.me_sub = QLabel(_("Starting…"))
        self.me_sub.setEnabled(False)
        names.addWidget(self.me_sub)
        me.addLayout(names, 1)
        self.settings_btn = QToolButton()
        self.settings_btn.setIcon(theme.icon("configure", "preferences-system"))
        self.settings_btn.setToolTip(_("Settings"))
        self.settings_btn.setAutoRaise(True)
        self.settings_btn.clicked.connect(self._open_settings)
        me.addWidget(self.settings_btn)
        sl.addLayout(me)

        btns = QHBoxLayout()
        self.join_btn = QToolButton()
        self.join_btn.setText(_("Channel"))
        self.join_btn.setIcon(theme.icon("list-add"))
        self.join_btn.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        self.join_btn.setToolTip(_("Join an internet channel or go back to Bluetooth"))
        self.join_btn.clicked.connect(self._join_dialog)
        btns.addWidget(self.join_btn)
        self.dm_btn = QToolButton()
        self.dm_btn.setText(_("Chat"))
        self.dm_btn.setIcon(theme.icon("im-user", "user-identity"))
        self.dm_btn.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        self.dm_btn.setToolTip(_("New private chat"))
        self.dm_btn.clicked.connect(self._new_chat_dialog)
        btns.addWidget(self.dm_btn)
        self.globe_btn = QToolButton()
        self.globe_btn.setText(_("Globe"))
        self.globe_btn.setIcon(theme.icon("globe", "applications-internet", "internet-services"))
        self.globe_btn.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        self.globe_btn.setToolTip(_("See the relay regions on a 3D globe and pick one (Ctrl+G or /globe)"))
        self.globe_btn.clicked.connect(self._open_globe)
        btns.addWidget(self.globe_btn)
        btns.addStretch()
        sl.addLayout(btns)

        self.rooms = QListWidget()
        self.rooms.setIconSize(QSize(22, 22))
        self.rooms.setSpacing(1)
        self.rooms.itemClicked.connect(self._on_room_clicked)
        self.rooms.setContextMenuPolicy(Qt.ContextMenuPolicy.CustomContextMenu)
        self.rooms.customContextMenuRequested.connect(self._room_menu)
        sl.addWidget(self.rooms, 1)
        splitter.addWidget(side)

        # ---- Centro: cabeçalho, avisos, mensagens, campo de texto
        center = QWidget()
        cl = QVBoxLayout(center)
        cl.setContentsMargins(4, 8, 4, 8)
        cl.setSpacing(6)

        head = QHBoxLayout()
        self.room_icon = QLabel()
        head.addWidget(self.room_icon)
        titles = QVBoxLayout()
        titles.setSpacing(0)
        self.room_title = QLabel("")
        tf = self.room_title.font()
        tf.setBold(True)
        tf.setPointSizeF(tf.pointSizeF() * 1.2)
        self.room_title.setFont(tf)
        titles.addWidget(self.room_title)
        self.room_sub = QLabel("")
        self.room_sub.setEnabled(False)
        titles.addWidget(self.room_sub)
        head.addLayout(titles, 1)
        self.people_btn = QToolButton()
        self.people_btn.setIcon(theme.icon("system-users", "user-group-properties", "im-user"))
        self.people_btn.setCheckable(True)
        self.people_btn.setAutoRaise(True)
        self.people_btn.setToolTip(_("Show people (Ctrl+P)"))
        self.people_btn.toggled.connect(self._toggle_people)
        head.addWidget(self.people_btn)
        cl.addLayout(head)

        self.banner_bt = Banner()
        self.banner_core = Banner()
        self.banner_file = Banner()
        self.banner_misc = Banner()
        for b in (self.banner_core, self.banner_bt, self.banner_file, self.banner_misc):
            cl.addWidget(b)

        self.view = MessageView(self.model)
        self.view.reply_requested.connect(self._reply_to)
        self.view.dm_requested.connect(self._dm_from_message)
        cl.addWidget(self.view, 1)

        inp = QHBoxLayout()
        self.attach_btn = QToolButton()
        self.attach_btn.setIcon(theme.icon("mail-attachment", "document-open"))
        self.attach_btn.setToolTip(_("Send a photo, audio or file via Bluetooth (up to 2 MB)"))
        self.attach_btn.setAutoRaise(True)
        self.attach_btn.clicked.connect(self._pick_file)
        inp.addWidget(self.attach_btn)
        self.mic_btn = QToolButton()
        self.mic_btn.setIcon(theme.icon("audio-input-microphone", "media-record"))
        self.mic_btn.setToolTip(_("Record a voice message (up to {seconds} s). "
                                  "Click again to send; Esc cancels.").format(seconds=media.VOICE_MAX_SECONDS))
        self.mic_btn.setAutoRaise(True)
        self.mic_btn.setCheckable(True)
        self.mic_btn.clicked.connect(self._toggle_recording)
        self.mic_btn.setVisible(media.multimedia_available())
        inp.addWidget(self.mic_btn)
        self.rec_lbl = QLabel()
        self.rec_lbl.setStyleSheet(f"color: {theme.NEGATIVE}; font-weight: bold;")
        self.rec_lbl.hide()
        inp.addWidget(self.rec_lbl)
        self.input = ChatInput()
        self.input.image_pasted.connect(self._paste_image)
        self.input.escape_pressed.connect(self._cancel_recording)
        self.input.returnPressed.connect(self._send)
        self.input.textChanged.connect(self._update_counter)
        inp.addWidget(self.input, 1)
        self.counter = QLabel("")
        self.counter.setEnabled(False)
        inp.addWidget(self.counter)
        self.send_btn = QToolButton()
        self.send_btn.setIcon(theme.icon("document-send", "mail-send"))
        self.send_btn.setToolTip(_("Send (Enter)"))
        self.send_btn.clicked.connect(self._send)
        inp.addWidget(self.send_btn)
        cl.addLayout(inp)
        splitter.addWidget(center)

        # ---- Direita: pessoas
        people = QWidget()
        pl = QVBoxLayout(people)
        pl.setContentsMargins(4, 8, 8, 8)
        self.people_title = QLabel(_("People"))
        pf = self.people_title.font()
        pf.setBold(True)
        self.people_title.setFont(pf)
        pl.addWidget(self.people_title)
        self.people = QListWidget()
        self.people.itemDoubleClicked.connect(self._person_activated)
        self.people.setContextMenuPolicy(Qt.ContextMenuPolicy.CustomContextMenu)
        self.people.customContextMenuRequested.connect(self._person_menu)
        pl.addWidget(self.people, 1)
        self.people_hint = QLabel(_("Double-click to chat in private."))
        self.people_hint.setWordWrap(True)
        self.people_hint.setEnabled(False)
        pl.addWidget(self.people_hint)
        self.people_panel = people
        splitter.addWidget(people)

        splitter.setStretchFactor(0, 0)
        splitter.setStretchFactor(1, 1)
        splitter.setStretchFactor(2, 0)
        splitter.setSizes([250, 700, 220])
        splitter.setCollapsible(1, False)
        self.setCentralWidget(splitter)

        # ---- Barra de status
        self.st_bt = QLabel()
        self.st_net = QLabel()
        self.st_tor = QLabel()
        self.rx_lbl = QLabel()
        self.rx_bar = QProgressBar()
        self.rx_bar.setMaximumWidth(140)
        self.rx_bar.setMaximumHeight(14)
        self.rx_bar.setTextVisible(False)
        for w in (self.rx_lbl, self.rx_bar):
            w.hide()
            self.statusBar().addPermanentWidget(w)
        self._rx_timer = QTimer(self)
        self._rx_timer.setInterval(3000)
        self._rx_timer.timeout.connect(self._rx_check_stale)
        for w in (self.st_bt, self.st_net, self.st_tor):
            self.statusBar().addPermanentWidget(w)

    def _build_actions(self):
        def act(text, shortcut, slot, icon_name=None):
            a = QAction(text, self)
            if icon_name:
                a.setIcon(theme.icon(icon_name))
            a.setShortcut(QKeySequence(shortcut))
            a.triggered.connect(slot)
            self.addAction(a)
            return a

        menu = self.menuBar().addMenu("&KChat")
        menu.addAction(act(_("Join Channel…"), "Ctrl+J", self._join_dialog, "list-add"))
        menu.addAction(act(_("New Private Chat…"), "Ctrl+N", self._new_chat_dialog, "im-user"))
        menu.addAction(act(_("Relay Globe…"), "Ctrl+G", self._open_globe, "globe"))
        menu.addAction(act(_("Scan for Bluetooth Devices"), "Ctrl+B", self._blescan, "network-bluetooth"))
        menu.addSeparator()
        menu.addAction(act(_("Settings…"), "Ctrl+,", self._open_settings, "configure"))
        menu.addSeparator()
        menu.addAction(act(_("Quit"), "Ctrl+Q", self.quit_app, "application-exit"))

        view = self.menuBar().addMenu(_("&View"))
        view.addAction(act(_("Previous Room"), "Ctrl+PgUp", lambda: self._cycle_room(-1), "go-up"))
        view.addAction(act(_("Next Room"), "Ctrl+PgDown", lambda: self._cycle_room(1), "go-down"))
        self.people_act = act(_("Show People"), "Ctrl+P", lambda: self.people_btn.toggle(), "system-users")
        view.addAction(self.people_act)
        view.addAction(act(_("Clear Room Messages"), "Ctrl+L", self._clear_room, "edit-clear-history"))

        helpm = self.menuBar().addMenu(_("&Help"))
        helpm.addAction(act(_("Commands"), "F1", lambda: self.core.command("help", self._show_result_note), "help-contents"))
        helpm.addAction(act(_("Open Bluetooth Log (Diagnostics)"), "", self._open_debug_log, "text-x-log"))
        helpm.addAction(act(_("About KChat"), "", self._about, "help-about"))

    def _build_tray(self):
        self.tray = None
        if not QSystemTrayIcon.isSystemTrayAvailable():
            return
        self.tray = QSystemTrayIcon(self._tray_icon(self.prefs["tray_icon"]), self)
        self.tray.setToolTip(APP_NAME)
        menu = QMenu()
        menu.addAction(_("Show KChat"), self.show_and_raise)
        menu.addSeparator()
        menu.addAction(theme.icon("application-exit"), _("Quit"), self.quit_app)
        self.tray.setContextMenu(menu)
        self.tray.activated.connect(
            lambda reason: self.show_and_raise() if reason == QSystemTrayIcon.ActivationReason.Trigger else None
        )
        self.tray.setVisible(self.prefs["tray"])

    def _tray_icon(self, style: str) -> QIcon:
        if style == "color":
            return self.windowIcon()
        # Pelo nome (e não pelo arquivo), para o Plasma pintar o ícone com a cor do painel.
        # Sem instalar (rodando do código-fonte), fica o ícone colorido.
        symbolic = theme.icon(f"{APP_ID}-symbolic")
        return self.windowIcon() if symbolic.isNull() else symbolic

    # ============================================================ startup
    def start_in_background(self, tries: int = 30):
        """Ao iniciar com o sistema: só na bandeja, sem abrir a janela.

        O KChat pode começar antes do painel do Plasma; espera a bandeja aparecer por até 30 s.
        Sem bandeja (ou com ela desligada), abre minimizado, para não ficar inacessível.
        """
        if self.isVisible():
            return      # a pessoa abriu a janela nesse meio-tempo
        if self.prefs["tray"]:
            if self.tray is None:
                self._build_tray()
            if self.tray is not None:
                return
            if tries > 0:
                QTimer.singleShot(1000, lambda: self.start_in_background(tries - 1))
                return
        self.showMinimized()

    def _startup(self):
        self.bt.start()
        self._check_conflicts()
        self.core.start()

    def _check_conflicts(self):
        """O kbitchat de terminal usa o mesmo Bluetooth: os dois juntos brigam pelo adaptador."""
        if shutil.which("pgrep") is None:
            return
        try:
            r = subprocess.run(["pgrep", "-x", "kbitchat"], capture_output=True, timeout=2)
        except (OSError, subprocess.SubprocessError):
            return
        if r.returncode == 0:
            self.banner_misc.show_message(
                _("An old copy of kbitchat is open. It uses the same Bluetooth adapter, so close it "
                  "(the terminal mode is now: kchat --no-ui)."),
                "warning",
            )

    def _restore_geometry(self):
        g = self.settings.value("window/geometry")
        if g is not None:
            self.restoreGeometry(g)
        s = self.settings.value("window/splitter")
        if s is not None:
            self.splitter.restoreState(s)
        show_people = self.settings.value("window/people", True, type=bool)
        self.people_btn.setChecked(show_people)
        self.people_panel.setVisible(show_people)

    # ========================================================= core events
    def _set_connecting(self):
        self.input.setEnabled(False)
        self.send_btn.setEnabled(False)
        self.input.setPlaceholderText(_("Connecting to the core…"))

    def _on_core_connected(self, hello: dict):
        self.store.new_session()
        self.banner_core.hide()
        self.input.setEnabled(True)
        self.send_btn.setEnabled(True)
        self.input.setFocus()
        self._update_placeholder()

    def _on_core_disconnected(self, reason: str):
        self._set_connecting()
        self.banner_core.show_message(_("{reason} Reconnecting…").format(reason=reason), "warning", closable=False)
        room = self.store.visible_room or "mesh"
        self.store.add_system(room, _("Connection to the core lost. Earlier messages stay here."), error=True)

    def _on_core_fatal(self, msg: str):
        self._set_connecting()
        self.input.setPlaceholderText(_("Core unavailable"))
        self.banner_core.show_message(msg, "error", actions=[(_("Try Again"), self.core.restart)], closable=False)

    def _on_already_running(self, msg: str):
        self._set_connecting()
        self.input.setPlaceholderText(_("KChat is open somewhere else"))
        if IS_TEST:
            msg += "\n" + _("(The normal and the test editions use the same Bluetooth adapter: close one to open the other.)")
        self.banner_core.show_message(
            msg + "\n" + _("If it is the terminal mode (kchat --no-ui), leave it with /quit and click Try Again."),
            "warning", actions=[(_("Try Again"), self.core.restart)], closable=False)

    def _on_state(self, st: dict):
        self.state = st
        nick = st.get("nick") or "?"
        self.nick_lbl.setText(nick)
        self._paint_avatar(nick, st.get("peer_id", ""))
        self._refresh_rooms(st)
        active = st.get("active") or "mesh"
        if self._pending_switch:
            key, since = self._pending_switch
            if active == key or time.monotonic() - since > 2.0:
                self._pending_switch = None
            else:
                # Estado antigo (anterior ao clique): não volta para a sala velha.
                st = dict(st, active=key)
                self.state = st
                active = key
        if active != self.store.visible_room:
            self._show_room(active)
        self._refresh_header(st)
        self._refresh_people(st)
        self._refresh_status(st)
        self._refresh_files(st)
        self._refresh_globe(st)
        if self._settings_dlg:
            self._settings_dlg.show_relays(st)
        self._update_placeholder()

    def _on_messages(self, items: list):
        added = self.store.add_core_messages(items)
        nick = (self.state.get("nick") or "").lower()
        window_active = self.isActiveWindow() and not self.isMinimized()
        for m in added:
            if m.is_self:
                continue
            visible = m.room == self.store.visible_room and window_active
            if m.room != self.store.visible_room:
                self.unread[m.room] = self.unread.get(m.room, 0) + 1
            is_dm = m.room.startswith(("dm:", "ble:"))
            mentioned = bool(nick) and f"@{nick}" in m.text.lower()
            if not visible and (is_dm or mentioned):
                title = (_("{nick} (private)") if is_dm else _("{nick} mentioned you")).format(nick=m.nick)
                self._notify(title, m.text)
        if added:
            self._refresh_rooms(self.state, force=True)
            self._update_window_title()

    def _on_note(self, text: str):
        if not text:
            return
        # Avisos de BLE/relays ficam na sala do Bluetooth ou na atual.
        self.store.add_system(self.store.visible_room or "mesh", text)

    def _on_dm_alert(self, text: str):
        # A notificação de DM já sai de _on_messages; aqui só marca a sala.
        self.statusBar().showMessage(text, 6000)

    def _on_file_saved(self, path: str):
        self._last_file_saved = path
        name = os.path.basename(path)
        self._rx_done()
        self.statusBar().showMessage(_("File received: {name} (saved in {folder})").format(name=name, folder=os.path.dirname(path)), 8000)
        if not self.isActiveWindow():
            self._notify(_("File received"), name)

    def _on_blescan(self, devices: list):
        room = self.store.visible_room or "mesh"
        for d in devices:
            rssi = d.get("rssi")
            sig = ", " + _("signal {rssi} dBm").format(rssi=rssi) if rssi is not None else ""
            self.store.add_system(room, f"Bluetooth: {d.get('name') or _('no name')} ({d.get('address')}{sig})")

    # ======================================================= Bluetooth
    def _on_bt_state(self, state: str, name: str):
        self._bt_state = state
        if state == STATE_ON:
            self.banner_bt.hide()
        elif state == STATE_OFF:
            self.banner_bt.show_message(
                _("Bluetooth is off. The #mesh channel needs it to talk to people nearby."),
                "warning", actions=[(_("Turn On Bluetooth"), self._power_on_bt)], closable=False)
        elif state == STATE_BLOCKED:
            self.banner_bt.show_message(
                _("Bluetooth is blocked (airplane mode or the laptop's wireless switch). Unblock it in the Plasma settings."),
                "warning", actions=[(_("Open Settings"), self._open_bt_settings)])
        elif state == STATE_NO_ADAPTER:
            self.banner_bt.show_message(
                _("No Bluetooth adapter found. Internet channels keep working."), "info")
        elif state == STATE_NO_SERVICE:
            self.banner_bt.show_message(
                _("The Bluetooth service (bluetoothd) is not running. Enable it with: {command}").format(
                    command="sudo systemctl enable --now bluetooth"),
                "warning")
        if self.state:
            self._refresh_status(self.state)

    def _power_on_bt(self):
        err = self.bt.power_on()
        if err:
            self.banner_bt.show_message(err, "error", actions=[(_("Open Settings"), self._open_bt_settings)])

    def _open_bt_settings(self):
        QProcess.startDetached("systemsettings", ["kcm_bluetooth"])

    # ======================================================== refreshers
    def _paint_avatar(self, nick: str, key: str):
        color = theme.color_for(key or nick)
        self.avatar.setStyleSheet(
            f"background: {color.name()}; color: white; border-radius: 18px; font-weight: bold;"
        )
        self.avatar.setText((nick[:1] or "?").upper())

    def _refresh_rooms(self, st: dict, force: bool = False):
        rooms = st.get("rooms") or []
        active = st.get("active")
        sig = (tuple((r.get("key"), r.get("title"), r.get("kind")) for r in rooms),
               tuple(sorted(self.unread.items())), active)
        if not force and sig == self._rooms_signature:
            return
        self._rooms_signature = sig
        self.rooms.blockSignals(True)
        self.rooms.clear()
        sections = [
            (_("Bluetooth (near you)"), [r for r in rooms if r.get("kind") in ("mesh", "ble_dm")]),
            (_("Internet (Nostr)"), [r for r in rooms if r.get("kind") in ("geo", "nostr_dm")]),
        ]
        for title, group in sections:
            if not group:
                continue
            header = QListWidgetItem(title.upper())
            header.setFlags(Qt.ItemFlag.NoItemFlags)
            hf = header.font()
            hf.setBold(True)
            hf.setPointSizeF(hf.pointSizeF() * 0.8)
            header.setFont(hf)
            self.rooms.addItem(header)
            for r in group:
                key = r.get("key")
                unread = self.unread.get(key, 0)
                text = r.get("title") or key
                if r.get("kind") == "mesh":
                    text = "#mesh"
                if r.get("teleported"):
                    text += " ✈"
                if unread:
                    text += f"   ({unread})"
                item = QListWidgetItem(_kind_icon(r.get("kind", "")), text)
                item.setData(ROLE_KEY, key)
                tip = {"mesh": _("Public Bluetooth chat with people nearby"),
                       "ble_dm": _("Private Bluetooth chat (encrypted)"),
                       "nostr_dm": _("Private internet chat (encrypted)"),
                       "geo": _("Public channel of region #{geohash} ({precision})").format(
                           geohash=key, precision=r.get("precision", ""))}.get(r.get("kind"), "")
                item.setToolTip(tip)
                if unread:
                    f = item.font()
                    f.setBold(True)
                    item.setFont(f)
                self.rooms.addItem(item)
                if key == active:
                    item.setSelected(True)
                    self.rooms.setCurrentItem(item)
        self.rooms.blockSignals(False)

    def _active_room(self) -> dict:
        active = self.state.get("active")
        return next((r for r in self.state.get("rooms") or [] if r.get("key") == active), {})

    def _refresh_header(self, st: dict):
        r = self._active_room()
        kind = r.get("kind", "mesh")
        self.room_icon.setPixmap(_kind_icon(kind).pixmap(28, 28))
        if kind == "mesh":
            n = len((st.get("ble") or {}).get("peers") or [])
            self.room_title.setText("#mesh")
            self.room_sub.setText(
                "Bluetooth · " + (ngettext("{n} person nearby", "{n} people nearby", n).format(n=n) if n
                                  else _("looking for people nearby…")))
        elif kind == "geo":
            self.room_title.setText(r.get("title", ""))
            members = int(r.get("members", 0) or 0)
            self.room_sub.setText(
                _("Internet · {precision}").format(precision=r.get("precision", "")) + " · "
                + ngettext("{n} active person", "{n} active people", members).format(n=members))
        else:
            self.room_title.setText(r.get("title", ""))
            self.room_sub.setText(_("Private chat via Bluetooth · end-to-end encrypted") if kind == "ble_dm"
                                  else _("Private chat via the internet · end-to-end encrypted"))
        self._update_window_title()

    def _refresh_people(self, st: dict):
        r = self._active_room()
        kind = r.get("kind", "mesh")
        if kind == "mesh":
            people = [{"transport": "ble", "id": p.get("id", ""), "nick": p.get("nick", "")}
                      for p in (st.get("ble") or {}).get("peers") or []]
            title = _("Nearby (Bluetooth)")
        elif kind == "geo":
            people = [{"transport": "nostr", "id": p.get("id", ""), "nick": p.get("nick", ""),
                       "teleported": p.get("teleported"), "source": r.get("key")}
                      for p in st.get("participants") or []]
            title = _("Active in the channel")
        else:
            people = [{"transport": "ble" if kind == "ble_dm" else "nostr", "id": r.get("target", ""),
                       "nick": r.get("title", "")}]
            title = _("In this chat")
        sig = (title, tuple((p["id"], p["nick"]) for p in people))
        if sig == self._people_signature:
            return
        self._people_signature = sig
        self.people_title.setText(f"{title} ({len(people)})")
        self.people.clear()
        blocked = set(st.get("blocked") or [])
        for p in people:
            label = p["nick"] or p["id"][:8]
            if p.get("teleported"):
                label += " ✈"
            if p["id"] in blocked:
                label += " " + _("(blocked)")
            item = QListWidgetItem(theme.icon("im-user", "user-identity"), label)
            item.setData(ROLE_PERSON, p)
            item.setToolTip(f"id: {p['id']}")
            self.people.addItem(item)
        if not people:
            empty = QListWidgetItem(_("Nobody here yet.") if kind != "mesh"
                                    else _("Nobody nearby yet.\nKChat keeps looking on its own."))
            empty.setFlags(Qt.ItemFlag.NoItemFlags)
            self.people.addItem(empty)
        self.people_hint.setVisible(kind in ("mesh", "geo") and bool(people))

    def _refresh_status(self, st: dict):
        ble = st.get("ble") or {}
        peers = len(ble.get("peers") or [])
        bt_text = {
            STATE_ON: _("Bluetooth: {n} nearby").format(n=peers),
            STATE_OFF: _("Bluetooth off"),
            STATE_BLOCKED: _("Bluetooth blocked"),
            STATE_NO_ADAPTER: _("No Bluetooth"),
            STATE_NO_SERVICE: _("Bluetooth stopped"),
        }.get(self._bt_state, _("Bluetooth: {n} nearby").format(n=peers))
        color = theme.POSITIVE if self._bt_state == STATE_ON else theme.NEUTRAL
        self.st_bt.setText(f"<span style='color:{color}'>●</span> {bt_text}")
        relays = st.get("relays") or {}
        up, total = relays.get("up", 0), relays.get("total", 0)
        ncolor = theme.POSITIVE if up else (theme.INACTIVE if not total else theme.NEUTRAL)
        self.st_net.setText(f"<span style='color:{ncolor}'>●</span> " + _("Internet: {up}/{total} relays").format(up=up, total=total))
        tor = st.get("tor")
        self.st_tor.setText(f"Tor: {tor}" if tor else (_("Tor: waiting") if st.get("tor_mode") == "strict" else ""))
        self.me_sub.setText(bt_text)

    def _refresh_files(self, st: dict):
        pending = [f for f in st.get("pending_files") or [] if f.get("id") not in self._dismissed_files]
        if not pending:
            if self.banner_file.isVisible() and not self._last_file_saved:
                self.banner_file.hide()
            return
        f = pending[0]
        size = int(f.get("size") or 0)
        size_txt = f"{size / 1024:.1f} KB" if size >= 1024 else f"{size} B"
        more = " " + _("(+{n} in the queue)").format(n=len(pending) - 1) if len(pending) > 1 else ""
        fid = f.get("id")
        self.banner_file.show_message(
            _("{nick} wants to send “{file}” ({size}, {type})").format(
                nick=f.get("nick"), file=f.get("filename"), size=size_txt, type=f.get("mime")) + more,
            "info",
            actions=[(_("Accept"), lambda: self._file_action("accept", fid)),
                     (_("Decline"), lambda: self._file_action("reject", fid))],
            closable=False,
        )

    def _file_action(self, cmd: str, fid: str):
        self._dismissed_files.add(fid)
        self.banner_file.hide()
        self.core.command(cmd, self._show_result_note, file=fid)

    def _update_placeholder(self):
        if not self.core.is_ready:
            return
        r = self._active_room()
        kind = r.get("kind", "mesh")
        bt_room = kind in ("mesh", "ble_dm")
        for b in (self.attach_btn, self.mic_btn):
            b.setEnabled(bt_room)
        if not bt_room:
            self.attach_btn.setToolTip(_("Media only via Bluetooth: go to #mesh or a Bluetooth chat."))
        else:
            self.attach_btn.setToolTip(_("Send a photo, audio or file via Bluetooth (up to 2 MB)"))
        if kind == "mesh":
            n = len((self.state.get("ble") or {}).get("peers") or [])
            ph = _("Message to people nearby…") if n else _("Nobody connected via Bluetooth yet. Wait for someone nearby…")
        elif kind == "geo":
            ph = _("Message to {room}… (/help shows the commands)").format(room=r.get("title", ""))
        else:
            ph = _("Private message to {name}…").format(name=r.get("title", ""))
        self.input.setPlaceholderText(ph)

    def _update_counter(self, text: str):
        n = len(text)
        self.counter.setText(f"{n}/{MAX_INPUT_CHARS}" if n > MAX_INPUT_CHARS * 0.8 else "")

    def _update_window_title(self):
        total = sum(self.unread.values())
        room = self.room_title.text()
        title = f"{room} — {APP_NAME}" if room else APP_NAME
        self.setWindowTitle(f"({total}) {title}" if total else title)
        if self.tray:
            self.tray.setToolTip(f"{APP_NAME} — " + ngettext("{n} unread", "{n} unread", total).format(n=total)
                                 if total else APP_NAME)

    # ============================================================ actions
    def _switch_to(self, key: str):
        self._show_room(key)       # resposta imediata; o núcleo confirma via state
        self._pending_switch = (key, time.monotonic())
        self.core.command("switch", self._show_result_error, room=key)

    def _show_room(self, key: str):
        self.store.show(key)
        self.unread.pop(key, None)
        self._people_signature = None
        self._update_window_title()

    def _on_room_clicked(self, item: QListWidgetItem):
        key = item.data(ROLE_KEY)
        if not key or key == self.store.visible_room:
            return
        self._switch_to(key)
        self.input.setFocus()

    def _cycle_room(self, delta: int):
        keys = [r.get("key") for r in self.state.get("rooms") or []]
        if not keys:
            return
        cur = keys.index(self.store.visible_room) if self.store.visible_room in keys else 0
        self._switch_to(keys[(cur + delta) % len(keys)])

    def _send(self):
        text = self.input.text().strip()
        if not text or not self.core.is_ready:
            return
        room = self.store.visible_room or "mesh"
        self.input.remember(text)
        self.input.clear()
        if text.startswith("/"):
            self.core.command("send", self._show_result_note, room=room, text=text)
        else:
            def done(ok: bool, msg: str, room=room, text=text):
                if not ok:
                    self.store.add_system(room, _("Not sent: {reason}").format(reason=msg or _("unknown error")), error=True)
                    if not self.input.text():
                        self.input.setText(text)   # devolve o texto para tentar de novo
            self.core.command("send", done, room=room, text=text)

    def _show_result_note(self, ok: bool, msg: str):
        if msg:
            self.store.add_system(self.store.visible_room or "mesh", msg, error=not ok)

    def _show_result_error(self, ok: bool, msg: str):
        if not ok and msg:
            self.store.add_system(self.store.visible_room or "mesh", msg, error=True)

    def _join_dialog(self):
        dlg = JoinChannelDialog(self.state.get("default_net", ""), self)
        if dlg.exec():
            self.core.command("join", self._show_result_error, geohash=dlg.geohash(),
                              teleport=dlg.teleport.isChecked())

    # ------------------------------------------------------- globo (/globe)
    def _open_globe(self):
        self.core.command("globe", self._show_result_error, open=True)

    def _on_globe_data(self, ev: dict):
        if not ev.get("open"):
            if self.globe and self.globe.isVisible():
                self.globe.refresh(ev)
            return
        if self.globe is None:
            self.globe = GlobeWindow(self)
            self.globe.search_requested.connect(
                lambda q: self.core.command("globe_search", self._show_result_error, query=q))
            self.globe.point_requested.connect(
                lambda lat, lon: self.core.command("globe_point", self._show_result_error, lat=lat, lon=lon))
            self.globe.join_requested.connect(
                lambda gh, tp: self.core.command("join", self._show_result_error, geohash=gh, teleport=tp))
            self.core.globe_results.connect(self.globe.show_results)
            self.core.globe_point.connect(self.globe.show_point)
        self.globe.open_with(ev)
        self.globe.show()
        self.globe.raise_()
        self.globe.activateWindow()

    def _refresh_globe(self, st: dict):
        """Com o globo aberto, acompanha os relays que conectam e caem."""
        if not self.globe or not self.globe.isVisible():
            return
        sig = (st.get("active"), st.get("default_net"), str(st.get("relays")))
        if sig != self._globe_signature:
            self._globe_signature = sig
            self.core.command("globe")

    def _known_people(self) -> List[str]:
        names = [p.get("nick", "") for p in (self.state.get("ble") or {}).get("peers") or []]
        names += [p.get("nick", "") for p in self.state.get("participants") or []]
        return names

    def _new_chat_dialog(self):
        dlg = NewChatDialog(self._known_people(), self)
        if dlg.exec() and dlg.target():
            self.core.command("dm_open", self._show_result_error, target=dlg.target())

    def _open_dm(self, person: dict):
        if not person.get("id"):
            return
        label = person.get("nick") or person["id"][:8]
        if person.get("transport") == "nostr":
            label = f"{label}#{person['id'][:6]}"
        args = {"transport": person.get("transport", "ble"), "target": person["id"], "label": label}
        if person.get("source"):
            args["source"] = person["source"]
        self.core.command("dm_open_peer", self._show_result_error, **args)

    def _person_activated(self, item: QListWidgetItem):
        p = item.data(ROLE_PERSON)
        if p and self._active_room().get("kind") in ("mesh", "geo"):
            self._open_dm(p)

    def _person_menu(self, pos):
        item = self.people.itemAt(pos)
        p = item.data(ROLE_PERSON) if item else None
        if not p:
            return
        menu = QMenu(self)
        if self._active_room().get("kind") in ("mesh", "geo"):
            menu.addAction(theme.icon("im-user"), _("Private Chat"), lambda: self._open_dm(p))
            menu.addAction(theme.icon("mail-reply-sender"), _("Mention"), lambda: self._reply_to(p.get("nick", "")))
        menu.addAction(theme.icon("edit-copy"), _("Copy Id"), lambda: QApplication.clipboard().setText(p["id"]))
        if p.get("transport") == "nostr":
            menu.addAction(theme.icon("starred-symbolic", "emblem-favorite"), _("Add to Favorites"),
                           lambda: self.core.command("fav", self._show_result_note, target=p["id"]))
        menu.addSeparator()
        if p["id"] in set(self.state.get("blocked") or []):
            menu.addAction(theme.icon("dialog-ok"), _("Unblock"),
                           lambda: self.core.command("unblock", self._show_result_note, target=p["id"]))
        else:
            menu.addAction(theme.icon("im-ban-user", "dialog-cancel"), _("Block"),
                           lambda: self._confirm_block(p))
        menu.exec(self.people.viewport().mapToGlobal(pos))

    def _confirm_block(self, p: dict):
        name = p.get("nick") or p["id"][:8]
        if QMessageBox.question(self, _("Block"), _("Block {name}? You will no longer see this person's messages.").format(name=name)) \
                == QMessageBox.StandardButton.Yes:
            self._people_signature = None
            self.core.command("block", self._show_result_note, target=p["id"])

    def _reply_to(self, nick: str):
        if nick:
            self.input.setText(f"@{nick} {self.input.text()}")
            self.input.setFocus()

    def _dm_from_message(self, m: Message):
        if m.room == "mesh":
            self._open_dm({"transport": "ble", "id": m.sender, "nick": m.nick})
        elif not m.room.startswith(("dm:", "ble:")):
            self._open_dm({"transport": "nostr", "id": m.sender, "nick": m.nick, "source": m.room})

    def _room_menu(self, pos):
        item = self.rooms.itemAt(pos)
        key = item.data(ROLE_KEY) if item else None
        if not key:
            return
        menu = QMenu(self)
        menu.addAction(theme.icon("edit-clear-history"), _("Clear Messages"),
                       lambda: self.core.command("clear", None, room=key))
        if key.startswith(("dm:", "ble:")):
            menu.addAction(theme.icon("window-close"), _("Close Chat"),
                           lambda: self.core.command("close", self._show_result_error, room=key))
        menu.exec(self.rooms.viewport().mapToGlobal(pos))

    def _clear_room(self):
        if self.store.visible_room:
            self.core.command("clear", None, room=self.store.visible_room)

    def _blescan(self):
        self.core.command("blescan", self._show_result_note)

    def _toggle_people(self, checked: bool):
        self.people_panel.setVisible(checked)

    def _open_settings(self):
        if not self.state:
            return
        icons = {s: self._tray_icon(s) for s in ("symbolic", "color")}
        dlg = SettingsDialog(self.state, dict(self.prefs, autostart=autostart.is_enabled()), icons, self)
        dlg.relay_add.connect(lambda url: self.core.command("relay_add", dlg.relay_added, url=url))
        dlg.relay_remove.connect(lambda url: self.core.command("relay_remove", dlg.relay_removed, url=url))
        self._settings_dlg = dlg
        try:
            accepted = dlg.exec()
        finally:
            self._settings_dlg = None
        if not accepted:
            return
        v = dlg.values()
        st = self.state
        if v["nick"] != st.get("nick"):
            self.core.command("nick", self._show_result_error, nick=v["nick"])
        if v["default_net"] and v["default_net"] != st.get("default_net"):
            self.core.command("default_net", self._show_result_error, geohash=v["default_net"])
        if v["media_mode"] != st.get("media_mode"):
            self.core.command("media", self._show_result_error, mode=v["media_mode"])
        if v["tor_mode"] != st.get("tor_mode"):
            self.core.command("tor", self._show_result_note, mode=v["tor_mode"])
        if v["pow"] != st.get("pow"):
            self.core.command("pow", self._show_result_error, bits=v["pow"])
        self.prefs["notify"] = v["notify"]
        self.prefs["tray"] = v["tray"]
        self.prefs["tray_icon"] = v["tray_icon"]
        self.settings.setValue("prefs/tray_icon", v["tray_icon"])
        if v["autostart"] != autostart.is_enabled():
            try:
                autostart.set_enabled(v["autostart"])
            except OSError as e:
                QMessageBox.warning(self, _("Start with the system"), _("Could not change this option:\n{error}").format(error=e))
        self.settings.setValue("prefs/notify", v["notify"])
        self.settings.setValue("prefs/tray", v["tray"])
        if self.tray is None:
            self._build_tray()      # o painel pode ter aparecido depois do KChat
        if self.tray:
            self.tray.setIcon(self._tray_icon(v["tray_icon"]))
            self.tray.setVisible(v["tray"])

    def _open_debug_log(self):
        from PyQt6.QtCore import QUrl
        from PyQt6.QtGui import QDesktopServices
        from kchat.core_process import debug_log_path
        path = debug_log_path()
        if os.path.exists(path):
            QDesktopServices.openUrl(QUrl.fromLocalFile(path))
        else:
            QMessageBox.information(self, _("Log"), _("There is no log yet at:\n{path}").format(path=path))

    def _about(self):
        QMessageBox.about(
            self, _("About {app}").format(app=APP_NAME),
            f"<h3>{APP_NAME} {APP_VERSION}</h3>"
            + _("<p>Chat for KDE Plasma that works over <b>Bluetooth</b>, without internet, "
                "with people nearby, and also in regional channels over the internet (Nostr).</p>"
                "<p>Compatible with the BitChat network.</p>")
            + "<p><small>" + _("Core: {path}").format(path=self.core.binary or _("not found")) + "</small></p>"
            + "<p><small>© 2026 MarleyS439 · "
            + _("Proprietary software, free to use.") + " "
            + "<a href='https://github.com/MarleyS439/kchat'>github.com/MarleyS439/kchat</a></small></p>",
        )

    # ============================================================ mídia
    def _media_room(self) -> Optional[dict]:
        r = self._active_room()
        if r.get("kind") in ("mesh", "ble_dm"):
            return r
        self.store.add_system(self.store.visible_room or "mesh",
                              _("Media can only be sent via Bluetooth (#mesh or a Bluetooth chat)."), error=True)
        return None

    def _pick_file(self):
        if not self._media_room():
            return
        start = self.settings.value("media/last_dir", os.path.expanduser("~"))
        path, _filter = QFileDialog.getOpenFileName(
            self, _("Send via Bluetooth"), start,
            _("Photos and audio") + " (*.jpg *.jpeg *.png *.webp *.gif *.heic *.m4a *.aac *.mp3 *.ogg *.opus *.wav);;"
            + _("Documents") + " (*.pdf *.txt *.csv *.xlsx *.xls *.ods *.docx *.doc *.odt *.json *.zip);;"
            + _("All files") + " (*)")
        if path:
            self.settings.setValue("media/last_dir", os.path.dirname(path))
            self._send_file(path)

    def _send_file(self, path: str, confirm: bool = True, name: Optional[str] = None):
        r = self._media_room()
        if not r:
            return
        if not os.path.isfile(path):
            self.store.add_system(r["key"], _("File not found: {path}").format(path=path), error=True)
            return
        send_path = path
        if confirm:
            dlg = SendFileDialog(path, "#mesh" if r["kind"] == "mesh" else r.get("title", ""),
                                 private=r["kind"] == "ble_dm", parent=self)
            if not dlg.exec():
                return
            send_path = dlg.path_to_send()
            if send_path != path:  # foto reduzida: mantém o nome original, em .jpg
                name = os.path.splitext(os.path.basename(path))[0] + ".jpg"
        room = r["key"]

        def done(ok: bool, msg: str):
            if not ok:
                self.store.add_system(room, _("File not sent: {reason}").format(reason=msg), error=True)
        args = {"room": room, "path": send_path}
        if name:
            args["name"] = name
        self.core.command("send_file", done, **args)

    def _paste_image(self, img):
        if img is None or img.isNull() or not self._media_room():
            return
        tmp = os.path.join(media.outgoing_dir(), f"pasted_{int(time.time() * 1000)}.png")
        if img.save(tmp, "PNG"):
            self._send_file(tmp)

    def dragEnterEvent(self, e):
        if e.mimeData().hasUrls() and any(u.isLocalFile() for u in e.mimeData().urls()):
            e.acceptProposedAction()

    def dropEvent(self, e):
        files = [u.toLocalFile() for u in e.mimeData().urls() if u.isLocalFile() and os.path.isfile(u.toLocalFile())]
        if files:
            e.acceptProposedAction()
            for f in files[:5]:
                self._send_file(f)

    def _ensure_player(self):
        if self._player is None and media.multimedia_available():
            self._player = media.AudioPlayer(self)
            self._player.changed.connect(self.view.viewport().update)
            self.view.audio_player = self._player
        return self._player

    def _play_audio(self, path: str):
        player = self._ensure_player()
        if player:
            player.toggle(path)

    def _toggle_recording(self):
        if self._recorder is not None and self._recorder.active:
            self._recorder.stop()            # termina e envia
            return
        if not self._media_room():
            self.mic_btn.setChecked(False)
            return
        if self._recorder is None:
            try:
                self._recorder = media.VoiceRecorder(self)
            except Exception as e:  # QtMultimedia indisponível
                self.mic_btn.setChecked(False)
                self.store.add_system(self.store.visible_room or "mesh", _("Recording unavailable: {error}").format(error=e), error=True)
                return
            self._recorder.tick.connect(self._on_rec_tick)
            self._recorder.finished.connect(self._on_rec_finished)
            self._recorder.failed.connect(self._on_rec_failed)
        if self._player:
            self._player.stop()
        self._rec_room = self.store.visible_room
        if self._recorder.start():
            self.mic_btn.setChecked(True)
            self.mic_btn.setIcon(theme.icon("document-send", "media-playback-stop"))
            self._on_rec_tick(0)
            self.rec_lbl.show()
            self.input.setFocus()
        else:
            self.mic_btn.setChecked(False)

    def _rec_ui_reset(self):
        self.mic_btn.setChecked(False)
        self.mic_btn.setIcon(theme.icon("audio-input-microphone", "media-record"))
        self.rec_lbl.hide()

    def _on_rec_tick(self, secs: int):
        left = media.VOICE_MAX_SECONDS - secs
        self.rec_lbl.setText(f"● {secs // 60}:{secs % 60:02d}  " + _("({seconds}s left · Esc cancels)").format(seconds=left))

    def _cancel_recording(self):
        if self._recorder is not None and self._recorder.active:
            self._recorder.cancel()
            self._rec_ui_reset()
            self.statusBar().showMessage(_("Recording canceled"), 3000)

    def _on_rec_finished(self, path: str):
        self._rec_ui_reset()
        if getattr(self, "_rec_room", None) and self._rec_room != self.store.visible_room:
            self._switch_to(self._rec_room)
        self._send_file(path, confirm=False)

    def _on_rec_failed(self, msg: str):
        self._rec_ui_reset()
        self.store.add_system(self.store.visible_room or "mesh", msg, error=True)

    def _on_transfer(self, ev: dict):
        tid = str(ev.get("id") or "")
        if tid.startswith("rx-"):
            total = int(ev.get("total") or 0)
            sent = int(ev.get("sent") or 0)
            if ev.get("state") == "incomplete":
                lost = total - sent
                self.rx_lbl.setText("⚠ " + _("Incomplete file: {lost} of {total} parts missing. Ask for it to be sent again.").format(
                    lost=lost, total=total))
                self.rx_bar.hide()
                self.rx_lbl.show()
                self._rx_timer.stop()
                QTimer.singleShot(20000, self._rx_done)
                return
            if ev.get("state") == "received":
                self.rx_lbl.setText(_("File received, processing…"))
                self.rx_bar.setValue(self.rx_bar.maximum())
            else:
                self.rx_lbl.setText(_("Receiving file… {percent}%").format(percent=sent * 100 // max(1, total)))
                self.rx_bar.setMaximum(max(1, total))
                self.rx_bar.setValue(sent)
            self.rx_lbl.show()
            self.rx_bar.show()
            self._rx_last = time.monotonic()
            self._rx_timer.start()
            return
        msg = self.store.update_transfer(ev)
        if msg is not None and ev.get("state") == "failed":
            self.statusBar().showMessage(_("Could not send {name}: {reason}").format(name=ev.get("name"), reason=ev.get("detail")), 8000)

    def _rx_done(self):
        self.rx_lbl.hide()
        self.rx_bar.hide()
        self._rx_timer.stop()

    def _rx_check_stale(self):
        # O núcleo avisa "incompleto" após 20 s parado; isto é só uma rede de segurança.
        if time.monotonic() - self._rx_last > 40:
            self._rx_done()

    # ======================================================= notifications
    def _notify(self, title: str, body: str):
        if not self.prefs.get("notify", True):
            return
        body = body if len(body) <= 200 else body[:197] + "…"
        if shutil.which("notify-send"):
            icon_arg = ICON_PATH if os.path.exists(ICON_PATH) else "dialog-messages"
            QProcess.startDetached("notify-send", ["-a", APP_NAME, "-i", icon_arg, title, body])
        elif self.tray and self.tray.isVisible():
            self.tray.showMessage(title, body, self.windowIcon(), 5000)
        QApplication.alert(self)

    # ============================================================ lifecycle
    def show_and_raise(self):
        self.show()
        self.setWindowState((self.windowState() & ~Qt.WindowState.WindowMinimized) | Qt.WindowState.WindowActive)
        self.raise_()
        self.activateWindow()

    def changeEvent(self, e: QEvent):
        if e.type() == QEvent.Type.ActivationChange and self.isActiveWindow():
            QApplication.alert(self, 1)
        super().changeEvent(e)

    def _save_geometry(self):
        self.settings.setValue("window/geometry", self.saveGeometry())
        self.settings.setValue("window/splitter", self.splitter.saveState())
        self.settings.setValue("window/people", self.people_btn.isChecked())

    def quit_app(self):
        self._quitting = True
        self.close()

    def closeEvent(self, e: QCloseEvent):
        self._save_geometry()
        if not self._quitting and self.prefs.get("tray") and self.tray and self.tray.isVisible():
            if self.globe:
                self.globe.hide()
            self.hide()
            e.ignore()
            return
        self.core.stop()
        e.accept()
        QApplication.quit()
