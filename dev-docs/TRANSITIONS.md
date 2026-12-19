# Debugging state transitions

Find the last user action, then identify the state that authorized it. For a late result, compare the server, checkout, session, window, operation ID and revision as applicable at both request and publication. Switching from A to B and back to A can produce the same visible address with a different owner.

Start with the closest case below. Each row links to a developer guide and a regression fixture. Reproduce the triggering order and the opposite order, count external effects, then check what the user can do after reloading. Keep the fixture link current when splitting a module. See [quality investigations](QUALITY.md) for measurements and [test conventions](TEST_CONVENTIONS.md) for drivers.

## Editing and navigation

| Where to start | Change while an operation is pending | Expected result and regression case |
|---|---|---|
| [Composer](RUNE.md) | Start dictation, edit the draft, attach a file and switch sessions twice. | The original draft retains the edits and attachment. The late transcript is discarded. [Cold switch and recall](../packages/rune-app/src/chat/cross_lot_f01_tests/composer_switch.rs) |
| [Reading position](SESSION_HISTORY_NAVIGATION.md) | Cancel a search jump after centering a result, then scroll manually. | The centered passage survives cancellation; manual scrolling takes priority over deferred restoration. [Passage tests](../packages/rune-app/src/chat/reading/passage_tests.rs) |
| [Git work item links](PANEL_EXTENSIONS.md) | Recreate a linked branch and keep another branch at the same commit. | The work item follows branch provenance. The unrelated recreation is excluded. [Branch listing](../packages/server-rs/src/git/p95_tests/commit_and_amend.rs) |
| [Launcher updates](TAURI_UPDATER.md#agent-conventions) | Check for updates with no local backend, then with an offline saved server selected. | Both can show an offer. Only the local case can confirm installation from that check. [Offline selection](../packages/rune-app/src/launcher/desktop_updates/tests.rs) |
| [Settings](SETTINGS.md) | Return a partial SideCar list after a deletion request. | Missing entries remain unconfirmed; preserve valid tools and open tabs. [SideCar readback](../packages/rune-app/src/settings/sidecars/tests/audit.rs) |

## Background work and ownership

| Where to start | Race to reproduce | Expected result and regression case |
|---|---|---|
| [Shared client](SESSION_RECOVERY.md) | Evict text, receive an execution end, then catch up with the live tail. | The final history settles even when a cached part is missing. [Late tail](../crates/codenomad-client/src/recovery/tail_catchup_tests/regressions.rs) |
| [Desktop plugin readiness](OPENCODE_COMPATIBILITY.md#agent-conventions) | Replace a request or acknowledgement while a previous writer cleans up. | Cleanup only removes files belonging to that writer. [Ownership collisions](../packages/opencode-plugins/src/opencode/desktop-plugin-readiness-ownership.test.ts) |
| [Missions](MISSIONS_NATIVE_CONTRACTS.md#critical-transition-diagnostics) | Start a manual pass during a branch read, or replace the rule before the read returns. | The manual pass leaves the event pending. A superseded rule cannot run its command or advance the replacement's checkpoint. [Schedule races](../packages/opencode-plugins/src/missions-v3/events-schedule.test.ts) |
| [Desktop profiles](DESKTOP_DATA_PROFILES.md) | Request deletion between profile selection and window registration. | The opening window already owns the profile. Recheck availability when it closes. [Selection and presence](../packages/rune-app/src/platform/data_profiles/selection/tests.rs) |
| [Workspace search](SESSION_HISTORY_QUERIES.md) | Move a session while ranking results, or exhaust the scan budget during setup. | Revalidate placement before publishing. A continuation must make progress or require a restart. [Ranked publication](../packages/opencode-plugins/src/opencode/session-pruning/history-ranked.test.ts) |
| [Event relay](OPENCODE_COMPATIBILITY.md) | Close a workspace while an older delivery is queued and one workspace remains. | The fast path respects pending work. Check ordering, missing events and duplicate actions. [Concurrent delivery](../packages/server-rs/src/events/bridge/tests/lanes_load.rs) |

## Controls and verification

| Where to start | Boundary | Expected result and regression case |
|---|---|---|
| [Shared controls](RUNE.md) | Open a deletion dialog with a long session title. | Both actions remain reachable. Check the actual controls with keyboard and pointer. [Dialog actions](../crates/rune-theme-codenomad/src/shell/dialogs.rs) |
| [Native fixtures](NATIVE_FIXTURES.md) | A runner exits successfully but writes malformed JSONL after completion. | Reject the receipt, keep the failing stage and preserve blocked states. [Runner diagnostics](../scripts/native-fixture-diagnostics.test.mjs) |

## Follow a result across layers

- **A prompt may have arrived.** A [pre-dispatch refusal](SESSION_ENVIRONMENT.md) permits draft recovery. If the connection drops after admission, reconcile the original message ID first. Count sends in the [reconnect fixture](../packages/rune-app/src/chat/cross_lot_f01_tests/reconnect_single_action.rs). For manual release of an uncertain send, follow [Keep as draft](../packages/rune-app/src/composer/actions/reconcile_tests.rs).
- **Two windows save the same project.** Compare an ordinary repair with an explicit clear. Follow [draft recovery](SESSION_RECOVERY.md) through the [second window and restart](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs). A stale writer must preserve newer drafts and respect a clear.
- **A calendar write succeeds but the page order expires.** Compare 50 and 51 calendars on the [direct and saved-server routes](../packages/server-rs/src/previews/backend/limits_tests.rs). The [client pagination fixture](../crates/codenomad-client/src/missions/calendars/pagination_tests.rs) checks that only the read restarts. Count the mutation once across all attempts.
- **Git status reaches the entry limit.** The same [relay fixture](../packages/server-rs/src/previews/backend/limits_tests.rs) compares 8,192 entries with 8,193. Both responses may contain 8,192 rows. Follow `x-codenomad-git-status-truncated` into the [Git action tests](../packages/rune-app/src/git/amend_tests.rs): check that a pending destructive action is blocked, then that a fresh complete inventory restores eligibility.
- **An account refresh partly fails.** Follow the successful account through the [display cache](../packages/server-rs/src/provider_usage/freshness_tests.rs) and the failed account through [quota reconciliation](../packages/server-rs/src/provider_usage/quota_join/reconciliation.rs). Check [eligibility for the next prompt](PROVIDER_ACCOUNTS.md) separately from the value still visible in Settings.
