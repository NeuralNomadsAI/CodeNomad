#!/usr/bin/env bash
# rollback.sh: swap `current` and `previous`, restart the backend, check health.
source "$(dirname "$0")/common.sh"
require_identity_tool
running=$(linked_version current) || die "not installed"
target=$(linked_version previous) || die "no previous release to roll back to"
verify_rollback "$target"
point current "$target"
point previous "$running"
log "rolling back $running -> $target"
restart_and_check
