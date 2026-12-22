#!/usr/bin/env bash
# health.sh [timeout seconds, default 45]
# The running service must be the binary of releases/<current>, answer an
# authenticated /api/meta with the persisted serverId and report its bundled
# plugins provisioned by this very process. Prints one JSON line; exit 1 otherwise.
source "$(dirname "$0")/common.sh"
if ! has_identity_tool; then
  jq -cn --arg reason "installed cnrs-release lacks identity support: rerun install.sh ... --verifier <cnrs-release>" \
    --arg version "$(linked_version current || echo none)" '{healthy:false,$version,$reason}'
  exit 1
fi
deadline=$(( $(date +%s) + ${1:-45} ))
port=$(conf PORT)
password=$(sed -n 's/^CNRS_SERVER_PASSWORD=//p' "$CNRS_CONFIG/codenomad-rs.env")
expected=$(readlink -f "$CNRS_HOME/current")/codenomad-rs
jar=$(mktemp); trap 'rm -f "$jar"' EXIT
request() {
  local remaining=$((deadline - $(date +%s)))
  (( remaining > 0 )) || return 1
  curl -fsS --max-time "$remaining" "$@"
}
reason=starting
while [ "$(date +%s)" -lt "$deadline" ]; do
  if [ "$reason" != starting ]; then
    sleep 1
    [ "$(date +%s)" -lt "$deadline" ] || break
  fi
  pid=$(systemctl --user show -p MainPID --value "$RUST_UNIT")
  [ "${pid:-0}" != 0 ] || { reason="service not running"; continue; }
  exe=$(readlink "/proc/$pid/exe" 2>/dev/null || true)
  [ "$exe" = "$expected" ] || { reason="running binary is not the current release"; continue; }
  jq -cn --arg username codenomad --arg password "$password" '{$username,$password}' |
    request -o /dev/null -c "$jar" -H 'content-type: application/json' --data @- \
      "http://127.0.0.1:$port/api/auth/login" 2>/dev/null || { reason="login refused"; continue; }
  meta=$(request -b "$jar" "http://127.0.0.1:$port/api/meta" 2>/dev/null) || { reason="meta unavailable"; continue; }
  [ "$(jq -r .serverVersion <<<"$meta")" = "$(cat "$CNRS_HOME/current/VERSION")" ] || { reason="serverVersion differs from the current release VERSION"; continue; }
  server=$(jq -r .serverId <<<"$meta")
  identity=$("$VERIFIER" identity "$CNRS_STATE" "$CNRS_CONFIG/codenomad-rs.env" systemd 2>/dev/null) &&
    [ -n "$identity" ] && [ "$server" = "$identity" ] || { reason="serverId missing or differs from configuration"; continue; }
  status=$CNRS_STATE/host.data/plugin-provision.json
  [ -f "$status" ] && jq -e --argjson pid "$pid" '.state=="provisioned" and .pid==$pid and (.features|length)==.expected' "$status" >/dev/null \
    || { reason="bundled plugins not provisioned"; continue; }
  jq -cn --arg version "$(linked_version current)" --arg serverVersion "$(jq -r .serverVersion <<<"$meta")" --arg serverId "$server" --argjson pid "$pid" \
    --argjson plugins "$(jq -c '[.features[]|{feature,sha256,provider,ready}]' "$status")" --argjson connections "$(jq .connections "$status")" \
    --arg remoteUrl "$(jq -r '.remoteUrl // ""' <<<"$meta")" --arg tlsFingerprint "$(jq -r '.tlsFingerprint // ""' <<<"$meta")" \
    '{healthy:true,$version,$serverVersion,$serverId,$pid,$remoteUrl,$tlsFingerprint,$connections,$plugins}'
  exit 0
done
jq -cn --arg reason "$reason" --arg version "$(linked_version current || echo none)" '{healthy:false,$version,$reason}'
exit 1
