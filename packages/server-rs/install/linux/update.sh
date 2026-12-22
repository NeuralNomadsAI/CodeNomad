#!/usr/bin/env bash
# update.sh <release folder>
# Stages the release beside the others, keeps the running one as `previous`,
# switches `current`, restarts the backend (the OpenCode daemon keeps running)
# and rolls back automatically when the health check fails.
source "$(dirname "$0")/common.sh"
here=$(cd "$(dirname "$0")" && pwd)
[ $# -eq 1 ] || die "usage: update.sh <release>"
require_identity_tool
version=$(stage_release "$1")
running=$(linked_version current) || die "not installed: run install.sh"
previous=$(linked_version previous 2>/dev/null || true)
if [ "$running" = "$version" ]; then
  # current may have been published before the restart completed.
  if bash "$here/health.sh"; then rm -f "$CNRS_HOME/prior"; exit 0; fi
  running=$previous
  log "resuming update to $version"
else
  # Keep the older rollback pointer across either interrupted swap.
  if [ "$previous" != "$running" ]; then
    if [ -n "$previous" ]; then point prior "$previous"; else rm -f "$CNRS_HOME/prior"; fi
    point previous "$running"
  fi
  point current "$version"
  log "updating $running -> $version"
fi
if restart_and_check; then
  rm -f "$CNRS_HOME/prior"
  log "release $version healthy"
  exit 0
fi
log "release $version failed its health check: rolling back to $running"
journalctl --user -u "$RUST_UNIT" -n 20 --no-pager >&2 || true
# The failed release never becomes a rollback target.
verify_rollback "$running"
point current "$running"
if linked_version prior >/dev/null 2>&1; then mv -T "$CNRS_HOME/prior" "$CNRS_HOME/previous"
else rm -f "$CNRS_HOME/previous"; fi
restart_and_check || die "rollback to $running is unhealthy too"
log "rolled back to $running"
exit 2
