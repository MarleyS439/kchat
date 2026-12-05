"""Translations: English is the source language; other languages come from gettext catalogs.

The language follows the system (LANGUAGE, LC_ALL, LC_MESSAGES, LANG, like gettext itself);
KCHAT_LANG overrides it. The installer compiles po/<lang>.po into
kchat/locale/<lang>/LC_MESSAGES/kchat.mo; when running from the source tree, the .po file is
compiled in memory instead, so no extra tool is needed in either case.

This module has no Qt dependency (it is also used by the terminal mode and the installer).
"""
from __future__ import annotations

import ast
import gettext as _gettext
import io
import os
import struct
from typing import Dict, Iterable, List, Optional, Tuple

DOMAIN = "kchat"
SUPPORTED = ("pt_BR",)          # besides English, the source language
_HERE = os.path.dirname(os.path.abspath(__file__))
LOCALE_DIR = os.path.join(_HERE, "locale")
PO_DIR = os.path.normpath(os.path.join(_HERE, "..", "..", "po"))


# ------------------------------------------------------------ language choice
def normalize(value: str) -> Optional[str]:
    """Maps one locale name (pt_BR.UTF-8, pt, en_US, C…) to a shipped language.

    Returns "en", one of SUPPORTED, or None when the language is not shipped.
    """
    value = (value or "").strip().split(".")[0].split("@")[0].replace("-", "_")
    if not value:
        return None
    if value in ("C", "POSIX") or value.lower().startswith("en"):
        return "en"
    if value.lower().startswith("pt"):
        return "pt_BR"          # the only Portuguese catalog
    return None


def detect(env: Optional[Dict[str, str]] = None) -> str:
    """Language for this process: KCHAT_LANG, then the gettext variables, else English."""
    env = os.environ if env is None else env
    forced = normalize(env.get("KCHAT_LANG", ""))
    if forced:
        return forced
    for var in ("LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"):
        value = env.get(var, "")
        if not value:
            continue
        # LANGUAGE is a list of preferences; the other variables hold one locale.
        for item in value.split(":") if var == "LANGUAGE" else [value]:
            lang = normalize(item)
            if lang:
                return lang
        if var != "LANGUAGE":
            return "en"         # a locale is set but not shipped: use English
    return "en"


# ------------------------------------------------------------- .po and .mo
Catalog = Dict[Tuple[str, Optional[str]], List[str]]   # (msgid, msgid_plural) -> msgstr(s)


def parse_po(text: str) -> Tuple[Catalog, str]:
    """Reads a .po file: returns ({(msgid, plural): [msgstr…]}, header). Fuzzy entries are skipped."""
    catalog: Catalog = {}
    header = ""
    entry: Dict[str, object] = {}
    fuzzy = False
    field = None

    def flush():
        nonlocal entry, fuzzy, header
        if "msgid" in entry:
            msgid = entry["msgid"]
            strs = entry.get("msgstr", {})
            values = [strs[i] for i in sorted(strs)] if strs else []
            if msgid == "":
                header = values[0] if values else ""
            elif not fuzzy and values and all(values):
                catalog[(msgid, entry.get("msgid_plural"))] = values
        entry, fuzzy = {}, False

    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            flush()
            field = None
            continue
        if line.startswith("#"):
            if "msgid" in entry:        # a comment starts the next entry
                flush()
                field = None
            if line.startswith("#,") and "fuzzy" in line:
                fuzzy = True
            continue
        if line.startswith('"'):
            value = ast.literal_eval(line)
        else:
            key, _sep, rest = line.partition(" ")
            value = ast.literal_eval(rest.strip())
            if key in ("msgid", "msgctxt") and "msgid" in entry:
                flush()
            if key.startswith("msgstr["):
                field = ("msgstr", int(key[7:-1]))
            elif key == "msgstr":
                field = ("msgstr", 0)
            elif key in ("msgid", "msgid_plural", "msgctxt"):
                field = (key, None)
            else:
                raise ValueError(f"unexpected line in .po file: {raw!r}")
            if field[0] == "msgstr":
                entry.setdefault("msgstr", {})[field[1]] = ""
            else:
                entry[field[0]] = ""
        if field is None:
            raise ValueError(f"string without a keyword in .po file: {raw!r}")
        if field[0] == "msgstr":
            entry["msgstr"][field[1]] += value
        else:
            entry[field[0]] += value
    flush()
    return catalog, header


def make_mo(catalog: Catalog, header: str) -> bytes:
    """Builds a GNU .mo file (the format gettext reads) from a parsed catalog."""
    pairs = {"": header}
    for (msgid, plural), values in catalog.items():
        key = msgid if plural is None else msgid + "\0" + plural
        pairs[key] = "\0".join(values)
    keys = sorted(pairs)
    ids = b""
    strs = b""
    offsets = []
    for k in keys:
        kb, vb = k.encode("utf-8"), pairs[k].encode("utf-8")
        offsets.append((len(ids), len(kb), len(strs), len(vb)))
        ids += kb + b"\0"
        strs += vb + b"\0"
    n = len(keys)
    key_start = 7 * 4 + 16 * n
    value_start = key_start + len(ids)
    koffsets, voffsets = [], []
    for o1, l1, o2, l2 in offsets:
        koffsets += [l1, o1 + key_start]
        voffsets += [l2, o2 + value_start]
    out = struct.pack("Iiiiiii", 0x950412DE, 0, n, 7 * 4, 7 * 4 + n * 8, 0, 0)
    out += struct.pack(f"{len(koffsets)}i", *koffsets)
    out += struct.pack(f"{len(voffsets)}i", *voffsets)
    return out + ids + strs


def compile_po(po_path: str, mo_path: str) -> int:
    """Compiles one .po file to .mo; returns the number of translated messages."""
    with open(po_path, encoding="utf-8") as f:
        catalog, header = parse_po(f.read())
    os.makedirs(os.path.dirname(mo_path) or ".", exist_ok=True)
    tmp = mo_path + ".tmp"
    with open(tmp, "wb") as f:
        f.write(make_mo(catalog, header))
    os.replace(tmp, mo_path)
    return len(catalog)


def load(lang: str, locale_dir: str = LOCALE_DIR, po_dir: str = PO_DIR) -> _gettext.NullTranslations:
    """Translations for a language: the installed .mo, else the .po from the source tree."""
    if lang == "en":
        return _gettext.NullTranslations()
    mo = os.path.join(locale_dir, lang, "LC_MESSAGES", DOMAIN + ".mo")
    try:
        with open(mo, "rb") as f:
            return _gettext.GNUTranslations(f)
    except OSError:
        pass
    po = os.path.join(po_dir, lang + ".po")
    try:
        with open(po, encoding="utf-8") as f:
            catalog, header = parse_po(f.read())
        return _gettext.GNUTranslations(io.BytesIO(make_mo(catalog, header)))
    except (OSError, ValueError, SyntaxError):
        return _gettext.NullTranslations()


# ---------------------------------------------------------------- public API
LANG = detect()
# The core (kchat-core) is a child process or replaces this one (terminal mode): same language.
os.environ.setdefault("KCHAT_LANG", LANG)
_translations = load(LANG)


def _(message: str) -> str:
    """Translates a message (English source text)."""
    return _translations.gettext(message)


def ngettext(singular: str, plural: str, n: int) -> str:
    """Translates a message with a number, choosing the right plural form."""
    return _translations.ngettext(singular, plural, n)


def N_(message: str) -> str:
    """Marks a string for extraction without translating it yet."""
    return message


def qt_locale_name() -> str:
    """Locale name for Qt (standard buttons, file dialogs, context menus)."""
    return "en_US" if LANG == "en" else LANG


def install_qt_translators(app) -> None:
    """Loads Qt's own translations (Ok/Cancel/Save, file dialog…) for the chosen language."""
    try:
        from PySide6.QtCore import QLibraryInfo, QLocale, QTranslator
    except ImportError:
        return
    if LANG == "en":
        # Dates follow the English UI, but keep the system's own English variant (en_GB, en_CA…).
        if QLocale.system().language() != QLocale.Language.English:
            QLocale.setDefault(QLocale("en_US"))
        return
    QLocale.setDefault(QLocale(qt_locale_name()))
    path = QLibraryInfo.path(QLibraryInfo.LibraryPath.TranslationsPath)
    for name in ("qtbase", "qtmultimedia"):
        tr = QTranslator(app)
        if tr.load(QLocale(qt_locale_name()), name, "_", path):
            app.installTranslator(tr)


def extract_messages(paths: Iterable[str]) -> List[Tuple[str, Optional[str], str]]:
    """Finds _("…"), N_("…") and ngettext("…", "…", n) calls: [(msgid, plural, "file:line")].

    Used by tools/update_po.py and by the tests (so a forgotten translation fails the tests).
    """
    found: Dict[Tuple[str, Optional[str]], str] = {}
    for path in paths:
        with open(path, encoding="utf-8") as f:
            tree = ast.parse(f.read(), path)
        for node in ast.walk(tree):
            if not isinstance(node, ast.Call) or not isinstance(node.func, ast.Name):
                continue
            args = node.args
            if node.func.id in ("_", "N_") and args:
                key = (_literal(args[0], path, node), None)
            elif node.func.id == "ngettext" and len(args) >= 2:
                key = (_literal(args[0], path, node), _literal(args[1], path, node))
            else:
                continue
            found.setdefault(key, f"{os.path.relpath(path)}:{node.lineno}")
    return [(k[0], k[1], where) for k, where in found.items()]


def _literal(node, path, call) -> str:
    if isinstance(node, ast.Constant) and isinstance(node.value, str):
        return node.value
    raise ValueError(f"{path}:{call.lineno}: translatable text must be a string literal")
