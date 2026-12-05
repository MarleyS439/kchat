#!/usr/bin/env python3
"""Opens the real KChat windows offscreen with sample data and saves the website screenshots.

Called by tools/screenshots.sh, inside a throwaway home folder. Nothing talks to Bluetooth or the
internet: the core is replaced by a stand-in that sends sample events, and the globe map comes
from `kchat-core --globe-json`, which only prints the built-in map and relay list.

Usage: screenshot_capture.py REPO OUT_DIR SUFFIX CORE_BINARY
"""
import json
import os
import random
import subprocess
import sys
import time

REPO, OUT, SUFFIX, CORE = sys.argv[1:5]
sys.path.insert(0, os.path.join(REPO, "app"))

from PySide6.QtCore import QPoint, QRectF, Qt, QTimer  # noqa: E402
from PySide6.QtGui import QColor, QCursor, QImage, QLinearGradient, QPainter, QPainterPath  # noqa: E402
from PySide6.QtWidgets import QApplication  # noqa: E402

from kchat import APP_ID, APP_NAME, ICON_PATH, i18n  # noqa: E402

W, H = 1152, 720
NOW = int(time.time())
HOME = os.path.expanduser("~")
rng = random.Random(439)


def hexid(n=16):
    return "".join(rng.choice("0123456789abcdef") for _ in range(n))


def npub():
    return "npub1" + "".join(rng.choice("qpzry9x8gf2tvdw0s3jn54khce6mua7l") for _ in range(58))


ME = {"nick": "sam", "peer_id": hexid(), "npub": npub()}
PEERS = [{"id": hexid(), "nick": n} for n in ("alice", "bob", "carol", "dave")]
GEO = "dr5rs"           # a public city channel used only as an example
NOSTR_PEER = {"id": hexid(64), "nick": "erin"}
CHANNEL_PEOPLE = [{"id": hexid(64), "nick": n, "teleported": n == "frank"}
                  for n in ("erin", "frank", "grace", "heidi", "ivan", "judy")]


def sample_files():
    """A photo and a voice message inside the throwaway home, so the bubbles look real."""
    folder = os.path.join(HOME, "Downloads", "KChat")
    os.makedirs(folder, exist_ok=True)
    photo = os.path.join(folder, "sunset.jpg")
    img = QImage(512, 340, QImage.Format.Format_RGB32)
    p = QPainter(img)
    sky = QLinearGradient(0, 0, 0, 340)
    sky.setColorAt(0, QColor("#2b5f9e"))
    sky.setColorAt(0.55, QColor("#f39c5a"))
    sky.setColorAt(1, QColor("#f7d37a"))
    p.fillRect(0, 0, 512, 340, sky)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QColor("#fff2c4"))
    p.drawEllipse(QRectF(300, 150, 70, 70))
    hills = QPainterPath()
    hills.moveTo(0, 340)
    hills.cubicTo(120, 200, 220, 300, 330, 240)
    hills.cubicTo(420, 190, 470, 250, 512, 230)
    hills.lineTo(512, 340)
    p.setBrush(QColor("#2f4a3a"))
    p.drawPath(hills)
    p.end()
    img.save(photo, "JPEG", 85)
    voice = os.path.join(folder, "voice_20260101_101500.m4a")
    with open(voice, "wb") as f:
        f.write(b"\0" * 24_600)
    return photo, voice


def messages(photo, voice):
    t = NOW - 40 * 60
    items = []

    def add(room, nick, sender, text="", minutes=1, me=False, attachment=None, teleported=False):
        nonlocal t
        t += minutes * 60
        items.append({"seq": len(items) + 1, "room": room, "id": hexid(), "from": sender, "nick": nick,
                      "text": text, "ts": t, "self": me, "teleported": teleported, "attachment": attachment})

    a, b, c, d = PEERS
    add("mesh", b["nick"], b["id"], "Morning! At the farmers market, next to the fountain. No mobile signal here.")
    add("mesh", ME["nick"], ME["peer_id"], "On my way. @bob save me a coffee ☕", 1, me=True)
    add("mesh", c["nick"], c["id"], "", 3, attachment={"path": photo, "name": "sunset.jpg", "mime": "image/jpeg",
                                                     "size": os.path.getsize(photo), "transfer_id": ""})
    add("mesh", c["nick"], c["id"], "Last night from the hill, sent over Bluetooth 🌅", 0)
    add("mesh", d["nick"], d["id"], "", 2, attachment={"path": voice, "name": os.path.basename(voice),
                                                     "mime": "audio/mp4", "size": 24_600, "transfer_id": ""})
    add("mesh", a["nick"], a["id"], "Great shot! The band starts at 11, by the way.", 1)
    add("ble:" + a["id"], a["nick"], a["id"], "Do you still have the spare charger?", 1)
    add("ble:" + a["id"], a["nick"], a["id"], "I can pick it up at the market.", 0)
    people = CHANNEL_PEOPLE
    add(GEO, people[0]["nick"], people[0]["id"], "Anyone going to the street festival tonight?")
    add(GEO, people[2]["nick"], people[2]["id"], "Yes! The food trucks open at 6 pm.", 2)
    add(GEO, people[1]["nick"], people[1]["id"], "Teleported in to say hi from far away 👋", 1, teleported=True)
    add(GEO, people[3]["nick"], people[3]["id"], "Weather looks good, no rain until tomorrow.", 2)
    add(GEO, ME["nick"], ME["peer_id"], "See you there. I will be near the main stage.", 1, me=True)
    add(GEO, people[4]["nick"], people[4]["id"], "Is the subway running late tonight?", 2)
    add(GEO, people[5]["nick"], people[5]["id"], "Until 1 am on weekends.", 1)
    add("dm:" + NOSTR_PEER["id"], NOSTR_PEER["nick"], NOSTR_PEER["id"], "Thanks for the tip about the festival!", 1)
    return items


def state(active):
    rooms = [
        {"key": "mesh", "kind": "mesh", "title": "mesh", "teleported": False, "target": "", "precision": "", "members": 0},
        {"key": "ble:" + PEERS[0]["id"], "kind": "ble_dm", "title": PEERS[0]["nick"], "teleported": False,
         "target": PEERS[0]["id"], "precision": "", "members": 0},
        {"key": GEO, "kind": "geo", "title": f"#{GEO}", "teleported": False, "target": "",
         "precision": "City", "members": len(CHANNEL_PEOPLE)},
        {"key": "dm:" + NOSTR_PEER["id"], "kind": "nostr_dm", "title": f"{NOSTR_PEER['nick']}#{NOSTR_PEER['id'][:6]}",
         "teleported": False, "target": NOSTR_PEER["id"], "precision": "", "members": 0},
    ]
    return {
        "t": "state", "active": active, **ME, "rooms": rooms,
        "participants": CHANNEL_PEOPLE if active == GEO else [],
        "ble": {"connections": len(PEERS), "peers": PEERS},
        "relays": {"up": 5, "total": 6, "custom": [{"url": "wss://relay.example.com", "up": True, "error": ""}]},
        "tor": None, "tor_mode": "auto", "pow": 8, "default_net": GEO[:4], "media_mode": "ask",
        "pending_files": [], "favorites": [], "blocked": [],
    }


def globe_event():
    out = subprocess.run([CORE, "--globe-json"], capture_output=True, text=True, timeout=30, check=True)
    ev = json.loads(out.stdout)
    up_names = {"New York", "Nova York", "Toronto", "Frankfurt", "Amsterdam", "Amsterdã"}
    for r in ev.get("regions", []):
        for relay in r.get("relays", []):
            relay["state"] = "up" if r.get("name") in up_names else "idle"
    ev.update({"t": "globe", "open": True, "query": "", "home": GEO[:4]})
    return ev


def region_hits(ev):
    hits = []
    for i, r in enumerate(ev.get("regions", [])):
        label = r["name"] if r.get("country") in ("", r["name"]) else f"{r['name']}, {r['country']}"
        hits.append({"kind": "relays", "name": r["name"], "label": label, "country": r.get("country", ""),
                     "lat": r["lat"], "lon": r["lon"], "geohash": "", "nearest": i, "km": 0.0})
    return hits


# ------------------------------------------------------------------ stand-ins
import kchat.ui.main_window as mw  # noqa: E402
from kchat.bluetooth import STATE_ON  # noqa: E402
from kchat.core_process import CoreClient  # noqa: E402


class SampleCore(CoreClient):
    def start(self):
        self._ready = True
        self.connected.emit({"t": "hello", "protocol": 1})
        self.state_changed.emit(state("mesh"))
        self.messages_received.emit(MESSAGES)

    def stop(self, wait_ms=0):
        self._ready = False

    def command(self, cmd, callback=None, **args):
        if cmd == "switch":
            self.state_changed.emit(state(args.get("room", "mesh")))
        elif cmd == "globe":
            self.globe_data.emit(GLOBE)
        elif cmd == "globe_search":
            self.globe_results.emit(args.get("query", ""), HITS if not args.get("query") else [])
        if callback:
            QTimer.singleShot(0, lambda: callback(True, ""))
        return 0


class SampleBluetooth(mw.BluetoothMonitor):
    def start(self):
        self._set(STATE_ON, "hci0")

    def refresh(self):
        pass


mw.CoreClient = SampleCore
mw.BluetoothMonitor = SampleBluetooth

app = QApplication(sys.argv)
app.setApplicationName(APP_ID)
app.setApplicationDisplayName(APP_NAME)
app.setDesktopFileName(APP_ID)
i18n.install_qt_translators(app)
if os.path.exists(ICON_PATH):
    from PySide6.QtGui import QIcon
    app.setWindowIcon(QIcon(ICON_PATH))

GLOBE = globe_event()
HITS = region_hits(GLOBE)
PHOTO, VOICE = sample_files()
MESSAGES = messages(PHOTO, VOICE)
window = mw.MainWindow()
window.prefs["notify"] = False          # no desktop notifications while capturing


def park_cursor():
    QCursor.setPos(QPoint(5000, 5000))


def save(widget_image, name):
    path = os.path.join(OUT, f"{name}{SUFFIX}.png")
    widget_image.save(path)
    print("saved", path, flush=True)


def grab(widget, name):
    park_cursor()
    save(widget.grab().toImage(), name)


def shot_chat():
    window.resize(W, H)
    window.view.scrollToBottom()
    grab(window, "chat")


def to_channel():
    window._switch_to(GEO)


def shot_channel():
    window.view.scrollToBottom()
    grab(window, "channel")


def open_globe():
    window._open_globe()
    g = window.globe
    g.resize(W, H)
    g.search.setText("")
    names = [r["name"] for r in GLOBE["regions"]]
    for wanted in ("New York", "Nova York"):
        if wanted in names:
            g._choose(HITS[names.index(wanted)])
            g.precision.setCurrentIndex(g.precision.findData(4))
            break


def shot_globe():
    g = window.globe
    g.view.fly_to(38.0, -60.0, 1.5)
    QTimer.singleShot(1500, lambda: (grab(g, "globe"), g.hide()))


def shot_settings():
    from kchat.ui.dialogs import SettingsDialog
    window._switch_to("mesh")
    window.resize(W, H)
    dlg = SettingsDialog(window.state, dict(window.prefs, autostart=False), {}, window)
    dlg.tabs.setCurrentIndex(1)
    dlg.show()
    dlg.adjustSize()

    def compose():
        base = window.grab().toImage()
        top = dlg.grab().toImage()
        p = QPainter(base)
        p.fillRect(base.rect(), QColor(0, 0, 0, 90))
        x, y = (base.width() - top.width()) // 2, (base.height() - top.height()) // 2
        p.setPen(QColor(0, 0, 0, 60))
        p.drawRect(x - 1, y - 1, top.width() + 1, top.height() + 1)
        p.drawImage(x, y, top)
        p.end()
        save(base, "settings")
        dlg.close()
    park_cursor()
    QTimer.singleShot(800, compose)


STEPS = [
    (300, lambda: (park_cursor(), window.resize(W, H), window.show())),
    (2500, shot_chat),
    (3000, to_channel),
    (4500, shot_channel),
    (5000, open_globe),
    (6500, shot_globe),
    (9000, shot_settings),
    (11500, lambda: (window.quit_app(), app.quit())),
]
for delay, fn in STEPS:
    QTimer.singleShot(delay, fn)
sys.exit(app.exec())
