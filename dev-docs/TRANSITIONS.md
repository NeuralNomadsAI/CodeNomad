# Debugging state transitions

Find the last user action, then identify the state that authorized it. For a late result, compare the server, checkout, session, window, operation ID and revision as applicable at both request and publication. Switching from A to B and back to A can produce the same visible address with a different owner.

Start with the closest case below. Each row links to a developer guide and a regression fixture. Reproduce the triggering order and the opposite order, count external effects, then check what the user can do after reloading. Keep the fixture link current when splitting a module. See [quality investigations](QUALITY.md) for measurements and [test conventions](TEST_CONVENTIONS.md) for drivers.

## Editing and navigation

| Where to start | Change while an operation is pending | Expected result and regression case |
|---|---|---|
| [Composer](DESKTOP_SPEECH.md#where-a-late-dictation-result-goes) | With a file attached, start dictation, edit the draft and switch from A to B and back. | A retains the edits and attachment. The late transcript is discarded. Compare [cold switching](../packages/rune-app/src/chat/cross_lot_f01_tests/composer_switch.rs) with [editing in place](../packages/rune-app/src/composer/gesture_tests.rs). |
| [Reading position](SESSION_HISTORY_NAVIGATION.md#a-search-result-moves-after-a-filter-change) | Change the filter after centering a search hit. Cancel the jump with and without a manual scroll before cancellation. | Cancellation preserves the measured position only while the jump still owns it. [Passage tests](../packages/rune-app/src/chat/reading/passage_tests.rs) |
| [Git work item links](PANEL_EXTENSIONS.md#opening-a-work-item-in-a-worktree) | Recreate a linked branch and keep another branch at the same commit. | The recreated branch is omitted from the list and conflicts on lookup. The other link survives. [Branch listing](../packages/server-rs/src/git/p95_tests/commit_and_amend.rs) |
| [Launcher updates](TAURI_UPDATER.md#a-desktop-update-is-visible-but-installation-is-unavailable) | Check for updates with no backend, then with an offline saved server selected. | Both can show an offer. Only the first case can confirm installation from that check. [Offline selection](../packages/rune-app/src/launcher/desktop_updates/tests.rs) |
| [Settings](SETTINGS.md#when-a-sidecar-disappears-after-delete) | Lose the deletion receipt, then compare a partial SideCar list with a complete one showing the same tools. | Only the complete read can confirm absence. [SideCar readback](../packages/rune-app/src/settings/sidecars/tests/audit.rs) and [tab closure](../packages/rune-app/src/workspace/state/tests/tabs/sidecar.rs) |

## Background work and ownership

| Where to start | Race to reproduce | Expected result and regression case |
|---|---|---|
| [Shared client](STREAMING.md#execution-ended-but-the-last-message-is-incomplete) | End execution with text still pending or while the user is reading older history. | Check the final text and tool status when the reader reaches the live end. [Late results](../crates/codenomad-client/src/recovery/tail_catchup_tests/regressions.rs) |
| [Desktop plugin readiness](OPENCODE_COMPATIBILITY.md#history-works-in-one-checkout-but-fails-in-another) | Replace a request or acknowledgement while a previous writer cleans up. | Cleanup only removes files belonging to that writer. [Ownership collisions](../packages/opencode-plugins/src/opencode/desktop-plugin-readiness-ownership.test.ts) |
| [Missions](MISSIONS_NATIVE_CONTRACTS.md#git-trigger-racing-with-a-manual-pass-or-rule-edit) | Start a manual pass during a branch read, or replace the rule before the read returns. | The manual pass leaves the event pending. A superseded rule cannot run its command or advance the replacement's checkpoint. [Schedule races](../packages/opencode-plugins/src/missions-v3/events-schedule.test.ts) |
| [Desktop profiles](DESKTOP_DATA_PROFILES.md#deleting-a-profile-while-another-launch-opens-it) | Request deletion while another process opens the profile. | Check which process acquired the window lock first. Recheck availability after close. [Selection and presence](../packages/rune-app/src/platform/data_profiles/selection/tests.rs) |
| [Workspace search](SESSION_HISTORY_QUERIES.md#workspace-search-publication-and-continuations) | Move a session while ranking results, or exhaust the scan budget during setup. | Revalidate placement before publishing. A continuation must make progress or require a restart. [Ranked publication](../packages/opencode-plugins/src/opencode/session-pruning/history-ranked.test.ts) |
| [Event relay](CACHE_REFRESH_CONVENTIONS.md#event-relay-ordering-and-recovery) | Close a workspace while an older delivery is queued and one workspace remains. | The fast path respects pending work. Check ordering, missing events and duplicate actions. [Concurrent delivery](../packages/server-rs/src/events/bridge/tests/lanes_load.rs) |

## Controls and verification

| Where to start | Boundary | Expected result and regression case |
|---|---|---|
| [Shared controls](RUNE.md#deletion-dialog-actions-with-a-long-title) | Open a deletion dialog with a long session title. | Both actions remain reachable. Check the actual controls with keyboard and pointer. [Dialog actions](../crates/rune-theme-codenomad/src/shell/dialogs.rs) |
| [Native fixtures](NATIVE_FIXTURES.md#when-a-fixture-child-exits-zero-with-malformed-jsonl) | A child exits successfully but writes malformed JSONL after completion. | Reject the receipt. For an early exit, inspect the last recorded stage. [Runner diagnostics](../scripts/native-fixture-diagnostics.test.mjs) |

## Follow a result across layers

- **An attachment disappears after switching tabs.** [Trace the first thumbnail reads](RUNE.md#when-attachment-names-appear-before-their-thumbnails), then [expire one connection](RUNE.md#which-tabs-lose-access-when-a-connection-expires) while another tab is active. Compare the attachment logs in the [two-server fixture](../packages/rune-app/src/chat/media/binding_tests/connections.rs).
- **A prompt may have arrived.** [Trace the attempted message ID](PROMPT_DELIVERY.md) through the command channel, proxy, HTTP response and native history. Compare the two arrival orders before deciding whether the user can send again.
- **A draft changes during a save.** [Trace a desktop draft through restart](SESSION_RECOVERY.md#trace-a-desktop-draft-through-restart). First supersede a save in one window, then compare preference repair and an explicit clear in a second window.
- **A calendar write succeeds but the page order expires.** [Trace the continuation requests](MISSIONS.md#a-calendar-write-succeeds-but-the-page-order-expires) for 50 and 51 calendars. Count the mutation once across all attempts.
- **Git status reaches the entry limit.** [Compare 8,192 entries with 8,193](FILES_PANEL.md#when-git-status-reaches-the-entry-limit). Both responses can contain 8,192 rows. Follow the truncation header to the pending discard confirmation.
- **Only some selected paths moved.** [Trace a bulk Git action](CACHE_REFRESH_CONVENTIONS.md#a-bulk-git-action-spans-several-requests). Count the acknowledged HTTP requests, then compare the refreshed index with the selection before retrying.
- **An account refresh partly fails.** [Trace both accounts](PROVIDER_ACCOUNTS.md#when-an-account-refresh-partly-fails) through the display cache and quota checks before the next prompt.
