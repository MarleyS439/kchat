#!/usr/bin/env bash
# Regenerates docs/screenshots/*.png (1152x720) from sample data, in Breeze Light and Breeze Dark,
# with the English interface. Uses a throwaway home folder, so nothing personal appears and your
# own settings are not touched. Nothing connects to Bluetooth or the internet.
# Usage: tools/screenshots.sh [path/to/kchat-core]     (default: core/target/release/kchat-core)
# Copyright (C) 2026 MarleyS439. All rights reserved. See LICENSE.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
core="${1:-$repo/core/target/release/kchat-core}"
out="${SCREENSHOTS_OUT:-$repo/docs/screenshots}"
[[ -x "$core" ]] || { echo "kchat-core not found at $core (build it: cd core && cargo build --release)" >&2; exit 1; }
mkdir -p "$out"

for scheme in BreezeLight BreezeDark; do
  suffix=""; icons=breeze
  if [[ "$scheme" == BreezeDark ]]; then suffix="-dark"; icons=breeze-dark; fi
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  mkdir -p "$tmp/config" "$tmp/data" "$tmp/cache" "$tmp/state" "$tmp/runtime"
  chmod 700 "$tmp/runtime"
  {
    cat "/usr/share/color-schemes/$scheme.colors"
    printf '\n[General]\nColorScheme=%s\nfont=Noto Sans,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1\n' "$scheme"
    printf 'smallestReadableFont=Noto Sans,8,-1,5,400,0,0,0,0,0,0,0,0,0,0,1\n'
    printf '\n[Icons]\nTheme=%s\n\n[KDE]\nwidgetStyle=Breeze\n' "$icons"
  } > "$tmp/config/kdeglobals"
  env -i HOME="$tmp" PATH=/usr/bin:/bin USER="sample" \
    XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data" XDG_CACHE_HOME="$tmp/cache" \
    XDG_STATE_HOME="$tmp/state" XDG_RUNTIME_DIR="$tmp/runtime" \
    XDG_DATA_DIRS="${XDG_DATA_DIRS:-/usr/local/share:/usr/share}" \
    LANG=en_US.UTF-8 LANGUAGE=en LC_ALL=en_US.UTF-8 KCHAT_LANG=en \
    QT_QPA_PLATFORM=offscreen QT_QPA_PLATFORMTHEME=kde QT_SCALE_FACTOR=1 \
    dbus-run-session -- /usr/bin/python3 "$repo/tools/screenshot_capture.py" "$repo" "$out" "$suffix" "$core" \
    2>/dev/null | grep '^saved' || true
  rm -rf "$tmp"
  trap - EXIT
done
if command -v magick >/dev/null; then
  for f in "$out"/*.png; do magick "$f" -strip "$f"; done
fi
