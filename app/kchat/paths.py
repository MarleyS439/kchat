"""Localização do núcleo (sem dependência de Qt: usado também no modo terminal)."""
import os
import shutil
from typing import Optional


def find_core_binary() -> Optional[str]:
    """Procura o kchat-core: variável de ambiente, instalação, árvore do projeto, PATH."""
    here = os.path.dirname(os.path.abspath(__file__))
    project = os.path.normpath(os.path.join(here, "..", ".."))
    candidates = [
        os.environ.get("KCHAT_CORE", ""),
        os.path.join(here, "..", "bin", "kchat-core"),                    # instalação (~/.local/lib/kchat)
        os.path.join(project, "core", "target", "release", "kchat-core"),  # árvore do projeto
        os.path.join(project, "core", "target", "debug", "kchat-core"),
        os.path.expanduser("~/.local/lib/kchat/bin/kchat-core"),
    ]
    for c in candidates:
        if c and os.path.isfile(c) and os.access(c, os.X_OK):
            return os.path.abspath(c)
    return shutil.which("kchat-core")
