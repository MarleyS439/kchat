"""Diálogos do KChat."""
from __future__ import annotations

import os
import re

from PyQt6.QtCore import QEvent, QRegularExpression, Qt, pyqtSignal
from PyQt6.QtGui import QColor, QIcon, QRegularExpressionValidator
from PyQt6.QtWidgets import (
    QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFormLayout, QFrame, QGroupBox, QHBoxLayout, QLabel,
    QLineEdit, QListWidget, QListWidgetItem, QPushButton, QSpinBox, QTabWidget, QVBoxLayout, QWidget,
)

from kchat.i18n import _
from kchat.ui import theme

GEOHASH_RE = re.compile(r"^[0123456789bcdefghjkmnpqrstuvwxyz]{1,12}$")

PRECISION_HELP = _(
    "Internet channels are map regions (geohash). The more letters, the smaller the region:\n"
    "2 = country/large region · 4 = state · 5 = city · 6 = neighborhood · 7 = block"
)


def normalize_geohash(text: str) -> str:
    return text.strip().lstrip("#").lower()


class JoinChannelDialog(QDialog):
    def __init__(self, default_geohash: str, parent=None):
        super().__init__(parent)
        self.setWindowTitle(_("Join a Channel"))
        self.setMinimumWidth(440)
        layout = QVBoxLayout(self)

        help_lbl = QLabel(PRECISION_HELP)
        help_lbl.setWordWrap(True)
        layout.addWidget(help_lbl)

        form = QFormLayout()
        self.edit = QLineEdit()
        self.edit.setPlaceholderText(_("e.g. {example}").format(example=default_geohash or "6g"))
        self.edit.setValidator(QRegularExpressionValidator(QRegularExpression(r"#?[0-9bcdefghjkmnpqrstuvwxyzBCDEFGHJKMNPQRSTUVWXYZ]{0,12}")))
        self.edit.textChanged.connect(self._validate)
        form.addRow(_("Geohash:"), self.edit)
        self.teleport = QCheckBox(_("Teleport (let others know I am not physically there)"))
        form.addRow("", self.teleport)
        layout.addLayout(form)

        self.error = QLabel()
        self.error.setStyleSheet(f"color: {theme.NEGATIVE};")
        layout.addWidget(self.error)

        row = QHBoxLayout()
        self.mesh_btn = QPushButton(theme.icon("network-bluetooth", "preferences-system-bluetooth"), _("Go to Bluetooth (#mesh)"))
        self.mesh_btn.clicked.connect(self._go_mesh)
        row.addWidget(self.mesh_btn)
        if default_geohash:
            home = QPushButton(theme.icon("go-home"), _("My region (#{geohash})").format(geohash=default_geohash))
            home.clicked.connect(lambda: self.edit.setText(default_geohash))
            row.addWidget(home)
        row.addStretch()
        layout.addLayout(row)

        self.buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        self.buttons.button(QDialogButtonBox.StandardButton.Ok).setText(_("Join"))
        self.buttons.accepted.connect(self._accept)
        self.buttons.rejected.connect(self.reject)
        layout.addWidget(self.buttons)
        self._validate()

    def _go_mesh(self):
        self.edit.setText("mesh")
        self.done(QDialog.DialogCode.Accepted)

    def geohash(self) -> str:
        return normalize_geohash(self.edit.text())

    def _validate(self):
        gh = self.geohash()
        ok = gh == "mesh" or bool(GEOHASH_RE.match(gh))
        self.buttons.button(QDialogButtonBox.StandardButton.Ok).setEnabled(ok)
        self.error.setText("" if ok or not gh else _("Use only geohash letters and digits (no a, i, l, o)."))

    def _accept(self):
        if self.buttons.button(QDialogButtonBox.StandardButton.Ok).isEnabled():
            self.accept()


class NewChatDialog(QDialog):
    def __init__(self, people: list, parent=None):
        super().__init__(parent)
        self.setWindowTitle(_("New Private Chat"))
        self.setMinimumWidth(420)
        layout = QVBoxLayout(self)
        lbl = QLabel(
            _("Type the nickname of someone in the channel, a Bluetooth id or a Nostr npub.\n"
              "Private chats are end-to-end encrypted.")
        )
        lbl.setWordWrap(True)
        layout.addWidget(lbl)
        self.combo = QComboBox()
        self.combo.setEditable(True)
        self.combo.setInsertPolicy(QComboBox.InsertPolicy.NoInsert)
        self.combo.lineEdit().setPlaceholderText(_("nickname, id or npub1…"))
        for nick in sorted({p for p in people if p}, key=str.lower):
            self.combo.addItem(nick)
        self.combo.setCurrentText("")
        layout.addWidget(self.combo)
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        buttons.button(QDialogButtonBox.StandardButton.Ok).setText(_("Open Chat"))
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)

    def target(self) -> str:
        return self.combo.currentText().strip()


class SettingsDialog(QDialog):
    """Configurações. Tudo vale ao salvar, menos os relays, que entram e saem na hora."""

    relay_add = pyqtSignal(str)
    relay_remove = pyqtSignal(str)

    def __init__(self, state: dict, prefs: dict, tray_icons: dict, parent=None):
        super().__init__(parent)
        self.setWindowTitle(_("KChat Settings"))
        self.setMinimumWidth(520)
        layout = QVBoxLayout(self)
        self.tabs = QTabWidget()
        self.tabs.addTab(self._general_tab(state, prefs), _("General"))
        self.tabs.addTab(self._internet_tab(state), _("Internet"))
        self.tabs.addTab(self._system_tab(prefs, tray_icons), _("System"))
        layout.addWidget(self.tabs)

        self.error = QLabel()
        self.error.setStyleSheet(f"color: {theme.NEGATIVE};")
        self.error.setWordWrap(True)
        layout.addWidget(self.error)
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Save | QDialogButtonBox.StandardButton.Cancel)
        buttons.accepted.connect(self._accept)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)

    # ---------------------------------------------------------------- abas
    def _general_tab(self, state: dict, prefs: dict) -> QWidget:
        page = QWidget()
        form = QFormLayout(page)
        self.nick = QLineEdit(state.get("nick", ""))
        self.nick.setMaxLength(24)
        form.addRow(_("Your nickname:"), self.nick)

        self.media = QComboBox()
        for value, label in (("ask", _("Ask before saving")), ("auto", _("Save automatically")), ("off", _("Do not receive"))):
            self.media.addItem(label, value)
        idx = self.media.findData(state.get("media_mode", "ask"))
        self.media.setCurrentIndex(max(0, idx))
        form.addRow(_("Received files:"), self.media)

        self.notify = QCheckBox(_("Notify about new private messages and mentions"))
        self.notify.setChecked(prefs.get("notify", True))
        form.addRow("", self.notify)

        ident = QLabel(
            "<small>" + _("Your npub: {npub}").format(npub=f"<code>{state.get('npub', '')}</code>") + "<br>"
            + _("Your Bluetooth id: {id}").format(id=f"<code>{state.get('peer_id', '')}</code>") + "</small>"
        )
        ident.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        ident.setWordWrap(True)
        form.addRow(ident)
        return page

    def _internet_tab(self, state: dict) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        form = QFormLayout()
        self.default_net = QLineEdit(state.get("default_net", ""))
        self.default_net.setPlaceholderText(_("e.g. {example}").format(example="6g"))
        form.addRow(_("Default internet region:"), self.default_net)

        self.tor = QComboBox()
        for value, label in (("auto", _("Automatic (uses Tor if it is running)")), ("strict", _("Always through Tor (does not connect without it)")), ("off", _("Off"))):
            self.tor.addItem(label, value)
        idx = self.tor.findData(state.get("tor_mode", "auto"))
        self.tor.setCurrentIndex(max(0, idx))
        form.addRow(_("Tor (internet):"), self.tor)

        self.pow = QSpinBox()
        self.pow.setRange(0, 24)
        self.pow.setValue(int(state.get("pow", 8) or 0))
        self.pow.setToolTip(_("Anti-spam proof of work on internet messages. High values make sending slow."))
        form.addRow(_("Proof of work (bits):"), self.pow)
        layout.addLayout(form)

        box = QGroupBox(_("Your relays"))
        bl = QVBoxLayout(box)
        hint = QLabel(_("KChat already picks relays by region. The ones you add here are always used, "
                        "in any region, and take effect immediately."))
        hint.setWordWrap(True)
        bl.addWidget(hint)
        row = QHBoxLayout()
        self.relay_edit = QLineEdit()
        self.relay_edit.setPlaceholderText("wss://relay.example.com")
        self.relay_edit.setMaxLength(200)
        self.relay_edit.installEventFilter(self)
        row.addWidget(self.relay_edit, 1)
        self.relay_add_btn = QPushButton(theme.icon("list-add"), _("Add"))
        self.relay_add_btn.setAutoDefault(False)
        self.relay_add_btn.setEnabled(False)
        self.relay_add_btn.clicked.connect(self._add_relay)
        self.relay_edit.textChanged.connect(self._on_relay_text)
        row.addWidget(self.relay_add_btn)
        bl.addLayout(row)
        self.relays = QListWidget()
        self.relays.setMinimumHeight(110)
        bl.addWidget(self.relays, 1)
        foot = QHBoxLayout()
        self.relay_status = QLabel()
        self.relay_status.setWordWrap(True)
        foot.addWidget(self.relay_status, 1)
        self.relay_remove_btn = QPushButton(theme.icon("list-remove"), _("Remove"))
        self.relay_remove_btn.setAutoDefault(False)
        self.relay_remove_btn.clicked.connect(self._remove_relay)
        foot.addWidget(self.relay_remove_btn)
        bl.addLayout(foot)
        layout.addWidget(box, 1)
        self.relays.currentItemChanged.connect(lambda cur, _prev: self.relay_remove_btn.setEnabled(cur is not None))
        self.relay_remove_btn.setEnabled(False)
        self.show_relays(state)
        return page

    def _system_tab(self, prefs: dict, tray_icons: dict) -> QWidget:
        page = QWidget()
        form = QFormLayout(page)
        self.autostart = QCheckBox(_("Start with the system"))
        self.autostart.setChecked(prefs.get("autostart", False))
        form.addRow("", self.autostart)
        self.tray = QCheckBox(_("Keep running in the system tray when the window is closed"))
        self.tray.setChecked(prefs.get("tray", False))
        form.addRow("", self.tray)
        self.tray_icon = QComboBox()
        for value, label in (("symbolic", _("Symbolic (follows the panel color)")), ("color", _("Colored (the app icon)"))):
            self.tray_icon.addItem(tray_icons.get(value, QIcon()), label, value)
        self.tray_icon.setCurrentIndex(max(0, self.tray_icon.findData(prefs.get("tray_icon", "symbolic"))))
        form.addRow(_("Tray icon:"), self.tray_icon)
        self.start_hint = QLabel()
        self.start_hint.setWordWrap(True)
        form.addRow(self.start_hint)
        for c in (self.autostart, self.tray):
            c.toggled.connect(self._refresh_system)
        self._refresh_system()
        return page

    def _refresh_system(self):
        self.tray_icon.setEnabled(self.tray.isChecked())
        if not self.autostart.isChecked():
            self.start_hint.clear()
        elif self.tray.isChecked():
            self.start_hint.setText(_("When the computer starts, KChat opens only in the system tray."))
        else:
            self.start_hint.setText(_("When the computer starts, KChat opens minimized. Turn on the tray option to open it only there."))

    # -------------------------------------------------------------- relays
    def show_relays(self, state: dict):
        """Atualiza a lista com a situação de cada relay (chamado também com o diálogo aberto)."""
        items = (state.get("relays") or {}).get("custom") or []
        current = self.relays.currentItem()
        selected = current.data(Qt.ItemDataRole.UserRole) if current else None
        self.relays.clear()
        for r in items:
            status = _("connected") if r.get("up") else (_("not connected") if r.get("error") else _("connecting…"))
            item = QListWidgetItem(f"{r['url']} — {status}")
            item.setData(Qt.ItemDataRole.UserRole, r["url"])
            item.setForeground(QColor(theme.POSITIVE if r.get("up") else theme.NEUTRAL))
            if r.get("error") and not r.get("up"):
                item.setToolTip(r["error"])
            self.relays.addItem(item)
            if r["url"] == selected:
                self.relays.setCurrentItem(item)

    def _on_relay_text(self, text: str):
        self.relay_add_btn.setEnabled(bool(text.strip()))
        self.relay_status.clear()

    def _add_relay(self):
        url = self.relay_edit.text().strip()
        if url and self.relay_add_btn.isEnabled():
            self.relay_add_btn.setEnabled(False)       # até o núcleo responder
            self.relay_add.emit(url)

    def _remove_relay(self):
        item = self.relays.currentItem()
        if item:
            self.relay_remove.emit(item.data(Qt.ItemDataRole.UserRole))

    def relay_added(self, ok: bool, text: str):
        if ok:
            self.relay_edit.clear()
        self.relay_add_btn.setEnabled(bool(self.relay_edit.text().strip()))
        self._relay_result(ok, _("Added: {relay}").format(relay=text) if ok else text)

    def relay_removed(self, ok: bool, text: str):
        self._relay_result(ok, _("Removed: {relay}").format(relay=text) if ok else text)

    def _relay_result(self, ok: bool, text: str):
        self.relay_status.setStyleSheet("" if ok else f"color: {theme.NEGATIVE};")
        self.relay_status.setText(text)

    def eventFilter(self, obj, e):
        # Enter no campo do relay adiciona, em vez de salvar e fechar as configurações.
        if obj is self.relay_edit and e.type() == QEvent.Type.KeyPress \
                and e.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter):
            self._add_relay()
            return True
        return super().eventFilter(obj, e)

    # -------------------------------------------------------------- salvar
    def _accept(self):
        gh = normalize_geohash(self.default_net.text())
        if gh and not GEOHASH_RE.match(gh):
            self.tabs.setCurrentIndex(1)
            self.error.setText(_("Invalid default region."))
            return
        if not self.nick.text().strip():
            self.tabs.setCurrentIndex(0)
            self.error.setText(_("The nickname cannot be empty."))
            return
        if self.relay_edit.text().strip():
            self.tabs.setCurrentIndex(1)
            self.error.setText(_("A relay was typed but not added: click Add or clear the text."))
            return
        self.accept()

    def values(self) -> dict:
        return {
            "nick": self.nick.text().strip(),
            "default_net": normalize_geohash(self.default_net.text()),
            "media_mode": self.media.currentData(),
            "tor_mode": self.tor.currentData(),
            "pow": self.pow.value(),
            "notify": self.notify.isChecked(),
            "tray": self.tray.isChecked(),
            "tray_icon": self.tray_icon.currentData(),
            "autostart": self.autostart.isChecked(),
        }


class SendFileDialog(QDialog):
    """Confirma o envio: prévia, tamanho, redução de foto e avisos de compatibilidade."""

    def __init__(self, path: str, room_title: str, private: bool, parent=None):
        super().__init__(parent)
        from kchat import media
        self.media = media
        self.setWindowTitle(_("Send via Bluetooth"))
        self.setMinimumWidth(460)
        self.original = path
        self.private = private
        self.mime = media.mime_of(path)
        self.kind = media.kind_of(self.mime)
        self._reduced: str = ""
        layout = QVBoxLayout(self)

        top = QHBoxLayout()
        self.preview = QLabel()
        self.preview.setFixedSize(140, 140)
        self.preview.setAlignment(Qt.AlignmentFlag.AlignCenter)
        top.addWidget(self.preview)
        info = QVBoxLayout()
        name = QLabel(f"<b>{os.path.basename(path)}</b>")
        name.setWordWrap(True)
        name.setTextFormat(Qt.TextFormat.RichText)
        info.addWidget(name)
        self.size_lbl = QLabel()
        info.addWidget(self.size_lbl)
        dest = QLabel((_("To: {room} (private, encrypted)") if private else _("To: {room} (everyone nearby)")).format(room=room_title))
        dest.setWordWrap(True)
        info.addWidget(dest)
        info.addStretch()
        top.addLayout(info, 1)
        layout.addLayout(top)

        self.reduce = QCheckBox(_("Shrink photo to {pixels} px (like the BitChat app; sends much faster)").format(pixels=media.IMAGE_MAX_SIDE))
        self.reduce.setVisible(self.kind == "image")
        self.reduce.setChecked(self.kind == "image")
        self.reduce.toggled.connect(self._refresh)
        layout.addWidget(self.reduce)

        self.warn = QLabel()
        self.warn.setWordWrap(True)
        self.warn.setStyleSheet(f"color: {theme.NEUTRAL};")
        layout.addWidget(self.warn)
        self.error = QLabel()
        self.error.setWordWrap(True)
        self.error.setStyleSheet(f"color: {theme.NEGATIVE};")
        layout.addWidget(self.error)

        self.buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        self.buttons.button(QDialogButtonBox.StandardButton.Ok).setText(_("Send"))
        self.buttons.accepted.connect(self.accept)
        self.buttons.rejected.connect(self.reject)
        layout.addWidget(self.buttons)
        self._refresh()

    def path_to_send(self) -> str:
        return self._reduced if (self.kind == "image" and self.reduce.isChecked() and self._reduced) else self.original

    def _refresh(self):
        from PyQt6.QtGui import QPixmap
        media = self.media
        if self.kind == "image" and self.reduce.isChecked() and not self._reduced:
            self._reduced = media.prepare_image(self.original) or ""
            if not self._reduced:
                self.reduce.setChecked(False)
                self.reduce.setEnabled(False)
        path = self.path_to_send()
        if self.kind == "image":
            pm = QPixmap(path)
            if not pm.isNull():
                self.preview.setPixmap(pm.scaled(140, 140, Qt.AspectRatioMode.KeepAspectRatio,
                                                 Qt.TransformationMode.SmoothTransformation))
        else:
            ic = theme.icon(media.icon_name_for(self.mime), "application-octet-stream")
            if ic.isNull():
                ext = os.path.splitext(self.original)[1][1:5].upper() or "?"
                self.preview.setText(f"<span style='font-size:28pt; font-weight:bold'>{ext}</span>")
            else:
                self.preview.setPixmap(ic.pixmap(96, 96))
        try:
            size = os.path.getsize(path)
        except OSError:
            size = 0
        secs = media.estimate_seconds(size)
        eta = f"{secs} s" if secs < 90 else f"{secs // 60} min {secs % 60:02d} s"
        self.size_lbl.setText(f"{media.human_size(size)} · {self.mime} · " + _("estimated time: ~{time}").format(time=eta))
        warns = media.compat_warnings(self.mime, size, self.private)
        self.warn.setText("\n".join("⚠ " + w for w in warns))
        self.warn.setVisible(bool(warns))
        too_big = size > media.MAX_FILE_BYTES
        empty = size == 0
        self.error.setText(_("Empty or unreadable file.") if empty else
                           (_("Larger than 2 MB: it cannot be sent via Bluetooth.") +
                            (" " + _("Check “Shrink photo”.") if self.kind == "image" and not self.reduce.isChecked() else ""))
                           if too_big else "")
        self.error.setVisible(too_big or empty)
        self.buttons.button(QDialogButtonBox.StandardButton.Ok).setEnabled(not too_big and not empty)


class Banner(QFrame):
    """Faixa de aviso no estilo KMessageWidget (informação/alerta/erro)."""

    COLORS = {"info": "#3daee9", "positive": theme.POSITIVE, "warning": theme.NEUTRAL, "error": theme.NEGATIVE}

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setObjectName("banner")
        layout = QHBoxLayout(self)
        layout.setContentsMargins(10, 6, 6, 6)
        self.icon_lbl = QLabel()
        layout.addWidget(self.icon_lbl)
        self.text = QLabel()
        self.text.setWordWrap(True)
        self.text.setTextFormat(Qt.TextFormat.PlainText)
        layout.addWidget(self.text, 1)
        self._buttons: list = []
        self._btn_layout = QHBoxLayout()
        layout.addLayout(self._btn_layout)
        self.close_btn = QPushButton(theme.icon("dialog-close", "window-close"), "")
        self.close_btn.setFlat(True)
        self.close_btn.setToolTip(_("Close message"))
        self.close_btn.clicked.connect(self.hide)
        layout.addWidget(self.close_btn)
        self.hide()

    def show_message(self, text: str, level: str = "info", actions=(), closable: bool = True):
        color = self.COLORS.get(level, self.COLORS["info"])
        self.setStyleSheet(
            f"QFrame#banner {{ border: 1px solid {color}; border-radius: 6px;"
            f" background: rgba({int(color[1:3], 16)}, {int(color[3:5], 16)}, {int(color[5:7], 16)}, 38); }}"
        )
        icon_name = {"info": "dialog-information", "positive": "dialog-positive",
                     "warning": "dialog-warning", "error": "dialog-error"}.get(level, "dialog-information")
        self.icon_lbl.setPixmap(theme.icon(icon_name).pixmap(20, 20))
        self.text.setText(text)
        for b in self._buttons:
            b.deleteLater()
        self._buttons = []
        for label, callback in actions:
            b = QPushButton(label)
            b.clicked.connect(callback)
            self._btn_layout.addWidget(b)
            self._buttons.append(b)
        self.close_btn.setVisible(closable)
        self.show()
