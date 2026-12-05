#!/usr/bin/env python3
"""KChat entry point. `kchat --help` lists the options (see _usage)."""
import os
import signal
import sys

if __package__ in (None, ""):
    sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from kchat import APP_ID, APP_NAME, APP_VERSION, ICON_PATH  # noqa: E402  (sem Qt)
from kchat.i18n import _, install_qt_translators  # noqa: E402
from kchat.autostart import BACKGROUND_FLAG  # noqa: E402
from kchat.paths import find_core_binary  # noqa: E402

TERMINAL_FLAGS = {"--no-ui", "--no-iu", "--tui", "--terminal"}
CORE_FLAGS = {"--probe"}


def _usage() -> str:
    return _(
        "Usage:\n"
        "  {app}                   graphical interface\n"
        "  {app} --no-ui [channel] chat in the terminal (channel: mesh or a geohash, e.g. 6g)\n"
        "  {app} --probe           diagnostics: internet relays and Bluetooth devices\n"
        "  {app} --background      start hidden in the tray (used when starting with the system)\n"
        "  {app} --version         show the version\n"
        "\n"
        "Inside the terminal mode, /help lists the commands."
    ).format(app=APP_ID)


def _exec_core(args):
    """Substitui este processo pelo núcleo (modo terminal): sem Qt, sem Python no meio."""
    core = find_core_binary()
    if not core:
        sys.stderr.write(_("KChat: the kchat-core program was not found. Run install.sh again.") + "\n")
        sys.exit(1)
    os.execv(core, [core, *args])


def _has_display() -> bool:
    return bool(os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY"))


def _dispatch_cli(argv):
    """Trata opções de linha de comando que não precisam da interface gráfica."""
    args = argv[1:]
    if any(a in ("--help", "-h") for a in args):
        print(_usage())
        sys.exit(0)
    if any(a in ("--version", "-V") for a in args):
        print(f"{APP_NAME} {APP_VERSION}")
        sys.exit(0)
    if any(a in TERMINAL_FLAGS for a in args):
        _exec_core([a for a in args if a not in TERMINAL_FLAGS])
    if any(a in CORE_FLAGS for a in args):
        _exec_core(args)
    if not _has_display():
        if sys.stdin.isatty():
            sys.stderr.write(_("KChat: no graphical display, opening in terminal mode.") + "\n")
            _exec_core(args)
        sys.stderr.write(_("KChat: no graphical display. Use: {command}").format(command=f"{APP_ID} --no-ui") + "\n")
        sys.exit(1)


_dispatch_cli(sys.argv)

from PySide6.QtCore import QTimer  # noqa: E402
from PySide6.QtGui import QIcon  # noqa: E402
from PySide6.QtNetwork import QLocalServer, QLocalSocket  # noqa: E402
from PySide6.QtWidgets import QApplication  # noqa: E402


def _server_name() -> str:
    return f"{APP_ID}-{os.getuid()}"


def _activate_running_instance(background: bool) -> bool:
    """Se já há um KChat aberto, pede para ele aparecer (menos em segundo plano) e retorna True."""
    sock = QLocalSocket()
    sock.connectToServer(_server_name())
    if not sock.waitForConnected(400):
        return False
    if background:
        sock.disconnectFromServer()
        return True
    sock.write(b"show\n")
    sock.flush()
    sock.waitForBytesWritten(400)
    sock.disconnectFromServer()
    return True


def main() -> int:
    app = QApplication(sys.argv)
    app.setApplicationName(APP_ID)
    app.setApplicationDisplayName(APP_NAME)
    app.setApplicationVersion(APP_VERSION)
    app.setDesktopFileName(APP_ID)
    app.setOrganizationName("KChat")
    install_qt_translators(app)
    if os.path.exists(ICON_PATH):
        app.setWindowIcon(QIcon(ICON_PATH))
    app.setQuitOnLastWindowClosed(False)  # a janela decide (bandeja)

    background = BACKGROUND_FLAG in sys.argv[1:]
    if _activate_running_instance(background):
        return 0

    QLocalServer.removeServer(_server_name())  # limpa socket órfão de uma queda anterior
    server = QLocalServer()
    server.setSocketOptions(QLocalServer.SocketOption.UserAccessOption)
    server.listen(_server_name())

    from kchat.ui.main_window import MainWindow
    window = MainWindow()

    def on_connection():
        while server.hasPendingConnections():
            conn = server.nextPendingConnection()
            conn.readyRead.connect(lambda c=conn: (c.readAll(), window.show_and_raise()))
            conn.disconnected.connect(conn.deleteLater)

    server.newConnection.connect(on_connection)

    # Ctrl+C no terminal fecha direitinho (encerra o núcleo também).
    signal.signal(signal.SIGINT, lambda *_: window.quit_app())
    signal.signal(signal.SIGTERM, lambda *_: window.quit_app())
    pump = QTimer()
    pump.start(300)
    pump.timeout.connect(lambda: None)  # deixa o Python tratar sinais

    if background:
        window.start_in_background()
    else:
        window.show()
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
