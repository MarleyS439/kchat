"""Testes do globo. Rode em app/:  python3 -m unittest discover tests"""
import math
import os
import sys
import unittest

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
os.environ["KCHAT_LANG"] = "en"          # the assertions below use the English texts
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from PySide6.QtCore import Qt  # noqa: E402
from PySide6.QtGui import QColor  # noqa: E402
from PySide6.QtTest import QTest  # noqa: E402
from PySide6.QtWidgets import QApplication  # noqa: E402

from kchat import geohash  # noqa: E402
from kchat.ui.globe import Camera, GlobeView, GlobeWindow, unit  # noqa: E402

app = QApplication.instance() or QApplication([])


def hit(name, lat, lon, nearest=0, kind="relays", gh=""):
    return {"kind": kind, "name": name, "country": "", "label": name, "lat": lat, "lon": lon,
            "geohash": gh, "nearest": nearest, "km": 0.0}


REGIONS = [{"name": n, "country": "", "lat": la, "lon": lo, "relays": [{"host": f"{n}.example", "state": s}]}
           for n, la, lo, s in (("Toronto", 43.65, -79.38, "up"), ("Tóquio", 35.68, 139.65, "idle"))]
SQUARE = [-20, -20, 20, -20, 20, 20, -20, 20, -20, -20]        # "continente" em volta de (0, 0)


class Geometry(unittest.TestCase):
    def test_geohash(self):
        self.assertEqual(geohash.encode(57.64911, 10.40744, 11), "u4pruydqqvj")     # exemplo clássico
        for gh in ("6g", "u4pru", "zzzz", "0000"):
            s, n, w, e = geohash.bbox(gh)
            self.assertEqual(geohash.encode((s + n) / 2, (w + e) / 2, len(gh)), gh)

    def test_camera_roundtrip(self):
        for look in ((0, 0), (-23.5, -46.6), (70, 179)):
            cam = Camera(*look)
            x, y, z = cam.project(unit(*look))
            self.assertAlmostEqual(x, 0)
            self.assertAlmostEqual(y, 0)
            self.assertAlmostEqual(z, 1)
            lat, lon = cam.unproject(0.3, -0.4)
            x, y, z = cam.project(unit(lat, lon))
            self.assertAlmostEqual(x, 0.3)
            self.assertAlmostEqual(y, -0.4)
            self.assertGreater(z, 0)
            self.assertIsNone(cam.unproject(0.9, 0.9))

    def test_land_is_filled_on_the_right_side(self):
        """Inclusive quando o continente dá a volta e contém o ponto oposto ao centro."""
        view = GlobeView()
        view.resize(400, 400)
        world = [-170, -60, 170, -60, 170, 60, -170, 60, -170, -60]     # tudo, menos a faixa em 180°
        for shape, look, land in ((SQUARE, (0, 0), True), (SQUARE, (0, 60), False), (SQUARE, (0, 180), False),
                                  (world, (0, 0), True), (world, (0, 180), False)):
            view.set_world({"land": [shape]})
            view.camera.look_at(*look)
            with_land = QColor(view.grab().toImage().pixelColor(203, 197))
            view.set_world({})
            without = QColor(view.grab().toImage().pixelColor(203, 197))
            self.assertEqual(with_land != without, land, (shape[:2], look))


class Window(unittest.TestCase):
    def setUp(self):
        self.w = GlobeWindow()
        self.searches, self.joined = [], []
        self.w.search_requested.connect(self.searches.append)
        self.w.join_requested.connect(lambda gh, tp: self.joined.append((gh, tp)))
        self.w.open_with({"world": {"land": [SQUARE]}, "regions": REGIONS, "home": "6g", "query": ""})
        self.w.show()
        self.w.show_results("", [hit("Toronto", 43.65, -79.38), hit("Tóquio", 35.68, 139.65, 1)])

    def tearDown(self):
        self.w.close()

    def test_search_then_enter_twice_joins(self):
        QTest.keyClicks(self.w.search, "toq")
        self.assertEqual(self.searches, ["", "t", "to", "toq"])
        self.w.show_results("to", [hit("Toronto", 43.65, -79.38)])      # resposta atrasada
        self.assertEqual(self.w.results.count(), 2)
        self.w.show_results("toq", [hit("Tóquio", 35.68, 139.65, 1)])
        QTest.keyClick(self.w.search, Qt.Key.Key_Return)
        self.assertEqual(self.joined, [])
        self.assertEqual(self.w.join_btn.text(), "Join #xn")
        QTest.keyClick(self.w.search, Qt.Key.Key_Return)
        self.assertEqual(self.joined, [("xn", False)])
        self.assertFalse(self.w.isVisible())

    def test_new_search_forgets_the_previous_choice(self):
        self.w.results.setCurrentRow(0)
        self.assertTrue(self.w.join_btn.isEnabled())
        QTest.keyClicks(self.w.search, "x")
        self.w.show_results("x", [])
        QTest.keyClick(self.w.search, Qt.Key.Key_Return)
        self.assertEqual(self.joined, [])
        self.assertFalse(self.w.join_btn.isEnabled())

    def test_click_on_marker_selects_region(self):
        v = self.w.view
        v._anim.stop()
        v.camera.look_at(43.65, -79.38)
        v.grab()
        QTest.mouseClick(v, Qt.MouseButton.LeftButton, pos=v.rect().center())
        self.assertEqual(self.w.sel_title.text(), "Toronto")
        self.assertEqual(self.w.results.currentRow(), 0)
        self.assertIn("1 connected", self.w.sel_info.text())

    def test_geohash_keeps_its_size_and_refresh_keeps_choice(self):
        self.w.show_results("", [hit("#u4pru", 57.65, 10.41, 0, "geohash", "u4pru")])
        self.w.results.setCurrentRow(0)
        self.w.precision.setCurrentIndex(1)
        self.assertEqual(self.w.channel(), "u4pru")
        self.w.refresh({"regions": REGIONS, "home": "xn"})
        self.assertEqual(self.w.channel(), "u4pru")

    def test_rotation_wraps_longitude_and_stops_at_the_poles(self):
        v = self.w.view
        v._anim.stop()
        v.camera.look_at(0, 0)
        v.rotate(0, math.degrees(math.pi / 2))
        self.assertAlmostEqual(v.camera.lon, 90)
        v.rotate(500, 100)
        self.assertEqual(v.camera.lat, 85)
        self.assertAlmostEqual(v.camera.lon, -170)


if __name__ == "__main__":
    unittest.main()
