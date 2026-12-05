"""Testes das configurações. Rode em app/:  python3 -m unittest discover tests"""
import os
import sys
import tempfile
import unittest
from unittest import mock

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
os.environ["KCHAT_LANG"] = "en"          # the assertions below use the English texts
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from PySide6.QtCore import Qt  # noqa: E402
from PySide6.QtTest import QTest  # noqa: E402
from PySide6.QtWidgets import QApplication  # noqa: E402

from kchat import autostart  # noqa: E402
from kchat.ui.dialogs import SettingsDialog  # noqa: E402

app = QApplication.instance() or QApplication([])


def state(*relays):
    return {"nick": "ana", "default_net": "6g",
            "relays": {"custom": [{"url": u, "up": up, "error": err} for u, up, err in relays]}}


class Autostart(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        patch = mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": tmp.name, "HOME": tmp.name})
        patch.start()
        self.addCleanup(patch.stop)

    def test_turn_on_and_off(self):
        self.assertFalse(autostart.is_enabled())
        autostart.set_enabled(False)        # desligar o que já está desligado não falha
        autostart.set_enabled(True)
        self.assertTrue(autostart.is_enabled())
        with open(autostart._path(), encoding="utf-8") as f:
            self.assertIn("--background\n", f.read())
        autostart.set_enabled(False)
        self.assertFalse(os.path.exists(autostart._path()))

    def test_disabled_in_system_settings_counts_as_off(self):
        autostart.set_enabled(True)
        with open(autostart._path(), "a", encoding="utf-8") as f:
            f.write("Hidden=true\n")
        self.assertFalse(autostart.is_enabled())
        autostart.set_enabled(True)
        self.assertTrue(autostart.is_enabled())


class Settings(unittest.TestCase):
    def dialog(self, st=None, **prefs):
        d = SettingsDialog(st or state(), prefs, {})
        self.added, self.removed = [], []
        d.relay_add.connect(self.added.append)
        d.relay_remove.connect(self.removed.append)
        d.show()
        self.addCleanup(d.close)
        return d

    def test_values(self):
        v = self.dialog(tray=True, tray_icon="color", autostart=True).values()
        self.assertEqual((v["tray"], v["tray_icon"], v["autostart"], v["nick"]), (True, "color", True, "ana"))
        self.assertEqual(self.dialog().values()["tray_icon"], "symbolic")

    def test_tray_icon_only_matters_with_the_tray_on(self):
        d = self.dialog(tray=False)
        self.assertFalse(d.tray_icon.isEnabled())
        d.tray.setChecked(True)
        self.assertTrue(d.tray_icon.isEnabled())

    def test_enter_adds_the_relay_without_closing(self):
        d = self.dialog()
        d.tabs.setCurrentIndex(1)
        QTest.keyClicks(d.relay_edit, "relay.x.com")
        QTest.keyClick(d.relay_edit, Qt.Key.Key_Return)
        QTest.keyClick(d.relay_edit, Qt.Key.Key_Return)     # repetido, antes da resposta
        self.assertEqual(self.added, ["relay.x.com"])
        self.assertTrue(d.isVisible())
        d.relay_added(False, "Invalid address")
        self.assertEqual((d.relay_edit.text(), d.relay_status.text()), ("relay.x.com", "Invalid address"))
        d._accept()
        self.assertTrue(d.isVisible(), "não salva com um relay digitado e não adicionado")
        d.relay_added(True, "wss://relay.x.com")
        self.assertEqual(d.relay_edit.text(), "")
        d._accept()
        self.assertFalse(d.isVisible())

    def test_list_follows_the_core_and_keeps_the_selection(self):
        d = self.dialog(state(("wss://a.com", False, ""), ("wss://b.com", False, "timeout")))
        self.assertIn("connecting", d.relays.item(0).text())
        self.assertIn("not connected", d.relays.item(1).text())
        d.relays.setCurrentRow(1)
        d.show_relays(state(("wss://a.com", True, ""), ("wss://b.com", True, "")))
        self.assertIn("— connected", d.relays.item(0).text())
        d.relay_remove_btn.click()
        self.assertEqual(self.removed, ["wss://b.com"])
        d.show_relays(state())
        self.assertFalse(d.relay_remove_btn.isEnabled())


if __name__ == "__main__":
    unittest.main()
