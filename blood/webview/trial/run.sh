#!/bin/sh
# Runs the trial in a virtual X11 screen: blood/webview/trial/run.sh [folder for the report]
# `ui` draws with Vulkan: Mesa's software driver is enough.
here=$(cd "$(dirname "$0")" && pwd); out=${1:-/tmp/cn-webview-trial}
rm -rf "$out"; mkdir -p "$out"
node "$here/serve.mjs" "$out/port" & site=$!
trap 'kill $site' EXIT
until [ -s "$out/port" ]; do sleep 0.1; done
cd "$here/../.." || exit 1
unset WAYLAND_DISPLAY
mkdir "$out/downloads" && echo "XDG_DOWNLOAD_DIR=\"$out/downloads\"" > "$out/user-dirs.dirs"
export XDG_CONFIG_HOME="$out"
export CN_WEBVIEW_TRIAL="$out" CN_WEBVIEW_SITE="http://localhost:$(cat "$out/port")"
xvfb-run -a -s '-screen 0 1600x1200x24' sh -c '
    (while [ ! -e "$CN_WEBVIEW_TRIAL/look" ]; do sleep 0.2; done; sleep 3
     command -v import >/dev/null && import -window root "$CN_WEBVIEW_TRIAL/window.png") &
    blood test webview -k "the real engine" --show-output' > "$out/test.log" 2>&1
cat "$out/report.txt" "$out/test.log"
[ "$(ls "$out/downloads" | tr '\n' ,)" = "report (1).bin,report.bin," ] && echo "ok   downloads" || echo "FAIL downloads: $(ls "$out/downloads")"