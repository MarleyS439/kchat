"""
Modelo de mensagens por sala (lado da interface).

Guarda o histórico mesmo se o núcleo reiniciar: cada processo do núcleo é uma
"sessão" e a deduplicação usa (sessão, seq).
"""
from __future__ import annotations

import time
from dataclasses import dataclass, field
from typing import Dict, List, Optional, Set, Tuple

from PySide6.QtCore import QAbstractListModel, QDate, QLocale, QModelIndex, Qt

from kchat.i18n import _

MAX_MESSAGES_PER_ROOM = 2000

ROLE_MESSAGE = Qt.ItemDataRole.UserRole + 1


@dataclass
class Message:
    room: str
    text: str
    nick: str = ""
    sender: str = ""
    ts: int = 0
    is_self: bool = False
    kind: str = "chat"          # chat | system | error | day
    teleported: bool = False
    key: Tuple[int, int] = (0, 0)
    # Anexo (foto/áudio/arquivo): {"path", "name", "mime", "size", "transfer_id"}
    attachment: Optional[dict] = None
    # Envio: "" | waiting | sending | done | failed
    transfer_state: str = ""
    transfer_progress: float = 0.0
    transfer_detail: str = ""
    # Cache de layout preenchido pelo delegate (largura -> altura)
    layout_cache: Dict[int, int] = field(default_factory=dict, repr=False, compare=False)


class RoomModel(QAbstractListModel):
    """Lista de mensagens de UMA sala (a que está visível)."""

    def __init__(self, parent=None):
        super().__init__(parent)
        self._items: List[Message] = []

    def rowCount(self, parent=QModelIndex()):
        return 0 if parent.isValid() else len(self._items)

    def data(self, index: QModelIndex, role=Qt.ItemDataRole.DisplayRole):
        if not index.isValid() or not (0 <= index.row() < len(self._items)):
            return None
        m = self._items[index.row()]
        if role == ROLE_MESSAGE:
            return m
        if role == Qt.ItemDataRole.DisplayRole:
            return m.text
        return None

    def reset_to(self, items: List[Message]):
        self.beginResetModel()
        self._items = list(items)
        self.endResetModel()

    def append(self, items: List[Message]):
        if not items:
            return
        start = len(self._items)
        self.beginInsertRows(QModelIndex(), start, start + len(items) - 1)
        self._items.extend(items)
        self.endInsertRows()

    def drop_front(self, n: int):
        n = min(n, len(self._items))
        if n <= 0:
            return
        self.beginRemoveRows(QModelIndex(), 0, n - 1)
        del self._items[:n]
        self.endRemoveRows()

    def refresh(self, msg: Message):
        """Redesenha uma mensagem (ex.: progresso de envio)."""
        for row in range(len(self._items) - 1, -1, -1):
            if self._items[row] is msg:
                msg.layout_cache.clear()
                idx = self.index(row)
                self.dataChanged.emit(idx, idx)
                return

    def message_at(self, row: int) -> Optional[Message]:
        return self._items[row] if 0 <= row < len(self._items) else None


def _day_of(ts: int) -> str:
    return time.strftime("%Y-%m-%d", time.localtime(ts))


def day_label(ts: int) -> str:
    today = time.strftime("%Y-%m-%d")
    yesterday = time.strftime("%Y-%m-%d", time.localtime(time.time() - 86400))
    d = _day_of(ts)
    if d == today:
        return _("Today")
    if d == yesterday:
        return _("Yesterday")
    t = time.localtime(ts)
    return QLocale().toString(QDate(t.tm_year, t.tm_mon, t.tm_mday), QLocale.FormatType.ShortFormat)


class MessageStore:
    """Histórico de todas as salas; alimenta o RoomModel da sala visível."""

    def __init__(self, model: RoomModel):
        self.model = model
        self.rooms: Dict[str, List[Message]] = {}
        self._seen: Set[Tuple[int, int]] = set()
        self.session = 0
        self.visible_room: Optional[str] = None
        self._by_transfer: Dict[str, Message] = {}
        self._early_transfers: Dict[str, dict] = {}   # progresso que chegou antes da mensagem

    def new_session(self):
        self.session += 1

    def _room(self, key: str) -> List[Message]:
        return self.rooms.setdefault(key, [])

    def _with_day_separator(self, room: List[Message], msg: Message) -> List[Message]:
        last = next((m for m in reversed(room) if m.kind != "day"), None)
        if msg.ts and (last is None or not last.ts or _day_of(last.ts) != _day_of(msg.ts)):
            return [Message(room=msg.room, text=day_label(msg.ts), kind="day", ts=msg.ts), msg]
        return [msg]

    def add(self, msg: Message):
        room = self._room(msg.room)
        new = self._with_day_separator(room, msg)
        room.extend(new)
        overflow = len(room) - MAX_MESSAGES_PER_ROOM
        if overflow > 0:
            del room[:overflow]
        if msg.room == self.visible_room:
            if overflow > 0:
                self.model.drop_front(overflow)
            self.model.append(new)

    def add_core_messages(self, items: list) -> List[Message]:
        """Adiciona mensagens vindas do núcleo; retorna só as realmente novas."""
        added: List[Message] = []
        for it in items:
            if not isinstance(it, dict):
                continue
            key = (self.session, int(it.get("seq") or 0))
            if key in self._seen:
                continue
            self._seen.add(key)
            msg = Message(
                room=str(it.get("room") or "mesh"),
                text=str(it.get("text") or ""),
                nick=str(it.get("nick") or ""),
                sender=str(it.get("from") or ""),
                ts=int(it.get("ts") or time.time()),
                is_self=bool(it.get("self")),
                teleported=bool(it.get("teleported")),
                key=key,
            )
            att = it.get("attachment")
            if isinstance(att, dict) and att.get("path"):
                msg.attachment = att
                tid = att.get("transfer_id") or ""
                if tid:
                    msg.transfer_state = "sending"
                    self._by_transfer[tid] = msg
                    early = self._early_transfers.pop(tid, None)
                    if early:
                        self._apply_transfer(msg, early)
            self.add(msg)
            added.append(msg)
        if len(self._seen) > 50000:  # limite de memória do conjunto de vistos
            self._seen = {k for k in self._seen if k[0] == self.session}
        return added

    @staticmethod
    def _apply_transfer(msg: Message, ev: dict):
        state = str(ev.get("state") or "")
        total = int(ev.get("total") or 0)
        sent = int(ev.get("sent") or 0)
        msg.transfer_state = state
        if state == "done":
            msg.transfer_progress = 1.0
        elif total:
            msg.transfer_progress = min(1.0, sent / total)
        msg.transfer_detail = str(ev.get("detail") or "")

    def update_transfer(self, ev: dict) -> Optional[Message]:
        """Aplica um evento de progresso de envio; retorna a mensagem afetada."""
        tid = str(ev.get("id") or "")
        msg = self._by_transfer.get(tid)
        if msg is None:
            if tid.startswith("tx-"):
                self._early_transfers[tid] = ev
                if len(self._early_transfers) > 100:
                    self._early_transfers.pop(next(iter(self._early_transfers)))
            return None
        self._apply_transfer(msg, ev)
        if msg.transfer_state in ("done", "failed"):
            self._by_transfer.pop(tid, None)
        if msg.room == self.visible_room:
            self.model.refresh(msg)
        return msg

    def add_system(self, room: str, text: str, error: bool = False):
        self.add(Message(room=room, text=text, kind="error" if error else "system", ts=int(time.time())))

    def clear(self, room: str):
        self.rooms[room] = []
        if room == self.visible_room:
            self.model.reset_to([])

    def show(self, room: str):
        self.visible_room = room
        self.model.reset_to(self._room(room))
