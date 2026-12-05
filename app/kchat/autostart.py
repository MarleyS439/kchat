"""Iniciar com o sistema: atalho em ~/.config/autostart (padrão XDG, usado pelo Plasma)."""
from __future__ import annotations

import os
import sys

from kchat import APP_ID, APP_NAME
from kchat.i18n import _

BACKGROUND_FLAG = "--background"


def _path() -> str:
    base = os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config")
    return os.path.join(base, "autostart", f"{APP_ID}.desktop")


def _quote(arg: str) -> str:
    """Argumento de Exec= entre aspas, com os escapes da especificação .desktop."""
    for ch in ("\\", '"', "`", "$"):
        arg = arg.replace(ch, "\\" + ch)
    return '"' + arg.replace("\\", "\\\\").replace("%", "%%") + '"'


def _command() -> str:
    launcher = os.path.expanduser(f"~/.local/bin/{APP_ID}")
    if os.access(launcher, os.X_OK):
        return f"{_quote(launcher)} {BACKGROUND_FLAG}"
    main = os.path.join(os.path.dirname(os.path.abspath(__file__)), "main.py")     # rodando do código-fonte
    return f"{_quote(sys.executable)} {_quote(main)} {BACKGROUND_FLAG}"


def is_enabled() -> bool:
    try:
        with open(_path(), encoding="utf-8") as f:
            lines = [line.strip().replace(" ", "").lower() for line in f]
    except (OSError, UnicodeDecodeError):
        return False
    # As Configurações do Sistema desligam a entrada sem apagar o arquivo.
    return "hidden=true" not in lines and "x-gnome-autostart-enabled=false" not in lines


def set_enabled(on: bool):
    """Liga ou desliga; levanta OSError se não der para gravar."""
    path = _path()
    if not on:
        try:
            os.remove(path)
        except FileNotFoundError:
            pass
        return
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(
            "[Desktop Entry]\n"
            "Type=Application\n"
            f"Name={APP_NAME}\n"
            f"Comment={_('Starts KChat with the system')}\n"
            f"Exec={_command()}\n"
            f"Icon={APP_ID}\n"
            "Terminal=false\n"
            "StartupNotify=false\n"
        )
    os.replace(tmp, path)
