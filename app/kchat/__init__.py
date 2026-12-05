"""KChat — Bluetooth chat for KDE Plasma (interface for the BitChat core)."""
import os

from kchat.i18n import _

__author__ = "MarleyS439"
__license__ = "LicenseRef-proprietary"  # free to use; no redistribution or modification (see LICENSE)
__url__ = "https://github.com/MarleyS439/kchat"

_HERE = os.path.dirname(os.path.abspath(__file__))


def _read_edition() -> str:
    """Edição instalada: "" (normal) ou "teste" (instalada com ./install.sh --teste).

    A edição de teste usa nomes próprios (comando, menu, janela, instância única,
    logs) para conviver com a normal sem conflito. Identidade e Bluetooth são os
    mesmos, por isso só uma das duas roda por vez.
    """
    env = os.environ.get("KCHAT_EDITION", "").strip().lower()
    if env:
        return env
    try:
        with open(os.path.join(_HERE, "EDITION"), encoding="utf-8") as f:
            return f.read().strip().lower()
    except OSError:
        return ""


EDITION = _read_edition()
IS_TEST = EDITION == "teste"
APP_ID = "kchat-teste" if IS_TEST else "kchat"          # comando, .desktop, instância única, logs
APP_NAME = _("KChat (media test)") if IS_TEST else "KChat"
APP_VERSION = "1.3.0-teste" if IS_TEST else "1.3.0"
ICON_PATH = os.path.join(_HERE, "assets", f"{APP_ID}.svg")
if not os.path.exists(ICON_PATH):
    ICON_PATH = os.path.join(_HERE, "assets", "kchat.svg")
