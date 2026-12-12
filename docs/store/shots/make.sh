#!/usr/bin/env bash
# Renders the store screenshots (2880x1800, Mac App Store size) into
# docs/store/screenshots from the real app UI. The Tauri backend is replaced by
# mock.js, which plays a scripted job per scene; Chrome's virtual time
# fast-forwards it. Needs Node (app/node_modules installed) and Google Chrome.
#   docs/store/shots/make.sh            all shots
#   CHROME=/path/to/chrome make.sh      another Chrome
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$here/../../.."
out="$here/../screenshots"
port=8765
chrome="${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
work="$(mktemp -d)"
mkdir -p "$out"

(cd "$root/app" && npx vite build --base ./ --outDir "$work/app" --emptyOutDir >/dev/null)
cp "$here/mock.js" "$work/app/"
sed -i.bak 's|<head>|<head><script src="./mock.js"></script>|' "$work/app/index.html"
cp "$here/frame.html" "$work/"
cp "$root/app/src-tauri/app-icon.png" "$work/icon.png"

python3 -m http.server "$port" --bind 127.0.0.1 --directory "$work" >/dev/null 2>&1 &
server=$!
trap 'kill $server 2>/dev/null; rm -rf "$work"' EXIT
until curl -s -o /dev/null "http://127.0.0.1:$port/frame.html"; do :; done

enc() { python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1]))' "$1"; }

# shot NAME SCENE dark|light VIRTUAL_MS "Headline" "Subline"
# VIRTUAL_MS stops the scene's timers mid-interval, so countdowns look live.
shot() {
  local theme=(--blink-settings=preferredColorScheme=1)
  [ "$3" = dark ] && theme=(--force-dark-mode --blink-settings=preferredColorScheme=0)
  "$chrome" --headless --disable-gpu --hide-scrollbars "${theme[@]}" --force-device-scale-factor=2 \
    --window-size=1440,900 --virtual-time-budget="$4" --screenshot="$out/$1.png" \
    "http://127.0.0.1:$port/frame.html?scene=$2&theme=$3&scale=0.8&h=$(enc "$5")&p=$(enc "$6")" 2>/dev/null
  echo "$out/$1.png"
}

shot 1-hero hero dark 1099500 \
  "Move, click, type, or just stay awake." \
  "Set an interval, press Start, and get on with your day. Vary the timing so it never runs on an exact beat."
shot 2-keep-awake awake dark 3000 \
  "Keep awake, with no permissions." \
  "Keep awake uses your computer's own power settings. No input, no Accessibility access, nothing to approve."
shot 3-keys keys light 282500 \
  "Press the keys you choose." \
  "Any key or combo, like F5 or Ctrl+Shift+A, held as long as you like. Add several and it presses them in order."
shot 4-safeguards safeguards dark 1981000 \
  "Safeguards built in." \
  "Pause while your screen is locked, and stop before your battery runs low."
