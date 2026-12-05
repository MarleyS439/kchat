"""Translation tests. Run in app/:  python3 -m unittest discover tests"""
import configparser
import glob
import gettext
import io
import os
import string
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from kchat import i18n  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SOURCES = sorted(glob.glob(os.path.join(ROOT, "app", "kchat", "**", "*.py"), recursive=True))
LANGS = sorted(os.path.splitext(os.path.basename(p))[0] for p in glob.glob(os.path.join(ROOT, "po", "*.po")))


def fields(text):
    return sorted({name for _lit, name, _spec, _conv in string.Formatter().parse(text) if name is not None})


def read_po(lang):
    with open(os.path.join(ROOT, "po", f"{lang}.po"), encoding="utf-8") as f:
        return i18n.parse_po(f.read())


class Detection(unittest.TestCase):
    def test_system_variables(self):
        cases = [
            ({}, "en"),
            ({"LANG": "pt_BR.UTF-8"}, "pt_BR"),
            ({"LANG": "pt_PT.UTF-8"}, "pt_BR"),
            ({"LANG": "en_US.UTF-8"}, "en"),
            ({"LANG": "de_DE.UTF-8"}, "en"),            # not shipped: English
            ({"LANG": "C.UTF-8"}, "en"),
            ({"LANG": "pt_BR.UTF-8", "LC_ALL": "C"}, "en"),
            ({"LANG": "en_US.UTF-8", "LC_MESSAGES": "pt_BR.UTF-8"}, "pt_BR"),
            ({"LANG": "en_US.UTF-8", "LANGUAGE": "pt_BR:en"}, "pt_BR"),
            ({"LANG": "pt_BR.UTF-8", "LANGUAGE": "de:en_GB"}, "en"),
            ({"LANG": "pt_BR.UTF-8", "LANGUAGE": "de"}, "pt_BR"),  # LANGUAGE has nothing shipped
            ({"LANG": "pt_BR.UTF-8", "KCHAT_LANG": "en"}, "en"),
            ({"LANG": "en_US.UTF-8", "KCHAT_LANG": "pt_BR"}, "pt_BR"),
            ({"LANG": "pt_BR@euro"}, "pt_BR"),
        ]
        for env, expected in cases:
            with self.subTest(env=env):
                self.assertEqual(i18n.detect(env), expected)


class Catalogs(unittest.TestCase):
    def setUp(self):
        self.messages = i18n.extract_messages(SOURCES)

    def test_there_are_messages_and_languages(self):
        self.assertGreater(len(self.messages), 200)
        self.assertIn("pt_BR", LANGS)

    def test_every_message_is_translated(self):
        for lang in LANGS:
            catalog, header = read_po(lang)
            self.assertIn("Plural-Forms:", header)
            missing = [f"{where}: {msgid!r}" for msgid, plural, where in self.messages
                       if (msgid, plural) not in catalog]
            self.assertEqual(missing, [], f"{lang}: untranslated (run tools/update_po.py and translate)")

    def test_placeholders_match(self):
        for lang in LANGS:
            catalog, _header = read_po(lang)
            for (msgid, plural), values in catalog.items():
                with self.subTest(lang=lang, msgid=msgid):
                    self.assertEqual(len(values), 1 if plural is None else 2)
                    for value in values:
                        self.assertEqual(fields(value), fields(msgid))
                    # The translated text formats without errors.
                    for value in values:
                        value.format(**{name: "x" for name in fields(value)})

    def test_mo_compiler_matches_the_po_file(self):
        for lang in LANGS:
            catalog, header = read_po(lang)
            tr = gettext.GNUTranslations(io.BytesIO(i18n.make_mo(catalog, header)))
            for (msgid, plural), values in catalog.items():
                if plural is None:
                    self.assertEqual(tr.gettext(msgid), values[0])
                else:
                    self.assertEqual(tr.ngettext(msgid, plural, 1), values[0])
                    self.assertEqual(tr.ngettext(msgid, plural, 5), values[1])

    def test_installed_and_source_tree_catalogs(self):
        with tempfile.TemporaryDirectory() as tmp:
            # Source tree (no .mo yet): the .po file is used.
            tr = i18n.load("pt_BR", locale_dir=tmp)
            self.assertEqual(tr.gettext("Today"), "Hoje")
            self.assertEqual(tr.ngettext("{n} person nearby", "{n} people nearby", 1), "{n} pessoa por perto")
            self.assertEqual(tr.ngettext("{n} person nearby", "{n} people nearby", 2), "{n} pessoas por perto")
            # Installed: compiled .mo, without the .po files.
            mo = os.path.join(tmp, "pt_BR", "LC_MESSAGES", "kchat.mo")
            i18n.compile_po(os.path.join(ROOT, "po", "pt_BR.po"), mo)
            tr = i18n.load("pt_BR", locale_dir=tmp, po_dir=os.path.join(tmp, "none"))
            self.assertEqual(tr.gettext("Settings"), "Configurações")
            # English needs no catalog.
            self.assertEqual(i18n.load("en", locale_dir=tmp).gettext("Settings"), "Settings")


class DesktopFiles(unittest.TestCase):
    def test_desktop_entry_is_translated(self):
        cp = configparser.RawConfigParser(strict=True, delimiters=("=",))
        cp.optionxform = str
        cp.read(os.path.join(ROOT, "data", "kchat.desktop.in"), encoding="utf-8")
        for section, keys in (("Desktop Entry", ("Name", "GenericName", "Comment", "Keywords")),
                              ("Desktop Action terminal", ("Name",))):
            for key in keys:
                for lang in LANGS:
                    with self.subTest(section=section, key=key, lang=lang):
                        self.assertTrue(cp.get(section, f"{key}[{lang}]", fallback=""))

    def test_metainfo_is_translated(self):
        root = ET.parse(os.path.join(ROOT, "data", "io.github.marleys439.kchat.metainfo.xml")).getroot()
        lang_attr = "{http://www.w3.org/XML/1998/namespace}lang"
        self.assertEqual(root.findtext("project_license"),
                         "LicenseRef-proprietary=https://github.com/MarleyS439/kchat/blob/main/LICENSE")
        for lang in LANGS:
            summaries = [e for e in root.findall("summary") if e.get(lang_attr) == lang]
            self.assertEqual(len(summaries), 1)
            source = [p for p in root.find("description").findall("p") if p.get(lang_attr) is None]
            translated = [p for p in root.find("description").findall("p") if p.get(lang_attr) == lang]
            self.assertEqual(len(source), len(translated))


if __name__ == "__main__":
    unittest.main()
