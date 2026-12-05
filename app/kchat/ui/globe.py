"""Globo 3D dos relays (/globe): ver, pesquisar e escolher uma região."""
from __future__ import annotations

import math
from typing import List, Optional, Tuple

from PyQt6.QtCore import QEasingCurve, QEvent, QPointF, QRectF, QSize, Qt, QVariantAnimation, pyqtSignal
from PyQt6.QtGui import (
    QBrush, QColor, QFontMetricsF, QPainter, QPainterPath, QPalette, QPen, QPolygonF, QRadialGradient,
)
from PyQt6.QtWidgets import (
    QApplication, QCheckBox, QComboBox, QDialog, QFormLayout, QGroupBox, QHBoxLayout, QLabel, QLineEdit,
    QListWidget, QListWidgetItem, QPushButton, QStyle, QToolButton, QToolTip, QVBoxLayout, QWidget,
)

from kchat import geohash
from kchat.i18n import _, ngettext
from kchat.ui import theme

Vec = Tuple[float, float, float]

MIN_ZOOM, MAX_ZOOM = 0.8, 12.0
MAX_PITCH = 85.0
ROLE_HIT = Qt.ItemDataRole.UserRole + 1

PRECISIONS = [(2, _("Region (2 letters)")), (4, _("State (4 letters)")), (5, _("City (5 letters)")),
              (6, _("Neighborhood (6 letters)"))]


# ------------------------------------------------------------------ geometria
def unit(lat: float, lon: float) -> Vec:
    la, lo = math.radians(lat), math.radians(lon)
    return math.cos(la) * math.cos(lo), math.cos(la) * math.sin(lo), math.sin(la)


def densify(coords: List[Tuple[float, float]], step: float = 4.0) -> List[Tuple[float, float]]:
    """Divide trechos longos para acompanharem a curva da esfera."""
    out = coords[:1]
    for (lon1, lat1), (lon2, lat2) in zip(coords, coords[1:]):
        n = max(1, math.ceil(max(abs(lon2 - lon1), abs(lat2 - lat1)) / step))
        out += [(lon1 + (lon2 - lon1) * i / n, lat1 + (lat2 - lat1) * i / n) for i in range(1, n + 1)]
    return out


def inside(lat: float, lon: float, ring: List[Tuple[float, float]]) -> bool:
    """O ponto está dentro do polígono? (no plano lon/lat, como o mapa original)"""
    odd = False
    for (x1, y1), (x2, y2) in zip(ring, ring[1:]):
        if (y1 > lat) != (y2 > lat) and lon < (x2 - x1) * (lat - y1) / (y2 - y1) + x1:
            odd = not odd
    return odd


def is_map_edge(a: Tuple[float, float], b: Tuple[float, float]) -> bool:
    """Arestas que só existem no arquivo: o corte em ±180° e a base da Antártida."""
    return (abs(a[0]) >= 179.9 and abs(b[0]) >= 179.9) or (a[1] <= -89.9 and b[1] <= -89.9)


class Camera:
    """Projeção ortográfica: (lat, lon) no centro, esfera de raio 1."""

    def __init__(self, lat: float = 0.0, lon: float = 0.0):
        self.look_at(lat, lon)

    def look_at(self, lat: float, lon: float):
        self.lat = max(-MAX_PITCH, min(MAX_PITCH, lat))
        self.lon = (lon + 180.0) % 360.0 - 180.0
        la, lo = math.radians(self.lat), math.radians(self.lon)
        self.sin_lat, self.cos_lat = math.sin(la), math.cos(la)
        self.sin_lon, self.cos_lon = math.sin(lo), math.cos(lo)

    def project(self, v: Vec) -> Vec:
        """x para a direita, y para cima, z na direção de quem olha (z < 0: atrás)."""
        x, y, z = v
        c = x * self.cos_lon + y * self.sin_lon
        return (y * self.cos_lon - x * self.sin_lon,
                z * self.cos_lat - c * self.sin_lat,
                z * self.sin_lat + c * self.cos_lat)

    def unproject(self, x: float, y: float) -> Optional[Tuple[float, float]]:
        """(lat, lon) do ponto visível em (x, y), ou None fora do globo."""
        d = 1.0 - x * x - y * y
        if d < 0:
            return None
        z = math.sqrt(d)
        up = y * self.cos_lat + z * self.sin_lat
        c = z * self.cos_lat - y * self.sin_lat
        lon = math.atan2(c * self.sin_lon + x * self.cos_lon, c * self.cos_lon - x * self.sin_lon)
        return math.degrees(math.asin(max(-1.0, min(1.0, up)))), math.degrees(lon)

    def outline(self, vecs: List[Vec]) -> Tuple[List[Tuple[float, float]], bool]:
        """Contorno visível de um polígono e se ele foi cortado pela borda do globo.

        A parte de trás é levada para a borda. Sem nada visível, o contorno vem vazio.
        """
        sin_lat, cos_lat, sin_lon, cos_lon = self.sin_lat, self.cos_lat, self.sin_lon, self.cos_lon
        pts: List[Tuple[float, float]] = []
        visible = cut = False
        last_angle: Optional[float] = None
        for vx, vy, vz in vecs:             # project() embutido: laço quente
            d = vx * cos_lon + vy * sin_lon
            x, y = vy * cos_lon - vx * sin_lon, vz * cos_lat - d * sin_lat
            if vz * sin_lat + d * cos_lat >= 0:
                visible = True
                last_angle = None
                pts.append((x, y))
                continue
            cut = True
            angle = math.atan2(y, x)
            if last_angle is not None:
                # Dois pontos seguidos atrás: segue a borda, sem cortar caminho pelo globo.
                turn = (angle - last_angle + math.pi) % math.tau - math.pi
                n = int(abs(turn) / 0.06)
                pts += [(math.cos(last_angle + turn * i / (n + 1)), math.sin(last_angle + turn * i / (n + 1)))
                        for i in range(1, n + 1)]
            pts.append((math.cos(angle), math.sin(angle)))
            last_angle = angle
        return (pts if visible else []), cut


class Line:
    """Linha do mapa com o círculo que a envolve, para pular rápido o que está atrás do globo."""

    def __init__(self, vecs: List[Vec]):
        self.vecs = vecs
        n = [sum(c) / len(vecs) for c in zip(*vecs)]
        size = math.sqrt(sum(c * c for c in n)) or 1.0
        self.axis: Vec = (n[0] / size, n[1] / size, n[2] / size)
        cos_r = min(sum(a * b for a, b in zip(self.axis, v)) for v in vecs)
        # Some por inteiro quando o eixo está a mais de 90° + raio do centro da tela.
        self.hidden_z = -math.sqrt(max(0.0, 1.0 - cos_r * cos_r)) if cos_r > 0 else -2.0

    def may_show(self, camera: Camera) -> bool:
        return camera.project(self.axis)[2] >= self.hidden_z - 1e-6


class Shape(Line):
    """Polígono do mapa, pronto para projetar."""

    def __init__(self, flat: List[float]):
        self.ring = list(zip(flat[::2], flat[1::2]))
        dense = densify(self.ring)
        super().__init__([unit(lat, lon) for lon, lat in dense])
        # Trechos de litoral, sem as arestas artificiais.
        runs: List[List[Vec]] = [[]]
        for i, (a, b) in enumerate(zip(dense, dense[1:])):
            if is_map_edge(a, b):
                runs.append([])
                continue
            if not runs[-1]:
                runs[-1].append(self.vecs[i])
            runs[-1].append(self.vecs[i + 1])
        self.coast = [Line(run) for run in runs if run]


def summary(region: dict) -> str:
    relays = region.get("relays") or []
    n, up = len(relays), sum(r.get("state") == "up" for r in relays)
    text = ngettext("{n} relay", "{n} relays", n).format(n=n)
    return text + ", " + ngettext("{n} connected", "{n} connected", up).format(n=up) if up else text


def region_label(region: dict) -> str:
    name, country = region.get("name", ""), region.get("country", "")
    return name if country in ("", name) else f"{name}, {country}"


# --------------------------------------------------------------------- widget
class GlobeView(QWidget):
    region_clicked = pyqtSignal(int)
    point_clicked = pyqtSignal(float, float)

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setMinimumSize(320, 320)
        self.setMouseTracking(True)
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.setCursor(Qt.CursorShape.OpenHandCursor)
        self.setAccessibleName(_("Globe with the relay regions"))
        self.camera = Camera()
        self.zoom = 1.0
        self._land: List[Shape] = []
        self._water: List[Shape] = []
        self._borders: List[Line] = []
        self._grid = [Line([unit(lat, lon) for lat in range(-90, 91, 5)]) for lon in range(-180, 180, 30)]
        self._grid += [Line([unit(lat, lon) for lon in range(-180, 181, 5)]) for lat in range(-60, 61, 30)]
        self._regions: List[dict] = []
        self._region_vecs: List[Vec] = []
        self._home: Optional[Tuple[Vec, str]] = None
        self._target: Optional[Tuple[Vec, str, Optional[int]]] = None
        self._cell: List[Vec] = []
        self._markers: List[Tuple[int, float, float, float]] = []   # região, x, y, raio
        self._press: Optional[QPointF] = None
        self._last = QPointF()
        self._dragging = False
        self._anim = QVariantAnimation(self)
        self._anim.setStartValue(0.0)
        self._anim.setEndValue(1.0)
        self._anim.setEasingCurve(QEasingCurve.Type.InOutCubic)
        self._anim.valueChanged.connect(self._animate)
        self._path = (0.0, 0.0, 1.0, 0.0, 0.0, 1.0)

    def sizeHint(self) -> QSize:
        return QSize(640, 600)

    # ------------------------------------------------------------- conteúdo
    def set_world(self, world: dict):
        self._land = [Shape(f) for f in world.get("land") or []]
        self._water = [Shape(f) for f in world.get("water") or []]
        self._borders = [Line([unit(lat, lon) for lon, lat in densify(list(zip(f[::2], f[1::2])))])
                         for f in world.get("borders") or []]
        self.update()

    def set_regions(self, regions: List[dict], home: str):
        self._regions = regions
        self._region_vecs = [unit(r["lat"], r["lon"]) for r in regions]
        self._home = None
        if home:
            s, n, w, e = geohash.bbox(home)
            self._home = (unit((s + n) / 2, (w + e) / 2), f"#{home}")
        self.update()

    def set_target(self, hit: Optional[dict], channel: str = ""):
        """Marca o lugar escolhido e a área do canal dele."""
        self._target, self._cell = None, []
        if hit:
            region = hit["nearest"] if hit["kind"] == "relays" else None
            self._target = (unit(hit["lat"], hit["lon"]), hit["name"], region)
        if channel:
            s, n, w, e = geohash.bbox(channel)
            corners = [(w, s), (e, s), (e, n), (w, n), (w, s)]
            self._cell = [unit(lat, lon) for lon, lat in densify(corners, 2.0)]
        self.update()

    def fly_to(self, lat: float, lon: float, zoom: Optional[float] = None):
        lat = max(-MAX_PITCH, min(MAX_PITCH, lat))
        dlon = (lon - self.camera.lon + 180.0) % 360.0 - 180.0
        zoom = zoom or self.zoom
        self._anim.stop()
        self._path = (self.camera.lat, self.camera.lon, self.zoom, lat, self.camera.lon + dlon, zoom)
        # 0 quando as animações estão desligadas no Plasma.
        enabled = self.style().styleHint(QStyle.StyleHint.SH_Widget_Animation_Duration, None, self) > 0
        if enabled and self.isVisible():
            self._anim.setDuration(int(350 + 3 * min(150.0, abs(dlon) + abs(lat - self.camera.lat))))
            self._anim.start()
        else:
            self._animate(1.0)

    def _animate(self, t: float):
        lat0, lon0, z0, lat1, lon1, z1 = self._path
        self.camera.look_at(lat0 + (lat1 - lat0) * t, lon0 + (lon1 - lon0) * t)
        self.zoom = z0 * (z1 / z0) ** t
        self.update()

    def zoom_by(self, factor: float):
        self._anim.stop()
        self.zoom = max(MIN_ZOOM, min(MAX_ZOOM, self.zoom * factor))
        self.update()

    def rotate(self, dlat: float, dlon: float):
        self._anim.stop()
        self.camera.look_at(self.camera.lat + dlat, self.camera.lon + dlon)
        self.update()

    # -------------------------------------------------------------- desenho
    def _radius(self) -> float:
        return min(self.width(), self.height()) * 0.46 * self.zoom

    def _center(self) -> QPointF:
        return QPointF(self.width() / 2, self.height() / 2)

    def _draw_lines(self, p: QPainter, lines: List[Line], c: QPointF, radius: float):
        """Linhas abertas (litoral, fronteiras, grade), só a parte da frente."""
        cam, cx, cy = self.camera, c.x(), c.y()
        sin_lat, cos_lat, sin_lon, cos_lon = cam.sin_lat, cam.cos_lat, cam.sin_lon, cam.cos_lon
        for line in lines:
            if not line.may_show(cam):
                continue
            run: List[QPointF] = []
            for x, y, z in line.vecs:       # camera.project() embutido: é o laço mais quente
                d = x * cos_lon + y * sin_lon
                # Um pouco antes da borda, onde as linhas se amontoam.
                if z * sin_lat + d * cos_lat >= 0.05:
                    run.append(QPointF(cx + (y * cos_lon - x * sin_lon) * radius,
                                       cy - (z * cos_lat - d * sin_lat) * radius))
                elif run:
                    p.drawPolyline(QPolygonF(run))
                    run = []
            if run:
                p.drawPolyline(QPolygonF(run))

    def _draw_areas(self, p: QPainter, shapes: List[Shape], c: QPointF, radius: float):
        """Áreas preenchidas, recortadas na borda do globo."""
        back_lat, back_lon = -self.camera.lat, (self.camera.lon + 360.0) % 360.0 - 180.0
        for s in shapes:
            if not s.may_show(self.camera):
                continue
            pts, cut = self.camera.outline(s.vecs)
            if not pts:
                continue
            path = QPainterPath()
            path.setFillRule(Qt.FillRule.OddEvenFill)
            path.addPolygon(QPolygonF([QPointF(c.x() + x * radius, c.y() - y * radius) for x, y in pts]))
            # Se o polígono contém o ponto oposto, o contorno na borda sai pelo lado
            # contrário: somar o disco inteiro (par/ímpar) inverte de volta.
            if cut and inside(back_lat, back_lon, s.ring):
                path.addEllipse(c, radius, radius)
            p.drawPath(path)

    def paintEvent(self, _e):
        pal = self.palette()
        base, text = pal.color(QPalette.ColorRole.Base), pal.color(QPalette.ColorRole.Text)
        accent = pal.color(QPalette.ColorRole.Highlight)
        dark = base.lightness() < 128
        ocean = theme.mix(base, accent, 0.20 if dark else 0.16)
        land = theme.mix(base, text, 0.30 if dark else 0.24)
        line = theme.mix(land, text, 0.45)

        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        p.fillRect(self.rect(), base)
        c, radius = self._center(), self._radius()

        # Brilho em volta, oceano, terra
        glow = QRadialGradient(c, radius * 1.10)
        halo = QColor(accent)
        halo.setAlpha(90)
        glow.setColorAt(0.90, halo)
        halo.setAlpha(0)
        glow.setColorAt(1.0, halo)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QBrush(glow))
        p.drawEllipse(c, radius * 1.10, radius * 1.10)
        p.setBrush(ocean)
        p.drawEllipse(c, radius, radius)

        def pen(color: QColor, width: float, alpha: int = 255) -> QPen:
            col = QColor(color)
            col.setAlpha(alpha)
            return QPen(col, width)
        p.setPen(pen(text, 1.0, 28))
        self._draw_lines(p, self._grid, c, radius)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(land)
        self._draw_areas(p, self._land, c, radius)
        p.setBrush(ocean)
        self._draw_areas(p, self._water, c, radius)
        p.setBrush(Qt.BrushStyle.NoBrush)
        p.setPen(pen(line, 1.0, 110))
        self._draw_lines(p, self._borders, c, radius)
        p.setPen(pen(line, 1.0))
        self._draw_lines(p, [run for s in self._land + self._water for run in s.coast], c, radius)
        if self._cell:
            pts, _unused = self.camera.outline(self._cell)
            if pts:
                fill = QColor(text)
                fill.setAlpha(60)
                p.setBrush(fill)
                p.setPen(pen(text, 1.5))
                p.drawPolygon(QPolygonF([QPointF(c.x() + x * radius, c.y() - y * radius) for x, y in pts]))

        # Sombra nas bordas: dá o volume da esfera
        shade = QRadialGradient(c, radius, QPointF(c.x() - radius * 0.35, c.y() - radius * 0.40))
        shade.setColorAt(0.0, QColor(255, 255, 255, 26))
        shade.setColorAt(0.55, QColor(0, 0, 0, 0))
        shade.setColorAt(1.0, QColor(0, 0, 0, 120 if dark else 70))
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QBrush(shade))
        p.drawEllipse(c, radius, radius)

        self._paint_markers(p, c, radius, base, text, accent)

    def _paint_markers(self, p: QPainter, c: QPointF, radius: float, base: QColor, text: QColor, accent: QColor):
        def place(v: Vec) -> Optional[Tuple[float, float]]:
            x, y, z = self.camera.project(v)
            px, py = c.x() + x * radius, c.y() - y * radius
            return (px, py) if z > 0.02 and -40 < px < self.width() + 40 and -40 < py < self.height() + 40 else None

        self._markers = []
        for i, v in enumerate(self._region_vecs):
            pos = place(v)
            if pos:
                n = len(self._regions[i]["relays"])
                self._markers.append((i, pos[0], pos[1], 4.0 + 1.7 * math.sqrt(n) * min(1.5, math.sqrt(self.zoom))))
        for i, x, y, r in reversed(self._markers):       # maiores por cima
            states = {s.get("state") for s in self._regions[i]["relays"]}
            color = QColor(self.state_color(states, accent))
            color.setAlpha(215)
            p.setPen(QPen(base, 1.2))
            p.setBrush(color)
            p.drawEllipse(QPointF(x, y), r, r)

        # Nomes: escolhido, canal atual e depois as maiores regiões que couberem.
        taken: List[QRectF] = []
        fm = QFontMetricsF(p.font())

        def label(x: float, y: float, gap: float, name: str, strong: bool = False):
            w, h = fm.horizontalAdvance(name) + 8, fm.height()
            gap += 3
            area = QRectF(self.rect())
            spots = [QRectF(x + gap, y - h / 2, w, h), QRectF(x - gap - w, y - h / 2, w, h),
                     QRectF(x - w / 2, y - gap - h, w, h), QRectF(x - w / 2, y + gap, w, h)]
            free = [b for b in spots if area.contains(b) and not any(b.intersects(t) for t in taken)]
            if not free and not strong:
                return
            box = free[0] if free else spots[0]
            taken.append(box)
            bg = QColor(base)
            bg.setAlpha(235 if strong else 165)
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(bg)
            p.drawRoundedRect(box, 4, 4)
            p.setPen(text)
            p.drawText(box, Qt.AlignmentFlag.AlignCenter, name)

        for _i, x, y, r in self._markers:
            taken.append(QRectF(x - r, y - r, 2 * r, 2 * r))
        skip = None
        if self._target:
            v, name, skip = self._target
            pos = place(v)
            if pos:
                r = next((m[3] for m in self._markers if m[0] == skip), 5.0) + 4
                p.setPen(QPen(text, 2.5))
                p.setBrush(Qt.BrushStyle.NoBrush)
                p.drawEllipse(QPointF(*pos), r, r)
                label(*pos, r, name, strong=True)
        if self._home:
            pos = place(self._home[0])
            if pos:
                self._paint_star(p, *pos, base)
                label(*pos, 8, _("{channel} (current channel)").format(channel=self._home[1]))
        for i, x, y, r in self._markers:
            if i != skip:
                label(x, y, r, self._regions[i]["name"])

    @staticmethod
    def state_color(states: set, accent: QColor) -> QColor:
        if "up" in states:
            return QColor(theme.POSITIVE)
        return QColor(theme.NEUTRAL) if "wait" in states else accent

    @staticmethod
    def _paint_star(p: QPainter, x: float, y: float, outline: QColor):
        pts = []
        for k in range(10):
            r, a = (9.0 if k % 2 == 0 else 4.0), math.pi * k / 5 - math.pi / 2
            pts.append(QPointF(x + r * math.cos(a), y + r * math.sin(a)))
        p.setPen(QPen(outline, 1.2))
        p.setBrush(QColor("#fdbc4b"))
        p.drawPolygon(QPolygonF(pts))

    # ------------------------------------------------------------ interação
    def marker_at(self, pos: QPointF) -> Optional[int]:
        best = None
        for i, x, y, r in self._markers:
            d = math.hypot(pos.x() - x, pos.y() - y)
            if d <= r + 5 and (best is None or d < best[0]):
                best = (d, i)
        return best[1] if best else None

    def _geo_at(self, pos: QPointF) -> Optional[Tuple[float, float]]:
        c, r = self._center(), self._radius()
        return self.camera.unproject((pos.x() - c.x()) / r, (c.y() - pos.y()) / r)

    def mousePressEvent(self, e):
        if e.button() == Qt.MouseButton.LeftButton:
            self._anim.stop()
            self._press = self._last = e.position()
            self._dragging = False

    def mouseMoveEvent(self, e):
        pos = e.position()
        if self._press is None:
            i = self.marker_at(pos)
            self.setCursor(Qt.CursorShape.PointingHandCursor if i is not None else Qt.CursorShape.OpenHandCursor)
            return
        if not self._dragging:
            if (pos - self._press).manhattanLength() < QApplication.startDragDistance():
                return
            self._dragging = True
            self.setCursor(Qt.CursorShape.ClosedHandCursor)
        d = pos - self._last
        self._last = pos
        scale = math.degrees(1.0 / self._radius())
        # Perto dos polos a mesma distância na tela cobre mais longitude.
        self.rotate(d.y() * scale, -d.x() * scale / max(0.25, self.camera.cos_lat))

    def mouseReleaseEvent(self, e):
        if e.button() != Qt.MouseButton.LeftButton or self._press is None:
            return
        self._press = None
        self.setCursor(Qt.CursorShape.OpenHandCursor)
        if self._dragging:
            return
        i = self.marker_at(e.position())
        if i is not None:
            self.region_clicked.emit(i)
            return
        geo = self._geo_at(e.position())
        if geo:
            self.point_clicked.emit(*geo)

    def wheelEvent(self, e):
        delta = e.angleDelta().y()
        if delta:
            self.zoom_by(1.0015 ** delta)
            e.accept()

    def keyPressEvent(self, e):
        step = 12.0 / self.zoom
        moves = {Qt.Key.Key_Left: (0, -step), Qt.Key.Key_Right: (0, step),
                 Qt.Key.Key_Up: (step, 0), Qt.Key.Key_Down: (-step, 0)}
        if e.key() in moves:
            self.rotate(*moves[e.key()])
        elif e.key() in (Qt.Key.Key_Plus, Qt.Key.Key_Equal):
            self.zoom_by(1.3)
        elif e.key() == Qt.Key.Key_Minus:
            self.zoom_by(1 / 1.3)
        else:
            super().keyPressEvent(e)

    def event(self, e):
        if e.type() == QEvent.Type.ToolTip:
            i = self.marker_at(QPointF(e.pos()))
            if i is None:
                QToolTip.hideText()
            else:
                QToolTip.showText(e.globalPos(), f"{region_label(self._regions[i])}\n{summary(self._regions[i])}", self)
            return True
        return super().event(e)


# --------------------------------------------------------------------- janela
class GlobeWindow(QDialog):
    """Janela do globo. Não fala com o núcleo: quem a abre liga os sinais."""

    search_requested = pyqtSignal(str)
    point_requested = pyqtSignal(float, float)
    join_requested = pyqtSignal(str, bool)

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setWindowTitle(_("Relay Globe"))
        self.setWindowFlags(Qt.WindowType.Window)
        self.resize(1040, 680)
        self._regions: List[dict] = []
        self._home = ""
        self._hit: Optional[dict] = None
        self._select_first = False

        layout = QHBoxLayout(self)
        left = QVBoxLayout()
        self.view = GlobeView()
        self.view.region_clicked.connect(self._on_region_clicked)
        self.view.point_clicked.connect(self.point_requested)
        left.addWidget(self.view, 1)
        bar = QHBoxLayout()
        self.legend = QLabel()
        bar.addWidget(self.legend)
        bar.addStretch()
        for icon, tip, slot in (
            (("zoom-in",), _("Zoom in (+)"), lambda: self.view.zoom_by(1.4)),
            (("zoom-out",), _("Zoom out (−)"), lambda: self.view.zoom_by(1 / 1.4)),
            (("go-home",), _("Go to the current channel"), self.go_home),
        ):
            b = QToolButton()
            b.setIcon(theme.icon(*icon))
            b.setToolTip(tip)
            b.setAutoRaise(True)
            b.clicked.connect(slot)
            bar.addWidget(b)
        left.addLayout(bar)
        layout.addLayout(left, 1)

        side = QWidget()
        side.setFixedWidth(320)
        sl = QVBoxLayout(side)
        sl.setContentsMargins(0, 0, 0, 0)
        self.search = QLineEdit()
        self.search.setPlaceholderText(_("City, country, relay or #geohash…"))
        self.search.setClearButtonEnabled(True)
        self.search.addAction(theme.icon("search", "edit-find"), QLineEdit.ActionPosition.LeadingPosition)
        self.search.textChanged.connect(self._on_query)
        self.search.installEventFilter(self)
        sl.addWidget(self.search)
        self.list_title = QLabel()
        self.list_title.setEnabled(False)
        sl.addWidget(self.list_title)
        self.results = QListWidget()
        self.results.setUniformItemSizes(True)
        self.results.currentItemChanged.connect(self._on_item)
        self.results.itemClicked.connect(lambda item: self._on_item(item, None))
        self.results.itemDoubleClicked.connect(lambda _i: self._join())
        sl.addWidget(self.results, 1)

        box = QGroupBox(_("Chosen region"))
        bl = QVBoxLayout(box)
        self.sel_title = QLabel()
        f = self.sel_title.font()
        f.setBold(True)
        self.sel_title.setFont(f)
        self.sel_info = QLabel()
        self.sel_relays = QLabel()
        self.sel_relays.setEnabled(False)
        for lbl in (self.sel_title, self.sel_info, self.sel_relays):
            lbl.setWordWrap(True)
            lbl.setTextFormat(Qt.TextFormat.PlainText)
            bl.addWidget(lbl)
        form = QFormLayout()
        self.precision = QComboBox()
        for n, label in PRECISIONS:
            self.precision.addItem(label, n)
        self.precision.currentIndexChanged.connect(self._refresh_selection)
        form.addRow(_("Channel size:"), self.precision)
        bl.addLayout(form)
        self.teleport = QCheckBox(_("Teleport"))
        self.teleport.setToolTip(_("Let the channel know you are not physically there"))
        bl.addWidget(self.teleport)
        sl.addWidget(box)

        self.join_btn = QPushButton(theme.icon("go-jump", "dialog-ok"), "")
        self.join_btn.setAutoDefault(False)
        self.join_btn.clicked.connect(self._join)
        sl.addWidget(self.join_btn)
        layout.addWidget(side)
        self._refresh_legend()
        self._refresh_selection()

    # -------------------------------------------------------- dados do núcleo
    def open_with(self, ev: dict):
        """Evento completo (com o mapa): prepara a janela para ser mostrada."""
        first = not self._regions
        self.view.set_world(ev.get("world") or {})
        self.refresh(ev)
        self._hit = None
        self._refresh_selection()
        if first:
            self.go_home()
        query = ev.get("query") or ""
        self._select_first = bool(query)
        if self.search.text() != query:
            self.search.setText(query)      # dispara a busca
        else:
            self.search_requested.emit(query)
        self.search.setFocus()

    def refresh(self, ev: dict):
        self._regions = ev.get("regions") or []
        self._home = ev.get("home") or ""
        self.view.set_regions(self._regions, self._home)
        self._refresh_selection()

    def show_results(self, query: str, items: List[dict]):
        if query != self.search.text().strip():
            return      # resposta atrasada de uma busca anterior
        self.results.blockSignals(True)
        self.results.clear()
        for hit in items:
            text = hit["label"]
            if hit["kind"] == "relays":
                text += f"  ({len(self._regions[hit['nearest']]['relays'])})"
            elif hit["kind"] == "geohash":
                text = f"{hit['name']} — {hit['country']}"
            item = QListWidgetItem(theme.icon(*{
                "relays": ("network-server", "globe"), "country": ("flag", "globe"),
            }.get(hit["kind"], ("mark-location", "globe"))), text)
            item.setData(ROLE_HIT, hit)
            item.setToolTip(text)
            self.results.addItem(item)
        self.results.setCurrentRow(-1)
        self.results.blockSignals(False)
        if not query:
            self.list_title.setText(_("Regions with relays"))
        else:
            self.list_title.setText(_("Results") if items else _("Nothing found. Try another city or country."))
        if self._select_first and items:
            self.results.setCurrentRow(0)
        self._select_first = False
        self._mark_in_list()

    def show_point(self, hit: dict):
        self._choose(hit, fly=False)

    # --------------------------------------------------------------- seleção
    def channel(self) -> str:
        if not self._hit:
            return ""
        return self._hit.get("geohash") or geohash.encode(
            self._hit["lat"], self._hit["lon"], self.precision.currentData())

    def _choose(self, hit: dict, fly: bool = True):
        self._hit = hit
        self._refresh_selection()
        self._mark_in_list()
        if fly:
            self.view.fly_to(hit["lat"], hit["lon"], max(1.6, self.view.zoom))

    def _mark_in_list(self):
        """Deixa a lista de acordo com o que foi escolhido no globo."""
        key = self._key(self._hit)
        rows = [i for i in range(self.results.count())
                if key and self._key(self.results.item(i).data(ROLE_HIT)) == key]
        self.results.blockSignals(True)
        self.results.setCurrentRow(rows[0] if rows else -1)
        self.results.blockSignals(False)

    @staticmethod
    def _key(hit: Optional[dict]):
        return (hit["kind"], hit["name"], round(hit["lat"], 3), round(hit["lon"], 3)) if hit else None

    def _on_item(self, item: Optional[QListWidgetItem], _prev):
        if item is not None and self._key(item.data(ROLE_HIT)) != self._key(self._hit):
            self._choose(item.data(ROLE_HIT))

    def _on_region_clicked(self, i: int):
        r = self._regions[i]
        self._choose({"kind": "relays", "name": r["name"], "label": region_label(r), "country": r["country"],
                      "lat": r["lat"], "lon": r["lon"], "geohash": "", "nearest": i, "km": 0.0})

    def _on_query(self, text: str):
        # A escolha anterior não vale para a nova busca: Enter não pode entrar nela.
        self._hit = None
        self._refresh_selection()
        self.search_requested.emit(text.strip())

    def _refresh_selection(self):
        hit, channel = self._hit, self.channel()
        self.view.set_target(hit, channel)
        self.precision.setEnabled(bool(hit) and not hit.get("geohash"))
        self.teleport.setEnabled(bool(hit))
        self.join_btn.setEnabled(bool(hit))
        self.join_btn.setText(_("Join #{channel}").format(channel=channel) if hit else _("Join the channel"))
        if not hit:
            self.sel_title.setText(_("None"))
            self.sel_info.setText(_("Click the globe, pick from the list or search."))
            self.sel_relays.clear()
            return
        self.sel_title.setText(hit["label"] if hit["kind"] != "geohash" else hit["name"])
        region = self._regions[hit["nearest"]] if hit["nearest"] < len(self._regions) else {}
        if hit["kind"] == "relays":
            self.sel_info.setText(summary(region))
        else:
            self.sel_info.setText(_("Nearest relays: {region} ({km} km)").format(region=region_label(region), km=f"{hit['km']:.0f}"))
        relays = sorted(region.get("relays") or [], key=lambda r: ("up", "wait", "idle").index(r["state"]))
        names = [("✓ " if r["state"] == "up" else "") + r["host"] for r in relays[:4]]
        if len(relays) > 4:
            names.append(_("and {n} more").format(n=len(relays) - 4))
        self.sel_relays.setText("\n".join(names))

    def _refresh_legend(self):
        accent = self.palette().color(QPalette.ColorRole.Highlight).name()
        self.legend.setText(
            f"<span style='color:{theme.POSITIVE}'>●</span> {_('connected')} &nbsp; "
            f"<span style='color:{theme.NEUTRAL}'>●</span> {_('connecting')} &nbsp; "
            f"<span style='color:{accent}'>●</span> {_('available')} &nbsp; "
            f"<span style='color:#fdbc4b'>★</span> {_('current channel')}")

    def go_home(self):
        if self._home:
            s, n, w, e = geohash.bbox(self._home)
            self.view.fly_to((s + n) / 2, (w + e) / 2, 1.0)

    def _join(self):
        if self._hit:
            self.join_requested.emit(self.channel(), self.teleport.isChecked())
            self.accept()

    # --------------------------------------------------------------- teclado
    def eventFilter(self, obj, e):
        if obj is self.search and e.type() == QEvent.Type.KeyPress \
                and e.key() in (Qt.Key.Key_Down, Qt.Key.Key_Up) and self.results.count():
            step = 1 if e.key() == Qt.Key.Key_Down else -1
            self.results.setCurrentRow(max(0, min(self.results.count() - 1, self.results.currentRow() + step)))
            return True
        return super().eventFilter(obj, e)

    def keyPressEvent(self, e):
        if e.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter):
            focused = self.focusWidget()
            if isinstance(focused, (QPushButton, QToolButton)):
                focused.click()
            elif self._hit:
                self._join()
            elif self.search.text().strip() and self.results.count():
                self.results.setCurrentRow(0)       # 1º Enter mostra; o 2º entra
            return
        super().keyPressEvent(e)

    def changeEvent(self, e):
        if e.type() == QEvent.Type.PaletteChange and hasattr(self, "legend"):
            self._refresh_legend()
        super().changeEvent(e)
