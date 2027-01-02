#!/usr/bin/env bash
# Proves the one-file program on Linux, on a virtual screen and in a throwaway home: it is its own server, which listens on
# this computer only, ends with its last window, even a killed one, and steps back when another CodeNomad serves.
# Usage: tools/one-linux.sh out/codenomad [picture.png]    Needs Xvfb; ImageMagick's `import` for the picture.
set -uo pipefail
program=$(realpath "$1") picture=${2:-}
home=$(mktemp -d /tmp/one.XXXXXX)
number=90; while [ -e "/tmp/.X11-unix/X$number" ]; do number=$((number + 1)); done
Xvfb ":$number" -screen 0 1400x900x24 >/dev/null 2>&1 & screen=$!
window='' failed=0
finish() {
  [ -n "$window" ] && kill -9 "$window" 2>/dev/null
  sleep 4; kill "$screen" 2>/dev/null; rm -rf "$home"
}
trap finish EXIT
# Takes the place of its shell, so that `$!` is the program. Nothing inherited: a PATH with Windows folders would find the
# OpenCode of the user.
run() { exec env -i HOME="$home" USER=trial LANG=C.UTF-8 PATH=/usr/bin:/bin DISPLAY=":$number" XDG_RUNTIME_DIR="$home" "$@"; }
say() { if [ "$1" = 0 ]; then echo "ok   $2"; else echo "FAIL $2"; failed=1; fi; }
until_true() { local i; for i in $(seq 1 "$1"); do "${@:2}" && return 0; sleep 0.1; done; return 1; }

data="$home/.config/codenomad-blood" other="$home/.config/codenomad"
record() { sed -n "s/.*\"$1\":\"\{0,1\}\([^\",}]*\).*/\1/p" "$data/runtime.json" 2>/dev/null; }
serves() { [ -n "$(record pid)" ] && kill -0 "$(record pid)" 2>/dev/null; }
gone() { ! kill -0 "$1" 2>/dev/null; }
# The record is empty for a moment while a server leaves its place to the next.
restarted() { local id; id=$(record startId); [ -n "$id" ] && [ "$id" != "$1" ] && serves; }
open_window() { run "$program" >"$home/window.log" 2>&1 & window=$!; until_true 300 serves; }

mkdir -p "$other"
printf 'server:\n  listeningMode: all\n  httpsPort: 9898\nui:\n  theme: dark\n' >"$other/config.yaml"
open_window; say $? "the window starts its server"
server=$(record pid)
[ "$(readlink "/proc/$server/exe")" = "$program" ]; say $? "the server is the same file"
ports=$(ss -ltnp | grep "pid=$server," | awk '{print $4}')
[ -n "$ports" ] && ! grep -qv '^127\.0\.0\.1:' <<<"$ports"; say $? "it listens on this computer only: $(echo $ports)"
grep -q 'theme: dark' "$data/config.yaml" && ! grep -q 9898 "$data/config.yaml"; say $? "it took the settings of the Rust application, not its listener"
sleep 2; kill -0 "$window"; say $? "the window stays"
[ -n "$picture" ] && (run import -window root "$picture")

start=$(record startId); sleep 600 & rust=$!
printf '{"version":1,"pid":%s,"startId":"x","url":"http://127.0.0.1:9","serverVersion":"1","cookieName":"c"}' "$rust" >"$other/runtime.json"
until_true 200 restarted "$start"; say $? "another CodeNomad serves: the server starts again beside it"
server=$(record pid); sleep 3; kill -0 "$server" && kill -0 "$window"; say $? "the window goes on with it"

kill -9 "$window"; window=''
until_true 60 gone "$server"; say $? "the server ends after its window was killed"
open_window; say $? "it opens again"
server=$(record pid); kill "$window"; window=''
until_true 60 gone "$server"; say $? "the server ends after its window was closed"
kill "$rust"; exit $failed
