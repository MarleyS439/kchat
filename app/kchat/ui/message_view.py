"""
Lista de mensagens em balões (QListView + delegate): rápida mesmo com
milhares de mensagens, pois só desenha o que está visível.
"""
from __future__ import annotations

import re
import time

import os
import shutil
from collections import OrderedDict

from PyQt6.QtCore import QModelIndex, QPoint, QRect, QSize, Qt, QUrl, pyqtSignal
from PyQt6.QtGui import (
    QAction, QColor, QDesktopServices, QFont, QFontMetrics, QImageReader, QKeySequence, QPainter, QPalette, QPixmap,
)
from PyQt6.QtWidgets import (
    QAbstractItemView, QApplication, QFileDialog, QListView, QMenu, QStyle, QStyledItemDelegate,
    QStyleOptionViewItem,
)

from kchat import media
from kchat.i18n import _
from kchat.messages import ROLE_MESSAGE, Message, RoomModel
from kchat.ui import theme

URL_RE = re.compile(r"https?://[^\s<>\"']+")
GROUP_WINDOW_SECS = 180
AVATAR = 30
PAD_X = 12
PAD_Y = 3
BUBBLE_PAD_H = 10
BUBBLE_PAD_V = 6
RADIUS = 12
TEXT_FLAGS = int(Qt.TextFlag.TextWordWrap)
THUMB_MAX = 260
FILE_ROW_W = 260
FILE_ROW_H = 44
PROGRESS_H = 20


class ThumbCache:
    """Miniaturas das fotos (carregadas já reduzidas, com limite de memória)."""

    def __init__(self, limit: int = 80):
        self._items: "OrderedDict[str, QPixmap]" = OrderedDict()
        self._limit = limit

    def get(self, path: str) -> QPixmap:
        pm = self._items.get(path)
        if pm is not None:
            self._items.move_to_end(path)
            return pm
        pm = QPixmap()
        if os.path.isfile(path):
            reader = QImageReader(path)
            reader.setAutoTransform(True)
            size = reader.size()
            if size.isValid() and (size.width() > THUMB_MAX or size.height() > THUMB_MAX):
                reader.setScaledSize(size.scaled(THUMB_MAX, THUMB_MAX, Qt.AspectRatioMode.KeepAspectRatio))
            img = reader.read()
            if not img.isNull():
                pm = QPixmap.fromImage(img)
        self._items[path] = pm
        if len(self._items) > self._limit:
            self._items.popitem(last=False)
        return pm


THUMBS = ThumbCache()


def attachment_kind(m: Message) -> str:
    """image | audio | file | "" (sem anexo). Foto ilegível vira arquivo."""
    att = m.attachment
    if not att:
        return ""
    kind = media.kind_of(att.get("mime", ""))
    if kind == "image" and THUMBS.get(att.get("path", "")).isNull():
        return "file"
    return kind


def _fmt_secs(s: int) -> str:
    return f"{s // 60}:{s % 60:02d}"
LONG_TOKEN_RE = re.compile(r"\S{28,}")
ZWSP = "\u200b"


def display_text(text: str) -> str:
    """Quebra só entre palavras; tokens enormes (links, hashes) ganham pontos de quebra invisíveis."""
    if not text:
        return " "
    return LONG_TOKEN_RE.sub(lambda m: ZWSP.join(m.group(0)[i:i + 20] for i in range(0, len(m.group(0)), 20)), text)


class MessageDelegate(QStyledItemDelegate):
    def __init__(self, view: "MessageView"):
        super().__init__(view)
        self.view = view
        self._small = QFont(view.font())
        self._small.setPointSizeF(max(7.0, view.font().pointSizeF() * 0.82))
        self._bold = QFont(view.font())
        self._bold.setBold(True)

    # -- helpers ---------------------------------------------------------
    def _prev(self, index: QModelIndex) -> Message | None:
        if index.row() == 0:
            return None
        return index.model().data(index.siblingAtRow(index.row() - 1), ROLE_MESSAGE)

    def _grouped(self, index: QModelIndex, m: Message) -> bool:
        """Mesma pessoa, em sequência, em poucos minutos: oculta nome e avatar."""
        p = self._prev(index)
        return (
            p is not None and p.kind == "chat" and m.kind == "chat"
            and p.sender == m.sender and p.is_self == m.is_self
            and abs(m.ts - p.ts) <= GROUP_WINDOW_SECS
        )

    def _max_text_width(self, width: int) -> int:
        return max(120, int((width - AVATAR - 3 * PAD_X) * 0.78) - 2 * BUBBLE_PAD_H)

    def _text_rect(self, text: str, max_w: int, font: QFont) -> QRect:
        fm = QFontMetrics(font)
        return fm.boundingRect(QRect(0, 0, max_w, 100000), TEXT_FLAGS, display_text(text))

    def _content_size(self, m: Message, max_w: int, font: QFont) -> tuple:
        """(largura, altura) do conteúdo do balão: texto ou anexo (+ barra de progresso)."""
        kind = attachment_kind(m)
        if not kind:
            r = self._text_rect(m.text, max_w, font)
            return r.width(), r.height()
        if kind == "image":
            pm = THUMBS.get(m.attachment.get("path", ""))
            w, h = pm.width(), pm.height()
        else:
            w, h = min(FILE_ROW_W, max_w), FILE_ROW_H
        if m.transfer_state in ("waiting", "sending", "failed"):
            h += PROGRESS_H
        return w, h

    # -- size ------------------------------------------------------------
    def sizeHint(self, option: QStyleOptionViewItem, index: QModelIndex) -> QSize:
        m: Message = index.data(ROLE_MESSAGE)
        width = self.view.viewport().width()
        if m is None:
            return QSize(width, 20)
        grouped = self._grouped(index, m)
        cache_key = width * 2 + int(grouped)
        if cache_key in m.layout_cache:
            return QSize(width, m.layout_cache[cache_key])

        fm = QFontMetrics(self.view.font())
        if m.kind == "day":
            h = fm.height() + 18
        elif m.kind in ("system", "error"):
            r = self._text_rect(m.text, width - 6 * PAD_X, self._small)
            h = r.height() + 10
        else:
            cw, ch = self._content_size(m, self._max_text_width(width), self.view.font())
            header = 0 if (grouped or m.is_self) else QFontMetrics(self._bold).height() + 2
            h = header + ch + QFontMetrics(self._small).height() + 2 * BUBBLE_PAD_V + 2 * PAD_Y
            if not grouped:
                h += 4
        m.layout_cache[cache_key] = h
        return QSize(width, h)

    # -- paint -----------------------------------------------------------
    def paint(self, painter: QPainter, option: QStyleOptionViewItem, index: QModelIndex):
        m: Message = index.data(ROLE_MESSAGE)
        if m is None:
            return
        painter.save()
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        pal = option.palette
        rect = option.rect
        selected = bool(option.state & QStyle.StateFlag.State_Selected)

        if m.kind == "day":
            fm = QFontMetrics(self._small)
            w = fm.horizontalAdvance(m.text) + 24
            pill = QRect(rect.center().x() - w // 2, rect.top() + 6, w, fm.height() + 6)
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(theme.mix(pal.color(QPalette.ColorRole.Base), pal.color(QPalette.ColorRole.Text), 0.08))
            painter.drawRoundedRect(pill, pill.height() / 2, pill.height() / 2)
            painter.setFont(self._small)
            painter.setPen(theme.mix(pal.color(QPalette.ColorRole.Text), pal.color(QPalette.ColorRole.Base), 0.35))
            painter.drawText(pill, Qt.AlignmentFlag.AlignCenter, m.text)
            painter.restore()
            return

        if m.kind in ("system", "error"):
            painter.setFont(self._small)
            color = QColor(theme.NEGATIVE) if m.kind == "error" else theme.mix(
                pal.color(QPalette.ColorRole.Text), pal.color(QPalette.ColorRole.Base), 0.45)
            if selected:
                painter.fillRect(rect, theme.mix(pal.color(QPalette.ColorRole.Base), pal.color(QPalette.ColorRole.Highlight), 0.25))
            painter.setPen(color)
            painter.drawText(rect.adjusted(3 * PAD_X, 5, -3 * PAD_X, -5),
                             TEXT_FLAGS | int(Qt.AlignmentFlag.AlignHCenter), display_text(m.text))
            painter.restore()
            return

        grouped = self._grouped(index, m)
        width = rect.width()
        max_w = self._max_text_width(width)
        kind = attachment_kind(m)
        cw, chh = self._content_size(m, max_w, option.font)
        text_r = QRect(0, 0, cw, chh)
        fm_small = QFontMetrics(self._small)
        time_str = time.strftime("%H:%M", time.localtime(m.ts)) if m.ts else ""
        time_w = fm_small.horizontalAdvance(time_str)
        bold_h = QFontMetrics(self._bold).height()
        show_header = not grouped and not m.is_self
        header_h = bold_h + 2 if show_header else 0
        nick_w = QFontMetrics(self._bold).horizontalAdvance(m.nick or "?") if show_header else 0

        inner_w = max(text_r.width(), time_w + 8, nick_w)
        bubble_w = inner_w + 2 * BUBBLE_PAD_H
        bubble_h = header_h + text_r.height() + fm_small.height() + 2 * BUBBLE_PAD_V
        top = rect.top() + PAD_Y + (0 if grouped else 4)

        if m.is_self:
            x = rect.right() - PAD_X - bubble_w
            bg = pal.color(QPalette.ColorRole.Highlight)
            fg = pal.color(QPalette.ColorRole.HighlightedText)
            meta = theme.mix(fg, bg, 0.3)
        else:
            x = rect.left() + PAD_X + AVATAR + 8
            base = pal.color(QPalette.ColorRole.Base)
            bg = theme.mix(base, pal.color(QPalette.ColorRole.Text), 0.09 if theme.is_dark() else 0.06)
            fg = pal.color(QPalette.ColorRole.Text)
            meta = theme.mix(fg, bg, 0.45)
            if not grouped:
                # Avatar com a inicial, na cor da pessoa
                av = QRect(rect.left() + PAD_X, top, AVATAR, AVATAR)
                painter.setPen(Qt.PenStyle.NoPen)
                painter.setBrush(theme.color_for(m.sender or m.nick))
                painter.drawEllipse(av)
                painter.setPen(QColor("#ffffff"))
                painter.setFont(self._bold)
                initial = (m.nick.strip()[:1] or "?").upper()
                painter.drawText(av, Qt.AlignmentFlag.AlignCenter, initial)

        bubble = QRect(x, top, bubble_w, bubble_h)
        if selected:
            painter.setPen(pal.color(QPalette.ColorRole.Highlight))
        else:
            painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(bg)
        painter.drawRoundedRect(bubble, RADIUS, RADIUS)

        y = top + BUBBLE_PAD_V
        if show_header:
            painter.setFont(self._bold)
            painter.setPen(theme.color_for(m.sender or m.nick))
            nick = m.nick or "?"
            if m.teleported:
                nick += " ✈"
            painter.drawText(QRect(x + BUBBLE_PAD_H, y, inner_w, bold_h), int(Qt.AlignmentFlag.AlignLeft), nick)
            y += header_h

        if kind:
            self._paint_attachment(painter, m, kind, QRect(x + BUBBLE_PAD_H, y, cw, chh), fg, bg)
        else:
            painter.setFont(option.font)
            painter.setPen(fg)
            painter.drawText(QRect(x + BUBBLE_PAD_H, y, max_w, text_r.height()), TEXT_FLAGS, display_text(m.text))
        y += text_r.height()

        painter.setFont(self._small)
        painter.setPen(meta)
        painter.drawText(QRect(x + BUBBLE_PAD_H, y, inner_w, fm_small.height()),
                         int(Qt.AlignmentFlag.AlignRight), time_str)
        painter.restore()


def _paint_attachment_impl(self, painter: QPainter, m: Message, kind: str, area: QRect, fg: QColor, bg: QColor):
    att = m.attachment or {}
    path = att.get("path", "")
    progress_band = m.transfer_state in ("waiting", "sending", "failed")
    body = QRect(area.x(), area.y(), area.width(), area.height() - (PROGRESS_H if progress_band else 0))
    meta = theme.mix(fg, bg, 0.4)

    if kind == "image":
        pm = THUMBS.get(path)
        painter.save()
        from PyQt6.QtCore import QRectF
        from PyQt6.QtGui import QPainterPath
        clip = QPainterPath()
        clip.addRoundedRect(QRectF(body), 8, 8)
        painter.setClipPath(clip)
        painter.drawPixmap(body.topLeft(), pm)
        painter.restore()
    else:
        icon_rect = QRect(body.x(), body.y() + (body.height() - 32) // 2, 32, 32)
        if kind == "audio":
            player = getattr(self.view, "audio_player", None)
            playing = bool(player and player.is_playing(path))
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(theme.mix(bg, fg, 0.18))
            painter.drawEllipse(icon_rect)
            painter.setPen(fg)
            painter.setFont(self._bold)
            painter.drawText(icon_rect, Qt.AlignmentFlag.AlignCenter, "❚❚" if playing else "▶")
            pos, dur = player.progress(path) if player else (0, 0)
            title = _("Voice message") if att.get("name", "").startswith(("voice", "voz")) \
                or att.get("mime") == "audio/mp4" else att.get("name", _("Audio"))
            sub = (f"{_fmt_secs(pos)} / {_fmt_secs(dur)}" if dur else media.human_size(int(att.get("size") or 0)))
            if not os.path.isfile(path):
                sub = _("file not found")
        else:
            ic = theme.icon(media.icon_name_for(att.get("mime", "")), "application-octet-stream")
            if not ic.isNull():
                ic.paint(painter, icon_rect)
            else:  # tema sem ícone: folha com a extensão
                doc = icon_rect.adjusted(4, 0, -4, 0)
                painter.setPen(Qt.PenStyle.NoPen)
                painter.setBrush(theme.mix(bg, fg, 0.18))
                painter.drawRoundedRect(doc, 3, 3)
                painter.setPen(fg)
                painter.setFont(self._small)
                ext = os.path.splitext(att.get("name", ""))[1][1:5].upper() or "?"
                painter.drawText(doc, Qt.AlignmentFlag.AlignCenter, ext)
            title = att.get("name", _("file"))
            sub = media.human_size(int(att.get("size") or 0))
            if not os.path.isfile(path):
                sub += " · " + _("file not found")
        tx = icon_rect.right() + 8
        tw = body.right() - tx
        fm = QFontMetrics(self._bold)
        painter.setFont(self._bold)
        painter.setPen(fg)
        painter.drawText(QRect(tx, body.y() + 4, tw, fm.height()), int(Qt.AlignmentFlag.AlignLeft),
                         fm.elidedText(title, Qt.TextElideMode.ElideMiddle, tw))
        painter.setFont(self._small)
        painter.setPen(meta)
        painter.drawText(QRect(tx, body.y() + 4 + fm.height(), tw, QFontMetrics(self._small).height()),
                         int(Qt.AlignmentFlag.AlignLeft), sub)

    if progress_band:
        band = QRect(area.x(), body.bottom() + 4, area.width(), PROGRESS_H - 4)
        painter.setFont(self._small)
        if m.transfer_state == "failed":
            # Legível tanto no balão próprio (cor de destaque) quanto no neutro.
            painter.setPen(fg if m.is_self else QColor(theme.NEGATIVE))
            txt = "✗ " + _("Failed: {reason}").format(reason=m.transfer_detail or _("sending error"))
            painter.drawText(band, int(Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter),
                             QFontMetrics(self._small).elidedText(txt, Qt.TextElideMode.ElideRight, band.width()))
        else:
            bar = QRect(band.x(), band.y() + band.height() - 4, band.width(), 4)
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(theme.mix(bg, fg, 0.2))
            painter.drawRoundedRect(bar, 2, 2)
            done = QRect(bar.x(), bar.y(), int(bar.width() * m.transfer_progress), bar.height())
            painter.setBrush(fg)
            painter.drawRoundedRect(done, 2, 2)
            painter.setPen(meta)
            txt = (m.transfer_detail or _("Waiting…")) if m.transfer_state == "waiting" \
                else _("Sending… {percent}%").format(percent=int(m.transfer_progress * 100))
            painter.drawText(QRect(band.x(), band.y() - 2, band.width(), band.height() - 4),
                             int(Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter),
                             QFontMetrics(self._small).elidedText(txt, Qt.TextElideMode.ElideRight, band.width()))


MessageDelegate._paint_attachment = _paint_attachment_impl


class MessageView(QListView):
    reply_requested = pyqtSignal(str)       # apelido para responder
    dm_requested = pyqtSignal(object)       # Message (abrir conversa privada)
    play_requested = pyqtSignal(str)        # caminho do áudio

    def __init__(self, model: RoomModel, parent=None):
        super().__init__(parent)
        self.setModel(model)
        self.setItemDelegate(MessageDelegate(self))
        self.setVerticalScrollMode(QAbstractItemView.ScrollMode.ScrollPerPixel)
        self.verticalScrollBar().setSingleStep(24)
        self.setSelectionMode(QAbstractItemView.SelectionMode.ExtendedSelection)
        self.setResizeMode(QListView.ResizeMode.Adjust)
        self.setUniformItemSizes(False)
        self.setWordWrap(True)
        self.setFrameShape(QListView.Shape.NoFrame)
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.setContextMenuPolicy(Qt.ContextMenuPolicy.CustomContextMenu)
        self.customContextMenuRequested.connect(self._menu)
        self.setMouseTracking(False)
        self._stick_to_bottom = True
        self.audio_player = None  # definido pela janela principal (AudioPlayer)
        self.clicked.connect(self._on_clicked)
        self.verticalScrollBar().valueChanged.connect(self._on_scroll)
        model.rowsInserted.connect(self._on_rows_inserted)
        model.modelReset.connect(lambda: self.scrollToBottom())

        copy = QAction(self)
        copy.setShortcut(QKeySequence.StandardKey.Copy)
        copy.triggered.connect(self.copy_selection)
        self.addAction(copy)

    def _on_clicked(self, index: QModelIndex):
        m: Message = index.data(ROLE_MESSAGE)
        if m is None or not m.attachment:
            return
        path = m.attachment.get("path", "")
        if not os.path.isfile(path):
            return
        if attachment_kind(m) == "audio" and self.audio_player is not None:
            self.play_requested.emit(path)
        else:
            QDesktopServices.openUrl(QUrl.fromLocalFile(path))

    def _save_as(self, m: Message):
        att = m.attachment or {}
        src = att.get("path", "")
        dest, _filter = QFileDialog.getSaveFileName(self, _("Save As"),
                                                    os.path.join(os.path.expanduser("~"), att.get("name", _("file"))))
        if dest:
            try:
                shutil.copyfile(src, dest)
            except OSError as e:
                from PyQt6.QtWidgets import QMessageBox
                QMessageBox.warning(self, _("Save"), _("Could not save: {error}").format(error=e))

    def _on_scroll(self, value: int):
        sb = self.verticalScrollBar()
        self._stick_to_bottom = value >= sb.maximum() - 40

    def _on_rows_inserted(self, *_args):
        # Só rola sozinho se a pessoa já estava no fim (não atrapalha a leitura).
        if self._stick_to_bottom:
            self.scrollToBottom()

    def resizeEvent(self, e):
        stick = self._stick_to_bottom
        super().resizeEvent(e)
        if stick:
            self.scrollToBottom()

    def _selected_messages(self):
        rows = sorted(i.row() for i in self.selectionModel().selectedIndexes())
        model: RoomModel = self.model()
        return [m for m in (model.message_at(r) for r in rows) if m and m.kind != "day"]

    def copy_selection(self):
        msgs = self._selected_messages()
        if not msgs:
            return
        if len(msgs) == 1:
            text = msgs[0].text
        else:
            lines = []
            for m in msgs:
                hhmm = time.strftime("%H:%M", time.localtime(m.ts)) if m.ts else ""
                who = m.nick if m.kind == "chat" else "•"
                lines.append(f"[{hhmm}] {who}: {m.text}")
            text = "\n".join(lines)
        QApplication.clipboard().setText(text)

    def _menu(self, pos: QPoint):
        index = self.indexAt(pos)
        if not index.isValid():
            return
        if not self.selectionModel().isSelected(index):
            self.setCurrentIndex(index)
        m: Message = index.data(ROLE_MESSAGE)
        if m is None or m.kind == "day":
            return
        menu = QMenu(self)
        if m.attachment and os.path.isfile(m.attachment.get("path", "")):
            path = m.attachment["path"]
            menu.addAction(theme.icon("document-open"), _("Open"), lambda: QDesktopServices.openUrl(QUrl.fromLocalFile(path)))
            menu.addAction(theme.icon("folder-open"), _("Open Folder"),
                           lambda: QDesktopServices.openUrl(QUrl.fromLocalFile(os.path.dirname(path))))
            menu.addAction(theme.icon("document-save-as"), _("Save As…"), lambda: self._save_as(m))
            menu.addSeparator()
        menu.addAction(theme.icon("edit-copy"), _("Copy"), self.copy_selection)
        for url in URL_RE.findall(m.text)[:3]:
            short = url if len(url) <= 48 else url[:45] + "…"
            menu.addAction(theme.icon("internet-services", "applications-internet"), _("Open {url}").format(url=short),
                           lambda u=url: QDesktopServices.openUrl(QUrl(u)))
        if m.kind == "chat" and not m.is_self and m.nick:
            menu.addSeparator()
            menu.addAction(theme.icon("mail-reply-sender"), _("Reply to {nick}").format(nick=m.nick),
                           lambda: self.reply_requested.emit(m.nick))
            menu.addAction(theme.icon("im-user", "user-identity"), _("Private chat with {nick}").format(nick=m.nick),
                           lambda: self.dm_requested.emit(m))
        menu.exec(self.viewport().mapToGlobal(pos))
