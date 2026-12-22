#!/usr/bin/env bash
# bash install/tests/regression_install.sh [cnrs-release path] (also runs under Git Bash; or CNRS_RELEASE=...)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tool=${1:-${CNRS_RELEASE:-cnrs-release}}
tool=$(command -v "$tool") || { echo "cnrs-release not found: $tool" >&2; exit 2; }
sandbox=$(mktemp -d "$here/service.XXXXXXXX")
trap 'rm -rf "$sandbox"' EXIT
work=$sandbox/linux
export TMPDIR=$work HOME=$work CNRS_HOME=$work/home CNRS_CONFIG=$work/config CNRS_STATE=$work/state
export uuid=ec7a951b-779c-411a-88df-24e64c907cbf
mkdir -p "$CNRS_HOME/bin" "$CNRS_HOME/releases/A" "$CNRS_HOME/opencode/current/bin" "$CNRS_CONFIG" "$CNRS_STATE/host.data"
cp "$tool" "$CNRS_HOME/bin/cnrs-release"
chmod +x "$CNRS_HOME/bin/cnrs-release"
cp "$here"/../linux/{common,health,update,rollback,install,check-private}.sh "$work/"
cat >> "$work/common.sh" <<'STUB'

# Substitute the service boundary; use files for pointers even on Git Bash.
point() { printf '%s\n' "$2" > "$CNRS_HOME/$1"; }
linked_version() { if [[ -d $CNRS_HOME/$1 ]]; then cat "$CNRS_HOME/$1/VERSION"; else cat "$CNRS_HOME/$1"; fi; }
stage_release() { echo B; }
trust() {
  echo "$1" >> "$HOME/verified"
  [[ $scenario != I5* ]] || return 1
  echo A
}
systemctl() {
  case $2 in
    show) echo 1234 ;;
    reset-failed) ;;
    daemon-reload|enable) ;;
    try-restart) rm -f "$HOME/live-profile"; echo restart >> "$HOME/unit-restarts" ;;
    start) [[ -f $HOME/live-profile ]] || grep '^CLI_CONFIG=' "$CNRS_CONFIG/codenomad-rs.env" > "$HOME/live-profile" ;;
    restart) linked_version current > "$HOME/active"; cat "$HOME/active" >> "$HOME/restarts" ;;
    *) exit 99 ;;
  esac
}
journalctl() { :; }
readlink() {
  case $1 in
    -f) echo "$CNRS_HOME/releases/A" ;;
    /proc/1234/exe) echo "$CNRS_HOME/releases/A/codenomad-rs" ;;
    *) return 1 ;;
  esac
}
# Simulated clock. An unbounded HTTP operation takes 60 seconds; a bounded one times out.
date() { if [[ $1 == +%s ]]; then cat "$HOME/time"; else echo fixture; fi; }
sleep() { echo "$(( $(cat "$HOME/time") + 1 ))" > "$HOME/time"; }
curl() {
  if [[ $scenario == I9 && $* == *'/api/auth/login'* || $scenario == I9-meta && $* == *'/api/meta'* ]]; then
    local budget=60
    while (($#)); do
      case $1 in
        --max-time|-m) budget=$2; break ;;
        --max-time=*) budget=${1#*=}; break ;;
      esac
      shift
    done
    echo "$(( $(cat "$HOME/time") + budget ))" > "$HOME/time"
    return 28
  fi
  if [[ $* == *'/api/auth/login'* ]]; then
    cat >/dev/null
    if [[ $scenario == I9-meta ]]; then sleep 1; fi
  else printf '{"serverVersion":"A","serverId":"%s"}\n' "$reported_id"; fi
}
if ! command -v jq >/dev/null; then
  # Only the fixture fields health.sh consumes. A missing file still fails the read.
  jq() {
    case $1 in
      -r)
        case $2 in
          .serverVersion) sed -n 's/.*"serverVersion":"\([^"]*\)".*/\1/p' ;;
          .serverId) sed -n 's/.*"serverId":"\([^"]*\)".*/\1/p' "${3:--}" ;;
        esac ;;
      -e) test -f "${!#}" ;;
      -c) echo '[]' ;;
      .connections) echo 1 ;;
      -cn) if [[ $* == *healthy:true* ]]; then echo '{"healthy":true}'; else echo "$*"; fi ;;
      *) return 99 ;;
    esac
  }
fi
STUB
echo 'PORT=47000' > "$CNRS_CONFIG/install.conf"
echo A > "$CNRS_HOME/releases/A/VERSION"
printf '#!/bin/sh\nexit 99\n' > "$CNRS_HOME/releases/A/codenomad-rs"
chmod +x "$CNRS_HOME/releases/A/codenomad-rs"
cp -r "$CNRS_HOME/releases/A" "$CNRS_HOME/current"
printf 'server:\n  serverId: %s\n' "$uuid" > "$CNRS_STATE/host.data/config.yaml"
echo "$uuid" > "$CNRS_STATE/host.data/config.yaml.server-id"
echo '{"state":"provisioned","pid":1234,"expected":1,"features":[{"feature":"codenomad","ready":true}],"connections":1}' > "$CNRS_STATE/host.data/plugin-provision.json"
fail=0
check() {
  if "$@"; then echo "PASS $scenario"; else echo "FAIL $scenario"; fail=1; fi
}
export scenario reported_id
for scenario in control-id control-mismatch I1 I1-custom I1-quoted I1-single I1-stale I1-missing I1-terminal I1-terminal-mismatch I9 I9-meta; do
  unset CLI_CONFIG
  reported_id=$uuid
  if [[ $scenario == control-mismatch ]]; then reported_id=00000000-0000-0000-0000-000000000000; fi
  echo 0 > "$work/time"
  printf '{"serverId":"%s"}\n' "$uuid" > "$CNRS_STATE/host.json"
  if [[ $scenario == I1 ]]; then rm "$CNRS_STATE/host.json"; fi
  echo 'CNRS_SERVER_PASSWORD=fixture' > "$CNRS_CONFIG/codenomad-rs.env"
  if [[ $scenario == I1-* ]]; then
    if [[ $scenario == I1-terminal* ]]; then export CLI_CONFIG=profile
    else echo 'CLI_CONFIG=profile' >> "$CNRS_CONFIG/codenomad-rs.env"; fi
    mkdir -p "$CNRS_STATE/profile"
    custom=7e392a2d-0463-4ba4-b94a-655913c51632
    printf "server: {serverId: '%s'}\n" "$custom" > "$CNRS_STATE/profile/config.yaml"
    case $scenario in
      I1-custom|I1-terminal-mismatch) reported_id=$custom ;;
      I1-quoted|I1-single)
        reported_id=$custom
        mv "$CNRS_STATE/profile/config.yaml" "$CNRS_STATE/profile name.yml"
        if [[ $scenario == I1-quoted ]]; then echo 'CLI_CONFIG="profile name.yml"'
        else echo "CLI_CONFIG='profile name.yml'"; fi >> "$CNRS_CONFIG/codenomad-rs.env"
        ;;
    esac
    if [[ $scenario == I1-missing ]]; then rm "$CNRS_STATE/profile/config.yaml"; fi
  fi
  rc=0
  bash "$work/health.sh" 3 || rc=$?
  elapsed=$(cat "$work/time")
  echo "exit=$rc elapsed=$elapsed deadline=3"
  if [[ $scenario == I9* || $scenario == *-mismatch || $scenario == I1-stale || $scenario == I1-missing ]]; then check test "$rc:$((elapsed <= 3))" = 1:1
  else check test "$rc" = 0; fi
done
rm -rf "$CNRS_HOME/current"
cp "$work/health.sh" "$work/health.real.sh"
cat > "$work/health.sh" <<'STUB'
[[ $(cat "$HOME/active") == "$(cat "$CNRS_HOME/current")" ]] || exit 1
[[ $scenario == I4 || $scenario == control-current || $(cat "$HOME/active") == A ]]
STUB
for scenario in control-return control-current I4 I4-failed I4-prior I5-manual I5 old-tool; do
  echo A > "$work/active"
  echo A > "$CNRS_HOME/current"
  echo P > "$CNRS_HOME/previous"
  : > "$work/restarts"
  : > "$work/verified"
  rc=0
  if [[ $scenario == old-tool ]]; then
    mv "$CNRS_HOME/bin/cnrs-release" "$work/cnrs-release.real"
    printf '#!/bin/sh\necho "cnrs-release: usage: old" >&2\nexit 1\n' > "$CNRS_HOME/bin/cnrs-release"
    chmod +x "$CNRS_HOME/bin/cnrs-release"
    u_rc=0 r_rc=0 h_rc=0
    u_out=$(bash "$work/update.sh" B 2>&1) || u_rc=$?
    r_out=$(bash "$work/rollback.sh" 2>&1) || r_rc=$?
    h_out=$(bash "$work/health.real.sh" 1 2>&1) || h_rc=$?
    mv -f "$work/cnrs-release.real" "$CNRS_HOME/bin/cnrs-release"
    current=$(cat "$CNRS_HOME/current")
    previous=$(cat "$CNRS_HOME/previous" 2>/dev/null || true)
    active=$(cat "$work/active")
    msg_ok=0
    [[ $u_out == *--verifier* && $r_out == *--verifier* && $h_out == *--verifier* ]] && msg_ok=1
    echo "update=$u_rc rollback=$r_rc health=$h_rc msg_ok=$msg_ok current=$current previous=$previous active=$active starts=$(paste -sd, "$work/restarts")"
    check test "$u_rc:$r_rc:$h_rc:$msg_ok:$current:$previous:$active:$(cat "$work/restarts")" = 1:1:1:1:A:P:A:
    continue
  fi
  if [[ $scenario == I4-prior ]]; then echo P > "$CNRS_HOME/prior"; fi
  if [[ $scenario == I4* || $scenario == I5-manual || $scenario == control-current ]]; then
    echo B > "$CNRS_HOME/current"
    echo A > "$CNRS_HOME/previous"
    if [[ $scenario != I4* ]]; then echo B > "$work/active"; fi
  fi
  if [[ $scenario == I5-manual ]]; then bash "$work/rollback.sh" || rc=$?
  else bash "$work/update.sh" B || rc=$?; fi
  current=$(cat "$CNRS_HOME/current")
  previous=$(cat "$CNRS_HOME/previous" 2>/dev/null || true)
  active=$(cat "$work/active")
  echo "exit=$rc current=$current previous=$previous active=$active starts=$(paste -sd, "$work/restarts") verified=$(cat "$work/verified")"
  case $scenario in
    control-return|I4-prior) check test "$rc:$current:$previous:$active" = 2:A:P:A ;;
    control-current) check test "$rc:$previous:$(cat "$work/restarts")" = 0:A: ;;
    I4) check test "$rc:$current:$previous:$active" = 0:B:A:B ;;
    I4-failed) check test "$rc:$current:$previous:$active" = 2:A::A ;;
    I5*) check test "$rc:$current:$(grep -c '^A$' "$work/restarts"):$(cat "$work/verified")" = 1:B:0:staged ;;
  esac
done

# An already running systemd unit reads the environment file only on restart.
export XDG_CONFIG_HOME=$work/units
printf '#!/bin/sh\nexit 0\n' > "$CNRS_HOME/opencode/current/bin/opencode"
chmod +x "$CNRS_HOME/opencode/current/bin/opencode"
echo fixture > "$CNRS_CONFIG/release-trust"
echo OPENCODE_SERVER_PASSWORD=fixture > "$CNRS_CONFIG/opencode.env"
echo 'CLI_CONFIG=A.yml' >> "$CNRS_CONFIG/codenomad-rs.env"
echo 'grep -Fxq "$(cat "$HOME/live-profile")" "$CNRS_CONFIG/codenomad-rs.env"' > "$work/health.sh"
scenario=profile-install
bash "$work/install.sh" B
check grep -qx 'CLI_CONFIG=A.yml' "$work/live-profile"
# A logon loaded B, then the file was restored to the last confirmed profile A.
scenario=I8-logon
echo 'CLI_CONFIG=B.yml' > "$work/live-profile"
first=0 retry=0
bash "$work/install.sh" B || first=$?
bash "$work/install.sh" B || retry=$?
check test "$first:$retry:$(cat "$work/live-profile")" = '1:0:CLI_CONFIG=A.yml'
sed -i 's/^CLI_CONFIG=.*/CLI_CONFIG=B.yml/' "$CNRS_CONFIG/codenomad-rs.env"
scenario=profile-edit
bash "$work/install.sh" B
check grep -qx 'CLI_CONFIG=B.yml' "$work/live-profile"
scenario=profile-unchanged
restarts=$(wc -l < "$work/unit-restarts")
bash "$work/install.sh" B
check test "$(wc -l < "$work/unit-restarts")" -eq "$restarts"
scenario=upgrade-verifier
mkdir -p "$work/decoy" "$work/good" "$work/bad"
printf '#!/bin/sh\nexit 1\n' > "$work/decoy/cnrs-release"
cp "$work/decoy/cnrs-release" "$work/bad/cnrs-release"
cp "$CNRS_HOME/bin/cnrs-release" "$work/good/cnrs-release"
cp "$work/decoy/cnrs-release" "$CNRS_HOME/bin/cnrs-release"
chmod +x "$work/decoy/cnrs-release" "$work/bad/cnrs-release" "$work/good/cnrs-release" "$CNRS_HOME/bin/cnrs-release"
up_rc=0 bad_rc=0
(cd "$work/good" && PATH="$work/decoy:$PATH" bash "$work/install.sh" B --verifier cnrs-release) || up_rc=$?
(cd "$work/bad" && PATH="$work/good:$PATH" bash "$work/install.sh" B --verifier cnrs-release) 2>/dev/null || bad_rc=$?
check test "$up_rc:$bad_rc:$("$CNRS_HOME/bin/cnrs-release" identity --check 2>/dev/null)" = '0:1:identity'
exit "$fail"
