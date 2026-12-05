"""
Ponte entre a interface e o núcleo Rust (kchat-core --ipc).

O núcleo roda como processo filho e conversa por JSON Lines em stdin/stdout.
Se ele cair, é reiniciado automaticamente com espera crescente; respostas a
comandos pendentes são entregues como falha, nunca ficam penduradas.
"""
from __future__ import annotations

import json
import os
import time
from typing import Callable, Dict, Optional

from PyQt6.QtCore import QObject, QProcess, QProcessEnvironment, QTimer, pyqtSignal

from kchat.i18n import _
from kchat.paths import find_core_binary

ResultCallback = Callable[[bool, str], None]

PROTOCOL_VERSION = 1
MAX_BUFFER = 8 * 1024 * 1024        # linha sem '\n' maior que isso = lixo, descarta
COMMAND_TIMEOUT_MS = 15000
RESTART_DELAYS_MS = [500, 1000, 2000, 5000, 10000, 30000]
EXIT_ALREADY_RUNNING = 3


def debug_log_path() -> str:
    from kchat import APP_ID
    base = os.environ.get("XDG_STATE_HOME", os.path.expanduser("~/.local/state"))
    return os.path.join(base, APP_ID, "ble-debug.log")


class CoreClient(QObject):
    # Ciclo de vida
    connected = pyqtSignal(dict)          # evento hello
    disconnected = pyqtSignal(str)        # motivo
    fatal = pyqtSignal(str)               # não dá para iniciar (binário ausente etc.)
    already_running = pyqtSignal(str)     # outra instância (terminal) usando o Bluetooth
    # Eventos do núcleo
    state_changed = pyqtSignal(dict)
    messages_received = pyqtSignal(list)
    note_received = pyqtSignal(str)
    dm_alert = pyqtSignal(str)
    file_saved = pyqtSignal(str)
    room_cleared = pyqtSignal(str)
    blescan_result = pyqtSignal(list)
    transfer_update = pyqtSignal(dict)
    globe_data = pyqtSignal(dict)         # regiões dos relays (e o mapa, ao abrir)
    globe_results = pyqtSignal(str, list) # busca, lugares encontrados
    globe_point = pyqtSignal(dict)        # lugar clicado no globo

    def __init__(self, parent=None):
        super().__init__(parent)
        self._binary = find_core_binary()
        self._proc: Optional[QProcess] = None
        self._buffer = bytearray()
        self._next_id = 1
        self._pending: Dict[int, ResultCallback] = {}
        self._pending_timers: Dict[int, QTimer] = {}
        self._restart_attempt = 0
        self._last_start = 0.0
        self._stopping = False
        self._ready = False
        self._restart_timer = QTimer(self)
        self._restart_timer.setSingleShot(True)
        self._restart_timer.timeout.connect(self._spawn)

    # ------------------------------------------------------------------ API
    @property
    def binary(self) -> Optional[str]:
        return self._binary

    @property
    def is_ready(self) -> bool:
        return self._ready

    def start(self):
        self._stopping = False
        if not self._binary:
            self.fatal.emit(
                _("The kchat-core program was not found.\n"
                  "Install KChat again with install.sh (see the README).")
            )
            return
        self._spawn()

    def stop(self, wait_ms: int = 2500):
        """Encerra o núcleo com educação (quit), depois à força."""
        self._stopping = True
        self._restart_timer.stop()
        proc = self._proc
        if proc is None or proc.state() == QProcess.ProcessState.NotRunning:
            return
        self._write({"id": 0, "cmd": "quit"})
        proc.closeWriteChannel()
        if not proc.waitForFinished(wait_ms):
            proc.terminate()
            if not proc.waitForFinished(1000):
                proc.kill()
                proc.waitForFinished(500)

    def restart(self):
        """Reinício pedido (ex.: após apagar identidade)."""
        self.stop()
        self._restart_attempt = 0
        self._stopping = False
        self._spawn()

    def command(self, cmd: str, callback: Optional[ResultCallback] = None, **args) -> int:
        """Envia um comando; callback(ok, texto) é chamado sempre (inclusive em falha/timeout)."""
        cid = self._next_id
        self._next_id += 1
        if not self._ready:
            if callback:
                QTimer.singleShot(0, lambda: callback(False, _("The core is not ready yet.")))
            return cid
        if callback:
            self._pending[cid] = callback
            timer = QTimer(self)
            timer.setSingleShot(True)
            timer.timeout.connect(lambda c=cid: self._finish(c, False, _("No answer from the core (timed out).")))
            timer.start(COMMAND_TIMEOUT_MS if cmd not in ("blescan", "tor") else 60000)
            self._pending_timers[cid] = timer
        payload = {"id": cid, "cmd": cmd}
        payload.update(args)
        if not self._write(payload):
            self._finish(cid, False, _("Could not talk to the core."))
        return cid

    # ------------------------------------------------------------- internals
    def _spawn(self):
        if self._stopping:
            return
        self._ready = False
        self._buffer.clear()
        proc = QProcess(self)
        env = QProcessEnvironment.systemEnvironment()
        env.insert("RUST_BACKTRACE", "1")
        from kchat import APP_ID
        if not env.contains("KCHAT_DEBUG_LOG"):
            # Registro do tráfego Bluetooth para diagnóstico: tamanhos e tipos de pacote,
            # nunca o conteúdo. Rotaciona em 5 MB (no máx. ~10 MB em disco).
            env.insert("KCHAT_DEBUG_LOG", debug_log_path())
        proc.setProcessEnvironment(env)
        # stderr do núcleo vai para o log; stdout é só protocolo.
        log_dir = os.path.join(os.environ.get("XDG_STATE_HOME", os.path.expanduser("~/.local/state")), APP_ID)
        os.makedirs(log_dir, exist_ok=True)
        log_path = os.path.join(log_dir, "core-stderr.log")
        try:  # rotação simples: mantém o log abaixo de ~5 MB
            if os.path.getsize(log_path) > 5 * 1024 * 1024:
                os.replace(log_path, log_path + ".1")
        except OSError:
            pass
        proc.setStandardErrorFile(log_path, QProcess.OpenModeFlag.Append)
        proc.readyReadStandardOutput.connect(self._on_stdout)
        proc.finished.connect(self._on_finished)
        proc.errorOccurred.connect(self._on_error)
        self._proc = proc
        self._last_start = time.monotonic()
        proc.start(self._binary, ["--ipc"])

    def _write(self, payload: dict) -> bool:
        proc = self._proc
        if proc is None or proc.state() != QProcess.ProcessState.Running:
            return False
        data = (json.dumps(payload, ensure_ascii=False) + "\n").encode("utf-8")
        return proc.write(data) == len(data)

    def _finish(self, cid: int, ok: bool, text: str):
        timer = self._pending_timers.pop(cid, None)
        if timer:
            timer.stop()
            timer.deleteLater()
        cb = self._pending.pop(cid, None)
        if cb:
            try:
                cb(ok, text)
            except Exception as e:  # um callback com bug não derruba a ponte
                self.note_received.emit(_("Internal error in the interface: {error}").format(error=e))

    def _fail_all_pending(self, reason: str):
        for cid in list(self._pending):
            self._finish(cid, False, reason)

    def _on_stdout(self):
        proc = self._proc
        if proc is None:
            return
        self._buffer += bytes(proc.readAllStandardOutput())
        while True:
            nl = self._buffer.find(b"\n")
            if nl < 0:
                if len(self._buffer) > MAX_BUFFER:
                    self._buffer.clear()
                break
            line = bytes(self._buffer[:nl])
            del self._buffer[: nl + 1]
            if not line.strip():
                continue
            try:
                event = json.loads(line.decode("utf-8", errors="replace"))
            except ValueError:
                continue
            if isinstance(event, dict):
                self._dispatch(event)

    def _dispatch(self, ev: dict):
        t = ev.get("t")
        if t == "fatal":
            # Erro definitivo (ex.: KChat já aberto no terminal): não reinicia em loop.
            self._stopping = True
            text = str(ev.get("text") or _("Fatal error in the core."))
            if ev.get("code") == "already_running":
                self.already_running.emit(text)
            else:
                self.fatal.emit(text)
            return
        if t == "hello":
            if ev.get("protocol") != PROTOCOL_VERSION:
                self.fatal.emit(
                    _("Incompatible core version (protocol {found}, expected {expected}). "
                      "Install KChat again with install.sh.").format(found=ev.get("protocol"), expected=PROTOCOL_VERSION)
                )
                self.stop()
                return
            self._ready = True
            self.connected.emit(ev)
        elif t == "state":
            self.state_changed.emit(ev)
            # Ficou de pé por um tempo: zera a contagem de reinícios.
            if time.monotonic() - self._last_start > 30:
                self._restart_attempt = 0
        elif t == "msgs":
            items = ev.get("items")
            if isinstance(items, list):
                self.messages_received.emit(items)
        elif t == "result":
            cid = ev.get("id")
            if isinstance(cid, int):
                self._finish(cid, bool(ev.get("ok")), str(ev.get("text") or ""))
        elif t == "note":
            self.note_received.emit(str(ev.get("text") or ""))
        elif t == "dm_alert":
            self.dm_alert.emit(str(ev.get("text") or ""))
        elif t == "file_saved":
            self.file_saved.emit(str(ev.get("path") or ""))
        elif t == "cleared":
            self.room_cleared.emit(str(ev.get("room") or ""))
        elif t == "transfer":
            self.transfer_update.emit(ev)
        elif t == "globe":
            self.globe_data.emit(ev)
        elif t == "globe_results":
            self.globe_results.emit(str(ev.get("query") or ""), list(ev.get("items") or []))
        elif t == "globe_point":
            self.globe_point.emit(dict(ev.get("item") or {}))
        elif t == "blescan":
            self.blescan_result.emit(list(ev.get("devices") or []))

    def _on_error(self, err: QProcess.ProcessError):
        if err == QProcess.ProcessError.FailedToStart:
            self._ready = False
            self.fatal.emit(_("Could not start the core:\n{path}").format(path=self._binary))

    def _on_finished(self, code: int, status: QProcess.ExitStatus):
        was_ready = self._ready
        self._ready = False
        self._fail_all_pending(_("The core was closed."))
        if self._proc is not None:
            self._proc.deleteLater()
            self._proc = None
        if self._stopping:
            return
        if code == EXIT_ALREADY_RUNNING:
            self._stopping = True
            self.already_running.emit(_("KChat is already open somewhere else (in a terminal?)."))
            return
        crashed = status == QProcess.ExitStatus.CrashExit or code != 0
        reason = _("The core stopped unexpectedly.") if crashed else _("The core was restarted.")
        if was_ready or crashed:
            self.disconnected.emit(reason)
        delay = RESTART_DELAYS_MS[min(self._restart_attempt, len(RESTART_DELAYS_MS) - 1)]
        self._restart_attempt += 1
        self._restart_timer.start(delay)
