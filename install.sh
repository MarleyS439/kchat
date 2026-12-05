#!/usr/bin/env bash
# KChat installer: builds the Rust core and installs KChat for the current user (no sudo).
#
#   curl -fsSL https://raw.githubusercontent.com/MarleyS439/kchat/main/install.sh | bash
#   ./install.sh [options]          (from a checkout of the repository)
#
# Options:
#   --dry-run        show what would be done, change nothing
#   -y, --yes        do not ask for confirmation
#   --uninstall      remove KChat (your identity and settings are kept)
#   --prefix DIR     install under DIR instead of ~/.local
#   --test           install the separate test edition (kchat-teste), for development
#   -h, --help       show this help
#
# Through a pipe, options go after "bash -s --", e.g.:
#   curl -fsSL https://raw.githubusercontent.com/MarleyS439/kchat/main/install.sh | bash -s -- --dry-run
#
# Re-running the installer updates an existing installation. Missing system packages are
# reported with the exact command for your distribution; this script never runs sudo.
#
# Copyright (C) 2026 MarleyS439. All rights reserved. See LICENSE.
set -euo pipefail

REPO_URL="${KCHAT_REPO:-https://github.com/MarleyS439/kchat}"
REPO_REF="${KCHAT_REF:-main}"
MIN_RUST="1.89"

PREFIX="${HOME}/.local"
DRY=0
YES=0
ACTION="install"
EDITION=""

usage() { sed -n '2,/^# Copyright/p' "${BASH_SOURCE[0]:-/dev/null}" 2>/dev/null | sed '$d; s/^# \{0,1\}//' || true; }

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run|-n) DRY=1 ;;
    --yes|-y) YES=1 ;;
    --uninstall|--remove) ACTION="uninstall" ;;
    --prefix) [[ $# -ge 2 ]] || { echo "--prefix needs a directory" >&2; exit 2; }; PREFIX="$2"; shift ;;
    --prefix=*) PREFIX="${1#--prefix=}" ;;
    --test|--teste) EDITION="teste" ;;
    -h|--help)
      if [[ -f "${BASH_SOURCE[0]:-}" ]]; then usage; else
        echo "Usage: install.sh [--dry-run] [--yes] [--uninstall] [--prefix DIR] [--test]"; fi
      exit 0 ;;
    *) echo "Unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done
PREFIX="${PREFIX%/}"
[[ "$PREFIX" == /* ]] || PREFIX="$(pwd)/$PREFIX"

if [[ "$EDITION" == "teste" ]]; then
  APP_ID="kchat-teste"; APP_LABEL="KChat (media test)"; APP_LABEL_PT="KChat (teste de mídia)"
else
  APP_ID="kchat"; APP_LABEL="KChat"; APP_LABEL_PT="KChat"
fi
LIB="${PREFIX}/lib/${APP_ID}"
BIN="${PREFIX}/bin/${APP_ID}"
APPS="${PREFIX}/share/applications"
DESKTOP="${APPS}/${APP_ID}.desktop"
ICON="${PREFIX}/share/icons/hicolor/scalable/apps/${APP_ID}.svg"
ICON_SYM="${PREFIX}/share/icons/hicolor/symbolic/apps/${APP_ID}-symbolic.svg"
METAINFO="${PREFIX}/share/metainfo/io.github.marleys439.${APP_ID}.metainfo.xml"

if [[ -t 1 ]]; then B=$'\e[1m'; R=$'\e[0m'; Y=$'\e[33m'; G=$'\e[32m'; RED=$'\e[31m'; else B=""; R=""; Y=""; G=""; RED=""; fi
say()  { printf '%s\n' "$*"; }
step() { printf '%s==>%s %s\n' "$B" "$R" "$*"; }
warn() { printf '%sWarning:%s %s\n' "$Y" "$R" "$*" >&2; }
die()  { printf '%sError:%s %s\n' "$RED" "$R" "$*" >&2; exit 1; }
run()  { if [[ $DRY -eq 1 ]]; then printf '   [dry-run] %s\n' "$*"; else "$@"; fi; }

confirm() {
  [[ $YES -eq 1 || $DRY -eq 1 ]] && return 0
  if [[ -r /dev/tty ]] && { true </dev/tty; } 2>/dev/null; then
    local answer
    printf '%s [Y/n] ' "$1" >/dev/tty
    read -r answer </dev/tty || answer=""
    [[ -z "$answer" || "$answer" =~ ^[YySs] ]] || { say "Canceled."; exit 1; }
  else
    say "(no terminal to ask for confirmation; continuing. Use --yes to skip this check.)"
  fi
}

# ----------------------------------------------------------------- uninstall
if [[ "$ACTION" == "uninstall" ]]; then
  step "Uninstalling ${APP_LABEL} from ${PREFIX}"
  targets=()
  for p in "$LIB" "$BIN" "$DESKTOP" "$ICON" "$ICON_SYM" "$METAINFO"; do
    [[ -e "$p" || -L "$p" ]] && targets+=("$p")
  done
  # The "Start with the system" entry, only if it starts this installation.
  AUTOSTART="${XDG_CONFIG_HOME:-$HOME/.config}/autostart/${APP_ID}.desktop"
  if [[ -f "$AUTOSTART" ]] && grep -qF -e "$BIN" -e "$LIB/" "$AUTOSTART"; then targets+=("$AUTOSTART"); fi
  if [[ ${#targets[@]} -eq 0 ]]; then
    say "Nothing to remove: ${APP_LABEL} is not installed in ${PREFIX}."
    exit 0
  fi
  say "These files will be removed:"
  printf '   %s\n' "${targets[@]}"
  confirm "Remove them?"
  for p in "${targets[@]}"; do run rm -rf -- "$p"; done
  if [[ $DRY -eq 0 ]]; then
    command -v update-desktop-database >/dev/null && update-desktop-database -q "$APPS" 2>/dev/null || true
    command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
  fi
  if [[ $DRY -eq 1 ]]; then say "${G}Dry run finished.${R} Nothing was removed."; exit 0; fi
  say "${G}Done.${R} Your identity, settings and received files were kept:"
  say "   ~/.local/share/kchat   ~/.config/KChat   ~/.local/state/${APP_ID}   ~/Downloads/KChat"
  say "Delete those folders yourself if you also want to remove them."
  exit 0
fi

# ------------------------------------------------------------ dependencies
OS_ID=""; OS_LIKE=""
if [[ -r /etc/os-release ]]; then
  OS_ID="$(. /etc/os-release; echo "${ID:-}")"
  OS_LIKE="$(. /etc/os-release; echo "${ID_LIKE:-}")"
fi
family() {
  case " $OS_ID $OS_LIKE " in
    *" arch "*|*" cachyos "*|*" manjaro "*|*" endeavouros "*) echo arch ;;
    *" debian "*|*" ubuntu "*) echo debian ;;
    *" fedora "*|*" rhel "*) echo fedora ;;
    *" opensuse"*|*" suse "*|*" sles "*) echo suse ;;
    *) echo unknown ;;
  esac
}
FAMILY="$(family)"

# Package names per distribution family: arch | debian | fedora | suse
pkg() {
  case "$1:$FAMILY" in
    rust:arch) echo "rust" ;;             rust:debian) echo "cargo rustc" ;;
    rust:fedora) echo "cargo rust" ;;     rust:suse) echo "cargo rust" ;;
    cc:arch) echo "base-devel" ;;         cc:debian) echo "build-essential pkg-config" ;;
    cc:fedora) echo "gcc pkgconf-pkg-config" ;; cc:suse) echo "gcc pkgconf-pkg-config" ;;
    dbus:arch) echo "dbus" ;;             dbus:debian) echo "libdbus-1-dev" ;;
    dbus:fedora) echo "dbus-devel" ;;     dbus:suse) echo "dbus-1-devel" ;;
    pyside:arch) echo "pyside6" ;;
    pyside:debian) echo "python3-pyside6.qtwidgets python3-pyside6.qtnetwork python3-pyside6.qtdbus" ;;
    pyside:fedora) echo "python3-pyside6" ;; pyside:suse) echo "python3-pyside6" ;;
    mm:arch) echo "qt6-multimedia" ;;     mm:debian) echo "python3-pyside6.qtmultimedia" ;;
    mm:fedora) echo "qt6-qtmultimedia" ;; mm:suse) echo "qt6-multimedia" ;;
    bluez:arch) echo "bluez bluez-utils" ;; bluez:*) echo "bluez" ;;
    notify:arch) echo "libnotify" ;;      notify:debian) echo "libnotify-bin" ;;
    notify:fedora) echo "libnotify" ;;    notify:suse) echo "libnotify-tools" ;;
    fetch:*) echo "git" ;;
    *) echo "" ;;
  esac
}
install_cmd() {
  case "$FAMILY" in
    arch) echo "sudo pacman -S --needed $*" ;;
    debian) echo "sudo apt install $*" ;;
    fedora) echo "sudo dnf install $*" ;;
    suse) echo "sudo zypper install $*" ;;
    *) echo "install with your package manager: $*" ;;
  esac
}

version_ge() { [[ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -n1)" == "$2" ]]; }

# Python with the system PySide6 (a virtualenv or pyenv usually lacks it).
PYTHON=""
for p in /usr/bin/python3 "$(command -v python3 2>/dev/null || true)"; do
  [[ -n "$p" && -x "$p" ]] || continue
  if "$p" -c "import PySide6.QtWidgets, PySide6.QtDBus, PySide6.QtNetwork" 2>/dev/null; then PYTHON="$p"; break; fi
done
[[ -n "$PYTHON" ]] || PYTHON="$(command -v python3 2>/dev/null || true)"

need=(); optional=(); notes=()
if ! command -v cargo >/dev/null || ! command -v rustc >/dev/null; then
  need+=(rust)
else
  RUST_V="$(rustc --version | awk '{print $2}')"
  if ! version_ge "$RUST_V" "$MIN_RUST"; then
    notes+=("Rust ${RUST_V} is too old (KChat needs ${MIN_RUST} or newer). Update it, e.g. with rustup: https://rustup.rs")
  fi
fi
command -v cc >/dev/null || command -v gcc >/dev/null || need+=(cc)
if command -v pkg-config >/dev/null; then
  pkg-config --exists dbus-1 2>/dev/null || need+=(dbus)
else
  [[ " ${need[*]} " == *" cc "* ]] || need+=(cc)
  need+=(dbus)          # cannot be checked without pkg-config
fi
if [[ -z "$PYTHON" ]] || ! "$PYTHON" -c "import PySide6.QtWidgets, PySide6.QtDBus, PySide6.QtNetwork" 2>/dev/null; then
  need+=(pyside)
elif ! "$PYTHON" -c "import PySide6.QtMultimedia" 2>/dev/null; then
  optional+=(mm); notes+=("Without Qt Multimedia, voice messages and audio playback are disabled.")
fi
command -v bluetoothctl >/dev/null || command -v bluetoothd >/dev/null || [[ -x /usr/lib/bluetooth/bluetoothd ]] \
  || { optional+=(bluez); notes+=("Without BlueZ, only the internet (Nostr) channels work."); }
command -v notify-send >/dev/null || { optional+=(notify); notes+=("Without notify-send, notifications use the tray icon."); }

# Source code: this checkout, or a fresh download.
SRC=""
SELF="${BASH_SOURCE[0]:-}"
if [[ -n "$SELF" && -f "$SELF" ]]; then
  d="$(cd "$(dirname "$SELF")" && pwd)"
  [[ -f "$d/core/Cargo.toml" && -d "$d/app/kchat" ]] && SRC="$d"
fi
if [[ -z "$SRC" ]] && ! command -v git >/dev/null && ! { command -v curl >/dev/null && command -v tar >/dev/null; }; then
  need+=(fetch)
fi

# ------------------------------------------------------------------- plan
step "KChat installer"
say "This will:"
if [[ -n "$SRC" ]]; then
  say "  1. build the Rust core from ${SRC} (cargo build --release --locked)"
else
  say "  1. download ${REPO_URL} (${REPO_REF}) to a temporary folder and build the Rust core"
fi
say "  2. install ${APP_LABEL} into ${LIB}"
say "  3. create the launcher ${BIN}"
say "  4. add the menu entry, icons and AppStream metadata under ${PREFIX}/share"
say "  5. install the translations (English, Português do Brasil)"
[[ -e "$LIB" ]] && say "  (an existing installation in ${LIB} will be updated)"
say "Nothing is installed outside ${PREFIX}, and sudo is never used."
say

if [[ ${#need[@]} -gt 0 || ${#optional[@]} -gt 0 || ${#notes[@]} -gt 0 ]]; then
  pkgs_need=""; for n in "${need[@]}"; do pkgs_need+="$(pkg "$n") "; done
  pkgs_opt="";  for n in "${optional[@]}"; do pkgs_opt+="$(pkg "$n") "; done
  if [[ -n "${pkgs_need// /}" ]]; then
    say "${RED}Missing required packages:${R} ${pkgs_need}"
    say "  Install them with:"
    say "    $(install_cmd ${pkgs_need})"
  fi
  if [[ -n "${pkgs_opt// /}" ]]; then
    say "${Y}Recommended packages:${R} ${pkgs_opt}"
    say "    $(install_cmd ${pkgs_opt})"
  fi
  for n in "${notes[@]}"; do say "  - $n"; done
  [[ "$FAMILY" == "unknown" ]] && say "  (distribution not recognized; package names above are the usual upstream names)"
  say
fi
STOP=0
[[ ${#need[@]} -gt 0 ]] && STOP=1
for n in "${notes[@]}"; do [[ "$n" == Rust* ]] && STOP=1; done
if [[ $STOP -eq 1 ]]; then
  [[ $DRY -eq 1 ]] && { say "[dry-run] The installation would stop here until the requirements above are met."; exit 0; }
  die "install the required packages above, then run the installer again."
fi

confirm "Continue?"

# ------------------------------------------------------------------ fetch
TMPDIR_DL=""
cleanup() { if [[ -n "$TMPDIR_DL" ]]; then rm -rf -- "$TMPDIR_DL"; fi; }
trap cleanup EXIT
if [[ -z "$SRC" ]]; then
  step "Downloading KChat"
  if [[ $DRY -eq 1 ]]; then
    say "   [dry-run] git clone --depth 1 --branch ${REPO_REF} ${REPO_URL} <temporary folder>"
    SRC="<temporary folder>"
  else
    TMPDIR_DL="$(mktemp -d "${TMPDIR:-/tmp}/kchat-install.XXXXXX")"
    if command -v git >/dev/null; then
      git clone --quiet --depth 1 --branch "$REPO_REF" "$REPO_URL" "$TMPDIR_DL/kchat" \
        || die "could not download ${REPO_URL}"
    else
      curl -fsSL "${REPO_URL}/archive/refs/heads/${REPO_REF}.tar.gz" | tar -xz -C "$TMPDIR_DL" \
        || die "could not download ${REPO_URL}"
      mv "$TMPDIR_DL"/kchat-* "$TMPDIR_DL/kchat"
    fi
    SRC="$TMPDIR_DL/kchat"
  fi
fi

# ------------------------------------------------------------------ build
step "Building the core (Rust, release). The first build takes a few minutes…"
if [[ $DRY -eq 1 ]]; then
  say "   [dry-run] (cd ${SRC}/core && cargo build --release --locked)"
else
  (cd "$SRC/core" && cargo build --release --locked) || die "the build failed (see the messages above)."
  [[ -x "$SRC/core/target/release/kchat-core" ]] || die "the build did not produce kchat-core."
fi

# ---------------------------------------------------------------- install
step "Installing into ${LIB}"
if [[ $DRY -eq 1 ]]; then
  say "   [dry-run] copy kchat-core, the app (app/kchat) and compiled translations (po/*.po -> .mo) to ${LIB}"
else
  mkdir -p "${PREFIX}/lib"
  STAGE="$(mktemp -d "${PREFIX}/lib/.${APP_ID}-install.XXXXXX")"
  mkdir -p "$STAGE/bin"
  install -m755 "$SRC/core/target/release/kchat-core" "$STAGE/bin/kchat-core"
  cp -r "$SRC/app/kchat" "$STAGE/kchat"
  find "$STAGE/kchat" -name '__pycache__' -prune -exec rm -rf {} +
  rm -rf "$STAGE/kchat/locale"
  "${PYTHON:-python3}" "$SRC/tools/msgfmt.py" --all "$STAGE/kchat/locale" | sed 's/^/   translations: /'
  printf '%s\n' "$EDITION" > "$STAGE/kchat/EDITION"
  install -m644 "$SRC/LICENSE" "$STAGE/LICENSE"
  [[ -f "$SRC/THIRD-PARTY-NOTICES.md" ]] && install -m644 "$SRC/THIRD-PARTY-NOTICES.md" "$STAGE/THIRD-PARTY-NOTICES.md"
  # Atomic swap: a running KChat keeps working until it is restarted.
  rm -rf "${LIB}.old"
  [[ -d "$LIB" ]] && mv "$LIB" "${LIB}.old"
  mv "$STAGE" "$LIB"
  rm -rf "${LIB}.old"
fi

step "Creating the launcher, menu entry and icons"
quote_exec() { if [[ "$1" == *[[:space:]]* ]]; then printf '"%s"' "$1"; else printf '%s' "$1"; fi; }
if [[ $DRY -eq 1 ]]; then
  say "   [dry-run] write ${BIN}"
  say "   [dry-run] write ${DESKTOP}"
  say "   [dry-run] write ${ICON} and ${ICON_SYM}"
  say "   [dry-run] write ${METAINFO}"
else
  mkdir -p "${PREFIX}/bin" "$APPS" "$(dirname "$ICON")" "$(dirname "$ICON_SYM")" "$(dirname "$METAINFO")"
  printf '#!/usr/bin/env bash\nexec %q %q "$@"\n' "${PYTHON:-/usr/bin/python3}" "${LIB}/kchat/main.py" > "${BIN}.tmp"
  chmod 755 "${BIN}.tmp" && mv "${BIN}.tmp" "$BIN"
  ICON_SRC="$SRC/app/kchat/assets/${APP_ID}.svg"
  [[ -f "$ICON_SRC" ]] || ICON_SRC="$SRC/app/kchat/assets/kchat.svg"
  install -m644 "$ICON_SRC" "$ICON"
  install -m644 "$SRC/app/kchat/assets/kchat-symbolic.svg" "$ICON_SYM"
  EXEC="$(quote_exec "$BIN")"
  esc() { printf '%s' "$1" | sed 's/[&|\\]/\\&/g'; }
  sed -e "s|@NAME@|$(esc "$APP_LABEL")|" -e "s|@NAME_PT@|$(esc "$APP_LABEL_PT")|" \
      -e "s|@EXEC@|$(esc "$EXEC")|g" -e "s|@APP_ID@|${APP_ID}|g" \
      "$SRC/data/kchat.desktop.in" > "${DESKTOP}.tmp"
  command -v konsole >/dev/null || sed -i -e '/^Actions=/d' -e '/^\[Desktop Action terminal\]/,$d' "${DESKTOP}.tmp"
  mv "${DESKTOP}.tmp" "$DESKTOP"
  sed -e "s|<id>io.github.marleys439.kchat</id>|<id>io.github.marleys439.${APP_ID}</id>|" \
      -e "s|kchat.desktop</launchable>|${APP_ID}.desktop</launchable>|" \
      -e "s|<binary>kchat</binary>|<binary>${APP_ID}</binary>|" \
      "$SRC/data/io.github.marleys439.kchat.metainfo.xml" > "$METAINFO"
  command -v update-desktop-database >/dev/null && update-desktop-database -q "$APPS" 2>/dev/null || true
  command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
fi

say
if [[ $DRY -eq 1 ]]; then
  say "${G}Dry run finished.${R} Nothing was changed."
  exit 0
fi
say "${G}KChat is installed.${R}"
say "  Graphical interface: the Plasma menu (${APP_LABEL}) or run: ${APP_ID}"
say "  Terminal mode:       ${APP_ID} --no-ui"
say "  Core log:            ~/.local/state/${APP_ID}/core-stderr.log"
case ":${PATH}:" in *":${PREFIX}/bin:"*) ;; *) say "  Note: ${PREFIX}/bin is not in your PATH; use the menu or ${BIN}." ;; esac
if [[ "$EDITION" == "teste" ]]; then
  say "  Note: the normal and test editions share the Bluetooth adapter and identity; only one runs at a time."
fi
