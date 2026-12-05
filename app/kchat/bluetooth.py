"""
Estado do adaptador Bluetooth via BlueZ (D-Bus do sistema).

Mostra se o Bluetooth está ligado/bloqueado e permite ligar com um clique,
sem depender de ferramentas de terminal.
"""
from __future__ import annotations

from typing import Optional

import xml.etree.ElementTree as ET

from PySide6.QtCore import SLOT, QObject, QTimer, Signal, Slot
from PySide6.QtDBus import QDBusConnection, QDBusInterface, QDBusMessage, QDBusVariant

from kchat.i18n import _

BLUEZ = "org.bluez"
ADAPTER_IFACE = "org.bluez.Adapter1"
PROPS_IFACE = "org.freedesktop.DBus.Properties"
INTROSPECT_IFACE = "org.freedesktop.DBus.Introspectable"

# Estados expostos para a interface
STATE_UNKNOWN = "unknown"
STATE_NO_SERVICE = "no_service"     # bluetoothd não está rodando
STATE_NO_ADAPTER = "no_adapter"
STATE_OFF = "off"
STATE_BLOCKED = "blocked"           # rfkill (modo avião / chave física)
STATE_ON = "on"


class BluetoothMonitor(QObject):
    state_changed = Signal(str, str)   # estado, nome do adaptador

    def __init__(self, parent=None):
        super().__init__(parent)
        self._bus = QDBusConnection.systemBus()
        self._adapter_path: Optional[str] = None
        self._state = STATE_UNKNOWN
        self._name = ""
        self._timer = QTimer(self)
        self._timer.setInterval(4000)
        self._timer.timeout.connect(self.refresh)
        if self._bus.isConnected():
            # Reage na hora a mudanças de propriedade (ligar/desligar).
            try:
                self._bus.connect(BLUEZ, "/org/bluez/hci0", PROPS_IFACE, "PropertiesChanged",
                                  self, SLOT("_on_props_changed(QDBusMessage)"))
            except Exception:
                pass  # o polling cobre

    @property
    def state(self) -> str:
        return self._state

    def start(self):
        self.refresh()
        self._timer.start()

    def _set(self, state: str, name: str = ""):
        if state != self._state or name != self._name:
            self._state, self._name = state, name
            self.state_changed.emit(state, name)

    def _find_adapter(self) -> Optional[str]:
        """Lista /org/bluez/hciN por introspecção (evita desserializar ObjectManager)."""
        iface = QDBusInterface(BLUEZ, "/org/bluez", INTROSPECT_IFACE, self._bus)
        if not iface.isValid():
            return None
        reply = iface.call("Introspect")
        if reply.type() != QDBusMessage.MessageType.ReplyMessage or not reply.arguments():
            return None
        try:
            root = ET.fromstring(str(reply.arguments()[0]))
        except ET.ParseError:
            return None
        names = sorted(n.get("name", "") for n in root.findall("node") if n.get("name", "").startswith("hci"))
        return f"/org/bluez/{names[0]}" if names else None

    def _get_prop(self, name: str):
        iface = QDBusInterface(BLUEZ, self._adapter_path, PROPS_IFACE, self._bus)
        reply = iface.call("Get", ADAPTER_IFACE, name)
        if reply.type() != QDBusMessage.MessageType.ReplyMessage or not reply.arguments():
            return None
        value = reply.arguments()[0]
        return value.variant() if isinstance(value, QDBusVariant) else value

    def refresh(self):
        if not self._bus.isConnected():
            self._set(STATE_UNKNOWN)
            return
        try:
            self._adapter_path = self._find_adapter()
            if self._adapter_path is None:
                iface = QDBusInterface(BLUEZ, "/org/bluez", INTROSPECT_IFACE, self._bus)
                self._set(STATE_NO_ADAPTER if iface.isValid() else STATE_NO_SERVICE)
                return
            name = str(self._get_prop("Alias") or self._get_prop("Name") or "")
            powered = bool(self._get_prop("Powered"))
            power_state = str(self._get_prop("PowerState") or "")
            if powered:
                self._set(STATE_ON, name)
            elif power_state == "off-blocked":
                self._set(STATE_BLOCKED, name)
            else:
                self._set(STATE_OFF, name)
        except Exception:
            self._set(STATE_UNKNOWN)

    def power_on(self) -> str:
        """Liga o adaptador. Retorna mensagem de erro, ou '' se deu certo."""
        if not self._adapter_path:
            self.refresh()
        if not self._adapter_path:
            return _("No Bluetooth adapter found.")
        iface = QDBusInterface(BLUEZ, self._adapter_path, PROPS_IFACE, self._bus)
        reply = iface.call("Set", ADAPTER_IFACE, "Powered", QDBusVariant(True))
        if reply.type() == QDBusMessage.MessageType.ErrorMessage:
            msg = reply.errorMessage() or reply.errorName()
            if "Blocked" in (reply.errorName() + msg) or "rfkill" in msg.lower():
                return _("Bluetooth is blocked (airplane mode or the laptop's wireless switch).")
            return _("Could not turn Bluetooth on: {error}").format(error=msg)
        QTimer.singleShot(500, self.refresh)
        return ""

    @Slot(QDBusMessage)
    def _on_props_changed(self, _msg):
        QTimer.singleShot(100, self.refresh)
