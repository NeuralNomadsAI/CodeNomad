# Debugging state transitions

Start with the decision that went wrong. A window owns the current edit or
reading position, the server verifies scope, and the system performing a
write supplies the evidence that it took effect. These can change independently.
Use the [architecture map](architecture.md) to locate each owner.

| Symptom | First question |
|---|---|
| A result overwrote newer work | [Does the result still belong here?](#does-the-result-still-belong-here) |
| A row vanished or a control stayed enabled | [What did the read cover?](#what-did-the-read-cover) |
| A retry duplicated an effect or stayed blocked | [What actually committed?](#what-actually-committed) |
| An event disappeared during a handoff | [Who can finish the operation?](#who-can-finish-the-operation) |
| A check passed but the user is stuck | [What did the user reach?](#what-did-the-user-reach) |

Change one fact while the operation is pending. Run the reverse order too.
Compare the effect at its owner, the state visible after recovery and the
next action available to the user. Count writes separately from reads.

## Does the result still belong here?

Compare the target **and** the operation that captured it. A switch from A
to B and back can restore the same path or text under a new owner. A result
can release its own busy state even when it has lost permission to edit.

| Decision | Counterexample to reproduce |
|---|---|
| [Composer: insert dictated text](DESKTOP_SPEECH.md#where-a-late-dictation-result-goes) | [Switch away and back](../packages/rune-app/src/chat/cross_lot_f01_tests/composer_switch.rs) or [edit in place](../packages/rune-app/src/composer/gesture_tests.rs). Keep the newer draft and attachment when the transcript arrives. |
| [Navigation: center a search hit](SESSION_HISTORY_NAVIGATION.md#a-search-result-moves-after-a-filter-change) | Cancel after a filter change, then repeat with a manual scroll. The [reading position](../packages/rune-app/src/chat/reading/passage_tests.rs) belongs to the last gesture. |
| [Files and Git: offer a linked branch](PANEL_EXTENSIONS.md#opening-a-work-item-in-a-worktree) | Recreate one of [two branches at the same commit](../packages/server-rs/src/git/p95_tests/commit_and_amend.rs). Only the surviving link remains valid. |
| [History search: publish a ranked page](SESSION_HISTORY_QUERIES.md#workspace-search-publication-and-continuations) | Move a session while ranking. [Recheck placement](../packages/opencode-plugins/src/opencode/session-pruning/history-ranked.test.ts) before publishing. A continuation must advance or require a restart. |

For a connection change, distinguish [the tab displaying an attachment](RUNE.md#when-attachment-names-appear-before-their-thumbnails)
from [the connection granting access](RUNE.md#which-tabs-lose-access-when-a-connection-expires).
The [two-server fixture](../packages/rune-app/src/chat/media/binding_tests/connections.rs)
expires one connection while the other tab is active.

## What did the read cover?

A partial result can establish presence. To act on absence, identify the
exact owner covered by a successful read and check for newer events. Compare
the [display snapshot and the read that authorizes the action](CACHE_REFRESH_CONVENTIONS.md#common-rules).

| Decision | Counterexample to reproduce |
|---|---|
| [Settings: confirm a SideCar deletion](SETTINGS.md#when-a-sidecar-disappears-after-delete) | Lose the receipt. The same tools can appear in [partial and complete lists](../packages/rune-app/src/settings/sidecars/tests/audit.rs). Only complete coverage confirms absence and permits [closing the tab](../packages/rune-app/src/workspace/state/tests/tabs/sidecar.rs). |
| [Shared client: settle the transcript](STREAMING.md#execution-ended-but-the-last-message-is-incomplete) | End execution with text still pending or while the user is reading older history. Check [final text and tool state](../crates/codenomad-client/src/recovery/tail_catchup_tests/regressions.rs) at the live end. |
| [Sidebar: clear Working](SESSION_RECOVERY.md#the-last-activity-page-is-empty-but-working-remains) | Compare a successful retry of page two with a [move behind the cursor](WORKTREE_SESSION_PLACEMENT.md#what-does-an-activity-cursor-cover). Only the successful retry completes the read in these examples. |
| [Launcher: install an offered update](TAURI_UPDATER.md#a-desktop-update-is-visible-but-installation-is-unavailable) | Compare no selected backend with an [offline saved server](../packages/rune-app/src/launcher/desktop_updates/tests.rs). Both can display the offer. Only the former permits confirmation from that check. |

Across a relay, compare the **same body with different coverage**.
[Git status at its limit](FILES_PANEL.md#when-git-status-reaches-the-entry-limit)
can show identical rows while a truncation header revokes a pending action.
For [account refresh](PROVIDER_ACCOUNTS.md#when-an-account-refresh-partly-fails),
compare the failing account, a healthy sibling and the next send separately.

## What actually committed?

Separate a known refusal, a confirmed effect and a missing receipt. Keep the
attempt identity until the owner settles it. The next safe action depends
on the operation:

| Operation | After a lost or partial response |
|---|---|
| [Ordinary prompt](PROMPT_DELIVERY.md#which-evidence-settles-the-attempt) | Look for the attempted ID in native history or the inbox. [Keep as draft](SESSION_RECOVERY.md#unconfirmed-sends) can release the hold after verified absence and idle activity. It never resends. |
| [Direct reply](DIRECT_CHANNEL.md#did-the-reply-reach-the-session) | Retry with the same client ID. The server checks the recorded native message before deciding whether another POST is safe. |
| [File save](RUNE.md#settling-a-file-save-after-put) | Compare disk bytes with the submitted snapshot. Preserve later edits even when the submitted version reached disk. |
| [Calendar change](MISSIONS.md#a-calendar-write-succeeds-but-the-page-order-expires) | An expired page order can restart the inventory read. Count one mutation across the pages. |
| [Bulk Git action](CACHE_REFRESH_CONVENTIONS.md#a-bulk-git-action-spans-several-requests) or [session deletion](SESSION_RECOVERY.md#when-a-bulk-session-deletion-stops-midway) | Record acknowledged items, the failing request and untouched work separately. Recheck the remaining targets before retrying. |

## Who can finish the operation?

Trace which participant claimed the work, which one can observe the effect
and which one may release the claim. Reverse the order of handoff and cleanup.

| Decision | Counterexample to reproduce |
|---|---|
| [Plugin readiness: remove a receipt](OPENCODE_COMPATIBILITY.md#history-works-in-one-checkout-but-fails-in-another) | [Replace a file during cleanup](../packages/opencode-plugins/src/opencode/desktop-plugin-readiness-ownership.test.ts). The departing writer may remove only its own files. |
| [Missions: advance a schedule](MISSIONS_NATIVE_CONTRACTS.md#git-trigger-racing-with-a-manual-pass-or-rule-edit) | During a [branch read](../packages/opencode-plugins/src/missions-v3/events-schedule.test.ts), a manual pass leaves the event pending. A superseded rule loses both dispatch and checkpoint authority. |
| [Desktop: delete a profile](DESKTOP_DATA_PROFILES.md#deleting-a-profile-while-another-launch-opens-it) | Race deletion with window creation. Check [lock ownership](../packages/rune-app/src/platform/data_profiles/selection/tests.rs) before the window appears and again after close. |
| [Server: deliver queued events](CACHE_REFRESH_CONVENTIONS.md#event-relay-ordering-and-recovery) | Close a workspace with a delivery queued. The remaining workspace must still respect [earlier deliveries](../packages/server-rs/src/events/bridge/tests/lanes_load.rs). Check order and duplicates. |

For [multi-window drafts](SESSION_RECOVERY.md#trace-a-desktop-draft-through-restart),
compare repair within a generation with an explicit clear that invalidates
older writers. For [Mission recovery](MISSIONS_NATIVE_CONTRACTS.md#critical-transition-diagnostics),
distinguish a stored report, native execution and the parent link.

## What did the user reach?

- **Shared controls.** Use a [long deletion title](RUNE.md#deletion-dialog-actions-with-a-long-title).
  Check which [action](../crates/rune-theme-codenomad/src/shell/dialogs.rs)
  receives the click, where keyboard focus lands and whether the same action
  is visible. Cancel before any destructive effect.
- **Tooling and release checks.** A child can exit successfully with
  [malformed output](NATIVE_FIXTURES.md#when-a-fixture-child-exits-zero-with-malformed-jsonl).
  Check the [receipt and last completed stage](../scripts/native-fixture-diagnostics.test.mjs)
  before trusting the result.

Choose a [measurement](QUALITY.md#choose-a-measurement) or an existing
[test method](TEST_CONVENTIONS.md) that reaches the disputed decision.
