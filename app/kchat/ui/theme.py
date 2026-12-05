"""Cores e ícones que seguem a paleta do Plasma (Breeze, Kvantum, claro/escuro)."""
from __future__ import annotations

import hashlib

from PySide6.QtGui import QColor, QIcon, QPalette
from PySide6.QtWidgets import QApplication


def is_dark() -> bool:
    return QApplication.palette().color(QPalette.ColorRole.Window).lightness() < 128


def icon(name: str, *fallbacks: str) -> QIcon:
    for n in (name, *fallbacks):
        ic = QIcon.fromTheme(n)
        if not ic.isNull():
            return ic
    return QIcon()


def color_for(key: str) -> QColor:
    """Cor estável e legível por pessoa (mesmo apelido → mesma cor)."""
    h = int(hashlib.sha1((key or "?").encode("utf-8")).hexdigest()[:6], 16) % 360
    c = QColor()
    if is_dark():
        c.setHsl(h, 150, 170)
    else:
        c.setHsl(h, 170, 85)
    return c


def mix(a: QColor, b: QColor, t: float) -> QColor:
    return QColor(
        int(a.red() + (b.red() - a.red()) * t),
        int(a.green() + (b.green() - a.green()) * t),
        int(a.blue() + (b.blue() - a.blue()) * t),
    )


def palette_color(role: QPalette.ColorRole) -> QColor:
    return QApplication.palette().color(role)


POSITIVE = "#27ae60"
NEUTRAL = "#f67400"
NEGATIVE = "#da4453"
INACTIVE = "#7f8c8d"
