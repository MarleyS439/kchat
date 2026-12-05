#!/usr/bin/env python3
"""Updates the translation files from the source code.

  tools/update_po.py          rewrite po/kchat.pot and add new messages to every po/<lang>.po

Messages are the English texts inside _("…"), N_("…") and ngettext("…", "…", n) in app/kchat.
Existing translations are kept; messages no longer used are dropped; new ones are added
untranslated (the tests fail until they are translated).
"""
import glob
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "app"))

from kchat.i18n import extract_messages, parse_po  # noqa: E402

PLURAL_FORMS = {"pt_BR": "nplurals=2; plural=(n > 1);"}
LANG_NAMES = {"pt_BR": "Portuguese (Brazil)"}


def sources():
    return sorted(glob.glob(os.path.join(ROOT, "app", "kchat", "**", "*.py"), recursive=True))


def quote(text: str) -> str:
    """A .po string, split after each newline like msgmerge does."""
    esc = text.replace("\\", "\\\\").replace('"', '\\"').replace("\t", "\\t")
    parts = esc.split("\n")
    lines = [p + "\\n" for p in parts[:-1]] + ([parts[-1]] if parts[-1] else [])
    if len(lines) <= 1:
        return f'"{lines[0] if lines else ""}"'
    return '""\n' + "\n".join(f'"{line}"' for line in lines)


def write(path, header, messages, translations=None):
    out = [header.rstrip("\n"), ""]
    for msgid, plural, where in messages:
        out.append(f"#: {where}")
        if "{" in msgid:
            out.append("#, python-brace-format")
        out.append(f"msgid {quote(msgid)}")
        values = (translations or {}).get((msgid, plural))
        if plural is None:
            out.append(f"msgstr {quote(values[0] if values else '')}")
        else:
            out.append(f"msgid_plural {quote(plural)}")
            for i in range(2):
                out.append(f"msgstr[{i}] {quote(values[i] if values and i < len(values) else '')}")
        out.append("")
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(out))


def header(lang=None):
    lines = [
        "# KChat translations.",
        "# Copyright (C) 2026 MarleyS439. All rights reserved. See LICENSE.",
        'msgid ""',
        'msgstr ""',
        '"Project-Id-Version: kchat\\n"',
        '"Report-Msgid-Bugs-To: https://github.com/MarleyS439/kchat/issues\\n"',
    ]
    if lang:
        lines += [f'"Language: {lang}\\n"', f'"Language-Team: {LANG_NAMES.get(lang, lang)}\\n"',
                  '"Last-Translator: MarleyS439\\n"', '"PO-Revision-Date: 2026-12-05 00:00+0000\\n"']
    lines += [
        '"MIME-Version: 1.0\\n"',
        '"Content-Type: text/plain; charset=UTF-8\\n"',
        '"Content-Transfer-Encoding: 8bit\\n"',
        f'"Plural-Forms: {PLURAL_FORMS.get(lang, "nplurals=2; plural=(n != 1);")}\\n"',
        "",
    ]
    return "\n".join(lines)


def main():
    messages = sorted(extract_messages(sources()), key=lambda m: (m[2].split(":")[0], int(m[2].split(":")[1])))
    os.chdir(ROOT)
    write(os.path.join(ROOT, "po", "kchat.pot"), header(), messages)
    for po in sorted(glob.glob(os.path.join(ROOT, "po", "*.po"))):
        lang = os.path.splitext(os.path.basename(po))[0]
        with open(po, encoding="utf-8") as f:
            catalog, _hdr = parse_po(f.read())
        write(po, header(lang), messages, catalog)
        missing = sum(1 for m in messages if (m[0], m[1]) not in catalog)
        print(f"{po}: {len(messages)} messages, {missing} untranslated")


if __name__ == "__main__":
    main()
