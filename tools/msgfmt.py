#!/usr/bin/env python3
"""Compiles .po files to .mo without needing GNU gettext (pure Python).

  tools/msgfmt.py po/pt_BR.po out/pt_BR/LC_MESSAGES/kchat.mo
  tools/msgfmt.py --all DEST     compile every po/<lang>.po into DEST/<lang>/LC_MESSAGES/kchat.mo
"""
import glob
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "app"))

from kchat.i18n import DOMAIN, compile_po  # noqa: E402


def main(argv):
    if len(argv) == 3 and argv[1] == "--all":
        for po in sorted(glob.glob(os.path.join(ROOT, "po", "*.po"))):
            lang = os.path.splitext(os.path.basename(po))[0]
            mo = os.path.join(argv[2], lang, "LC_MESSAGES", DOMAIN + ".mo")
            print(f"{lang}: {compile_po(po, mo)} messages")
        return 0
    if len(argv) == 3:
        print(f"{compile_po(argv[1], argv[2])} messages")
        return 0
    print(__doc__.strip(), file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
