# Session drafts and undo recovery

Part of [SESSION_RECOVERY.md](SESSION_RECOVERY.md).

## Undo and redo on a message

Take user message `prompt` and reply `answer`
([revert_and_undo.rs](../packages/rune-app/src/chat/message_actions/tests/revert_and_undo.rs)).
Row Undo requires authoritative, settled history, an idle composer device and a
saved user row ([state.rs](../packages/rune-app/src/chat/message_actions/state.rs)).
Palette Undo and `/undo` require the latest window. They read
`GET .../session/:id` first, refusing if a confirmed boundary shifted or an
unconfirmed boundary sits outside loaded rows
([revert.rs](../packages/rune-app/src/chat/message_actions/revert.rs)).

When window decoding truncates `prompt` under the 8 MiB resident cap, it stores a
SHA-256 digest ([bounds.rs](../crates/codenomad-client/src/history/bounds.rs)).
`stage_prompt` fetches `GET .../message/prompt` and checks session, ID, role and
digest before staging
([session_ops.rs](../crates/codenomad-client/src/message_actions/session_ops.rs),
[long_prompt.rs](../packages/rune-app/src/chat/message_actions/menu/long_prompt.rs)).

Undo sends `POST .../revert/stage` for `prompt`; see
[busy-session revert recovery](SESSION_HISTORY_UI.md#busy-session-revert-recovery)
for the single retry on `SessionBusyError`. OpenCode handles the staged
revert. CodeNomad hides `prompt` and later rows,
revalidates the boundary and reloads history. Random IDs require broker sequence
order: admitted windows hide later appends and unverified pages require a
[resident boundary](../packages/rune-app/src/chat/message_actions/tests/boundaries.rs).

An undo can also be committed while disconnected, leaving the same staged
boundary. On reconnect, [message actions](../packages/rune-app/src/chat/message_actions/dispatch.rs)
read the boundary again and invalidate saved rows if it changed.
A visible older page needs a fresh read even when the boundary matches:
it receives no tail sync. If that read fails, keep the current
rows and position. The [reconnection cases](../packages/rune-app/src/launcher/session_switch_ux_tests/undone_place.rs)
cover a missed undo, a committed one and an unreadable older page.

[Row Undo](../packages/rune-app/src/chat/message_actions/dispatch.rs) can
replace a draft that still matches the one present at dispatch. The
[palette](../packages/rune-app/src/shell/command_palette/actions/session.rs)
and [`/undo`](../packages/rune-app/src/composer/slash_builtin.rs) check for
an empty composer before inserting the original text. Compare the draft
both before dispatch and when the reply arrives.

The banner uses the confirmed boundary for Redo. Palette Redo rereads the
session and checks that the current boundary matches the expected one.
`/redo` checks for a staged boundary. Clearing it sends `DELETE .../revert`.
Rune reloads history and [clears the prefilled draft](../packages/rune-app/src/composer/actions/mod.rs)
only while it still matches the saved prefill. In the
[late receipt fixture](../packages/rune-app/src/chat/message_actions/tests/revert_and_undo.rs),
new edits survive and an input scope change prevents the old result from
replacing the new conversation's draft.

If the palette's initial session read returns 503, Redo becomes unavailable.
The [recovery fixture](../packages/rune-app/src/chat/message_actions/tests/boundaries.rs)
delivers the latest page before or after a fresh session read. The page
can restore visible rows while Redo still waits for the boundary.
[`poll`](../packages/rune-app/src/chat/message_actions/dispatch.rs) keeps
the receiver on `Empty`: the sender can queue the result and close before
the next poll. A current response confirming the same boundary restores
Redo. Without another pending refresh, a stale reply triggers an immediate
reread and a failed current read schedules one after two seconds. Both
paths share the [same single retry](../packages/rune-app/src/chat/message_actions/state.rs)
per refresh.

## Draft recovery

### Trace a desktop draft through restart

Suppose two windows show the same conversation. In window A, replace `old.txt`
with `fresh.txt` and edit the message while a save is pending. In window B,
repair the restore preference or choose **Clear saved startup state**. Which copy
should A offer at the next launch?

Start with the [desktop profile](DESKTOP_DATA_PROFILES.md), connection and
window ID. Each window saves its own workspace snapshot. The profile shares
the restore policy. Within A, follow the project tab and session from
[`capture`](../packages/rune-app/src/workspace/state/drafts/capture.rs) to
[`snapshot_with_stashed`](../packages/rune-app/src/workspace/state/snapshot.rs).
Use the [prompt ID](PROMPT_DELIVERY.md) as well if a send was pending.

**First isolate the pending write.** The
[restart fixture](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs)
stages a snapshot with `old.txt`, creates its save future, then stages a second snapshot
with `fresh.txt` before polling the first save. Both writes use one window store.
The first returns `Ok(false)`. The fixture saves the second on exit, reopens the profile
and checks the newer text, attachment and `file_wrap` preference.

Three different values explain this ordering:

| Value | What to compare |
|---|---|
| Workspace `revision` | [`poll_save_ready`](../packages/rune-app/src/workspace/persistence/snapshot.rs) compares the saved revision with the current one. A superseded write leaves the new state eligible for saving. |
| Store `staged_seq` | [`stage_with_stashed`](../packages/rune-app/src/workspace/state/persistence_state.rs) can invalidate a pending save even at the same revision when a temporary tab is stashed. [`start_save_with`](../packages/rune-app/src/platform/storage/native/snapshots.rs) captures the sequence before the future runs. A [late success at the same revision](../packages/rune-app/src/workspace/persistence/tests.rs) must still match that sequence. |
| Profile generation | [Window policy](../packages/rune-app/src/platform/storage/native/windows.rs) determines whether a window can publish across a profile-wide clear. Compare the generation accepted by A with the current profile policy. |

**Then change the policy in B.** Follow the two `audit_host_final_policy_repair`
cases and `a_live_sibling_restarts_saving_only_after_accepting_the_new_profile_policy`
in the [window tests](../packages/rune-app/src/platform/storage/native/windows/tests.rs).
Repairing an unreadable preference to enabled in the same generation preserves
the saved snapshot. Clearing startup state changes the generation. A write
started in A before that clear fails in the sibling test. A must
[apply the new policy](../packages/rune-app/src/platform/storage/native/profile_policy.rs)
and retire the old startup files before publishing fresh state. The
[workspace mutation handler](../packages/rune-app/src/workspace/persistence/mutations.rs)
reloads preserved state after a repair, keeping writers idle until loading finishes.
Compare [turning restoration back on in one of two windows](SETTINGS_STATE_AND_DRAFTS.md#which-drafts-return-after-turning-restoration-back-on).

**If the text returns without a file**, inspect the
[attachment store](../packages/rune-app/src/platform/storage/native/draft_blobs.rs).
`save_snapshot_with` writes admitted payloads under `composer-draft-blobs/`
before the rename of `state.json` commits their references. Until that rename,
the previous snapshot still needs its files. If directory synchronization fails
after the rename, the writer keeps both sets unless a reread establishes that
the new metadata is absent.

On [desktop startup](../packages/rune-app/src/workspace/persistence/load.rs),
`hydrate_draft_snapshot` reads payloads within the [snapshot limits](../packages/rune-app/src/workspace/mod.rs)
and checks their digests. Follow the restored bundle into
[`bound_with_adopt_and_checkout`](../packages/rune-app/src/workspace/state/drafts/delivery.rs).
The [two-attachment fixture](../packages/rune-app/src/workspace/state/tests/draft_attachments.rs)
removes one payload or makes it oversized. The text and the other attachment
survive. `attachments_missing` blocks [ordinary Send](../packages/rune-app/src/composer/actions/send.rs)
so the incomplete draft cannot go out silently.

### Web attachment bytes

The `sessionStorage` snapshot is authoritative and
[`web_draft_blobs.js`](../packages/rune-app/src/platform/storage/web_draft_blobs.js)
keeps only the bytes it names, in IndexedDB under one holder per tab. A Web Lock
tells a reload, which keeps its holder, from a duplicated tab, which takes a new
one and copies what it reads. A tab deletes only its own blobs, after writing a
snapshot; holders not seen alive for seven days are swept at startup.
[The Web store](../packages/rune-app/src/platform/storage/web/draft_blobs.rs)
writes the blobs before the snapshot, except at exit and `pagehide`, where the
snapshot cannot wait. A refused blob write keeps saving text and shows the save
error. A database that fails to open is not reopened for a minute, so it delays
at most one save a minute. Test it with
[`draft-blobs-web.test.mjs`](../packages/rune-app/fixtures/draft-blobs-web.test.mjs).

### What is saved when a desktop window closes during a clear?

With **Restore previous state** enabled, choose **Clear saved startup state**,
edit `a.rs`, type a message, open another page in the Web preview, then
quit before the result arrives. Follow the
[shutdown callback](../packages/rune-app/src/lifecycle.rs) in order:

1. `lifecycle::close_previews` waits up to five seconds for a
   [local command](../packages/rune-app/src/settings/startup_state.rs).
   With no local command, it waits instead for a
   [profile change already being applied](../packages/rune-app/src/workspace/state/polling.rs).
   It applies the result, records which file and preview are open, then
   [releases the pages](../packages/rune-app/src/preview/session.rs).
   A successful clear keeps the history of pages that still have an owner,
   and the saved tab reopens its preview only if it was recorded as open.
   Both steps therefore come before the release.
2. [`workspace::finish`](../packages/rune-app/src/workspace/persistence/exit.rs)
   captures the drafts, then writes panel widths, preview history, file
   drafts and the workspace snapshot. The snapshot holds the unsent messages.
3. If the snapshot and file drafts are saved in full or need no write,
   and no oversized draft remains, the window releases its projects on
   the server. Otherwise the projects stay registered.

If the clear succeeds in time, the message, the edit and the visit all have
newer revisions than the clear and are written. Compare the outcome when
`Persistence::mutating` is still set:

| Data | Result on exit |
|---|---|
| Panel widths | Written; this writer has no `mutating` check. |
| Preview history | [`flush_preview_history`](../packages/rune-app/src/workspace/persistence/preview_history.rs) returns without writing. |
| File edits | [`flush_file_drafts`](../packages/rune-app/src/workspace/persistence/file_drafts.rs) reports a failure. A [recovery window](../packages/rune-app/src/files/document/recovery.rs) lists each edited file with a **Copy** button for its unsaved text. With no edited file, it shows only the save error. |
| Workspace and unsent messages | [`flush`](../packages/rune-app/src/workspace/persistence/snapshot.rs) refuses the snapshot. Text typed during the clear is missing from both the saved state and the recovery window. |

Trace a local command from `startup.pending` to `startup.flight` in
`poll_main`. A change from another window uses `resetting_profile`.
Inspect the receiver before the wait: both paths drop it on timeout.

### Another window starts the clear

Window A clears startup state while B stays open in the same profile. Distinguish
[closing B from quitting the app](../packages/rune-app/src/platform/storage/native/windows.rs).
Closing B while A remains open removes B from the restart list. Quitting
keeps the registered windows. Clear resets that list, so check when B
can publish its state and rejoin it.

| When B quits | What happens to its draft |
|---|---|
| Before B starts applying the change | The profile generation has changed. `publish_window` rejects a write under B's old generation. The [watcher](../packages/rune-app/src/platform/window_restore.rs) checks for quit before reading the policy. |
| While B applies the change | [`poll_profile_policy`](../packages/rune-app/src/workspace/persistence/mutations.rs) took B's workspace revision when it started. If the reset succeeds within the exit wait, a newer revision can be saved. An unchanged snapshot stays cleared. |
| After B applies the change | The same revision check applies. A successful write can register B again. |

In the [two-window fixture](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs),
quit before the next UI poll. The unedited case reopens only A. Editing
the message during the reset brings back B with the new text. Use
`lifecycle::close_previews` before `workspace::finish` to exercise the wait, as
in the [local clear](../packages/rune-app/src/settings/view/tests/palettes_startup.rs)
and [open preview](../packages/rune-app/src/workspace/state/surface_restore_tests.rs) tests.

### Transfer after session deletion

Two closed tabs hold independent drafts for `ses_fail_res`: `closed first`
and `closed second`. The tab that learns of the deletion has an empty
composer. Follow the [reservation fixture](../packages/rune-app/src/workspace/state/drafts/tests/confirmation.rs)
to see which draft appears first and where to find the other.

1. **Collect the drafts.** Within the same project,
   [`collect_closed_bundles_for_recovery`](../packages/rune-app/src/workspace/state/drafts/closed.rs)
   keeps text and attachments together. A later explicit clear drops earlier
   closed entries for that session. Independent edits take priority over
   restored copies, newest first within each group. The
   [cross-tab fixture](../packages/rune-app/src/workspace/state/tests/drafts/recovery.rs)
   shows how an undelivered copy in a sibling tab is removed while an
   independent edit survives closing and reopening both tabs.
2. **Reserve every destination.** [Recovery](../packages/rune-app/src/workspace/state/drafts/recovery.rs)
   can use `NO_SESSION_DRAFT_ID` once if the new-conversation slot is free
   across matching tabs. The fixture makes UUID allocation fail for the
   second slot. Both drafts stay under `ses_fail_res` in the closed tabs.
   The origin tab records `pending_deleted` and receives neither draft.
3. **Retry and adopt.** On successful retry, `poll_pending_deleted` clears
   the marker. `closed second` takes the free slot and `closed first` gets
   a recovery key. When a blank conversation needs a draft,
   [`adopt_recovered_draft`](../packages/rune-app/src/workspace/state/drafts/deletion.rs)
   takes the new-conversation draft if present, otherwise the queued draft
   with the smallest recovery key. It then promotes the next queued draft
   if the slot is available across tabs.

An active editor can defer transfer until leaving the conversation.
The [window queue](../packages/rune-app/src/workspace/state/drafts/deletion.rs)
keeps the originating project for draft recovery and the stream's server
for [preview pages](BROWSER_NATIVE_HOSTS.md#a-deletion-arrives-after-switching-servers).
When unselecting or switching conversations, or closing a tab and keeping
its drafts, Rune drains queued confirmations and captures the draft state
before processing deletion recovery. This keeps a confirmed prompt from
resurfacing as an unsent draft
(`packages/rune-app/src/workspace/state/lifecycle.rs`,
`packages/rune-app/src/workspace/state/drafts/delivery.rs`,
`packages/rune-app/src/workspace/state/tabs/close.rs`). If recovery cannot reserve a
destination for an unsent draft during tab close, Rune leaves the tab open
and keeps the deletion pending for retry
(`packages/rune-app/src/workspace/state/drafts/recovery.rs`).

An observed `session.deleted` event or a typed `NotFound` from an owned-session
probe authorizes transfer. The probe requires HTTP 404 with `_tag` set to
`SessionNotFoundError` and the exact `sessionID`; a generic 404 leaves the
draft associated with its session (`crates/codenomad-client/src/catalog/binding.rs`).
Reopening carries matching closed-occurrence deletion markers into the tab,
where they remain evidence for deferred recovery
(`packages/rune-app/src/workspace/state/lifecycle.rs`,
`packages/rune-app/src/workspace/state/drafts/recovery.rs`). Startup and
reopen probes require the same backend and current connection generation.
A current binding or presence evidence newer than the probe supersedes its
result (`packages/rune-app/src/workspace/state/drafts/probes.rs`). Partial
inventories, a verified move elsewhere and uncertain reads retain the
original association.

### Closing and reopening a project tab

If [Retry fails after a server restart](PROJECTS.md#retry-fails-but-reopening-the-folder-works),
compare two cases. [Switching tabs](../packages/rune-app/src/workspace/state/tests/tabs/binding_and_drafts.rs)
keeps the `alpha` and `beta` drafts in their own tabs. On [reopening a closed
project](../packages/rune-app/src/workspace/state/tests/drafts/delivery/closed_inheritance.rs),
the latest clear for `alpha` wins over its older text and `beta` recovers
`Beta`. A different installation, backend or folder excludes the old drafts.

A closed occurrence stashes its draft bundles in memory. Each window retains
up to 16 ordinary closed occurrences and evicts the oldest first. Pending
prompts or commands exempt an occurrence from this eviction rule
(`packages/rune-app/src/workspace/state/tabs/closed_archive.rs`). The snapshot saves a
standalone closed occurrence only if it has pending prompts or commands,
or if it is marked for prompt receipts and has a saved draft
(`packages/rune-app/src/workspace/mod.rs`,
`packages/rune-app/src/workspace/state/snapshot.rs`). Ordinary closed drafts
can enter the snapshot through an eligible matching tab. Snapshot persistence
caps prompt and command receipts at 24 combined, preferring the active
conversation, then other open conversations, and trimming older receipts
first within each priority. Trimming a receipt can leave its draft text in
the snapshot without the corresponding send or command hold
(`packages/rune-app/src/workspace/save_snapshot.rs`,
`packages/rune-app/src/workspace/save_snapshot/budget.rs`).

Opening in the same project can claim eligible bundles after loading its
own snapshot. An exact saved workspace ID establishes precedence for that
occurrence; folder-only fallback fills untouched slots. While delivery is
pending, snapshots preserve each distinct eligible claimed bundle once for
restart, reconciling pending copies across matching open and stashed tabs
(`packages/rune-app/src/workspace/state/drafts/delivery.rs`,
`packages/rune-app/src/workspace/state/snapshot.rs`). A failed or early close
returns undelivered bundles, and a delivered bundle follows the receiving
occurrence.

### When a temporary project closes

After [Discard](PROJECTS.md#temporary-projects), the tab can disappear before
the [server finishes deleting the project](ARCHITECTURE_BOUNDARIES.md#discarding-a-temporary-project).
[`stash_for_discard`](../packages/rune-app/src/workspace/state/temporary/lifecycle.rs)
sets the tab aside. If active, it yields to a neighbor or a blank tab.
[`snapshot_with_stashed`](../packages/rune-app/src/workspace/state/snapshot.rs)
includes the stashed tab in the exit snapshot.

If `workspace.stopped` arrives first,
[`detach_stopped_temporary`](../packages/rune-app/src/workspace/state/temporary/reconcile.rs)
takes `discarding` via `take_stopped`, so a late reply (including `500`) is
ignored. A stop marked deleted without folder retention purges drafts.
Otherwise the client keeps drafts. If file edits, device attachments,
oversized drafts or Form answers need the live tab, it clears the dead
binding and restores the tab.

If the HTTP reply wins, [`poll`](../packages/rune-app/src/shell/temporary/poll.rs)
checks the [structured error code](../crates/codenomad-client/src/temporary_workspaces.rs):

- **`204`:** purges drafts (`finish_discarded`).
- **`temporary_not_found` (`404` or registry `500`):** keeps sibling marks,
  skips another `DELETE`, and restores in-memory work after `clear_dead_binding`
  or detaches keeping drafts.
- **`temporary_not_temporary`:** clears marks and restores in-memory work or
  detaches keeping drafts and releasing the workspace.
- **Other failures:** `restore_stashed` reinserts the tab. It reactivates a
  previously active tab only if the neighbor is idle. A `401` requests
  sign-in. After an ordinary refusal of `onlyIfEmpty`, a still-temporary
  tab can offer **Keep / Discard / Cancel** if the neighbor is idle and the
  dialog can open. Otherwise the client reports the error.

Witnesses:
[discard_recovery_and_sync.rs](../packages/rune-app/src/shell/temporary/tests/discard_recovery_and_sync.rs),
[close_dialog_and_focus.rs](../packages/rune-app/src/shell/temporary/tests/close_dialog_and_focus.rs),
[temporary/tests.rs](../packages/rune-app/src/workspace/state/temporary/tests.rs).

### Unconfirmed sends

An unconfirmed prompt blocks further ordinary sends in that conversation.
Unconfirmed slash and shell receipts block matching commands in the same
conversation. These holds survive reopening in the same window; after
restart, only receipts retained in the snapshot restore their holds. Rune
restores the attempted draft only when the composer can accept it without
displacing newer edits.
Never replay an unconfirmed attempt. A late confirmation clears only an
unchanged draft owned by that attempt; an identical primary paste keeps
late-confirmation ownership (`packages/rune-app/src/composer/clipboard.rs`).
On reopening, an independent draft from another tab inherits only the send
hold, so the draft survives confirmation even if its text is identical
(`packages/rune-app/src/composer/command_receipts.rs`,
`packages/rune-app/src/composer/actions/reconcile.rs`,
`packages/rune-app/src/composer/actions/unconfirmed.rs`,
`packages/rune-app/src/workspace/state/drafts/delivery.rs`,
`packages/rune-app/src/workspace/state/drafts/receipts.rs`).

**Keep as draft** checks an ordinary prompt after the local POST settles
and any earlier check finishes. The [client](../crates/codenomad-client/src/prompt_recovery.rs)
verifies the connection and history fence. Only HTTP 404 with `MessageNotFoundError` for
the exact session and message permits a fresh activity read for the same
placement. A generic 404, a running session or an inconclusive read keeps
the hold. A found message awaits [normal confirmation](PROMPT_DELIVERY.md#which-evidence-settles-the-attempt).

On `MissingWhileIdle` with no POST pending, the
[composer](../packages/rune-app/src/composer/actions/recover_draft.rs)
releases the hold, removes the optimistic row and bookmark, captures state
and refocuses the draft. Check the conversation and queue before resending.
**The hold and the running phase have separate owners.** If `ObservedRunning`
arrived during the check, preserve that newer phase even as the hold clears.
Compare the running-observation test in the same file with
[reconnect confirmation](../packages/rune-app/src/chat/cross_lot_f01_tests/reconnect_single_action.rs).

Clearing a draft derived from a restored copy retires matching copies and
preserves independent sibling edits. The snapshot keeps a clear marker or
omits the matching copies directly when the marker would
exceed snapshot limits or a sibling has independent edits
(`packages/rune-app/src/workspace/state/drafts/capture.rs`,
`packages/rune-app/src/workspace/state/snapshot.rs`).

## Which project receives a recalled command?

[Draft recovery](#draft-recovery) restores a window's unsent drafts,
attachments and send holds. [Prompt history](../crates/codenomad-client/src/prompt_history.rs)
stores resolved text in `messageHistory` alongside `agentModelSelections`
at `/api/storage/instances/:directory`. Compare the backend and exact
session directory, including linked checkouts, when an entry appears in
one project's [recall list](PROMPT_DELIVERY.md#recalling-a-rejected-prompt).

Follow `/review changes` in
[persistence/tests.rs](../packages/rune-app/src/composer/recall/persistence/tests.rs).
At submission,
[`defer_until_receipt`](../packages/rune-app/src/composer/recall/persistence.rs)
captures the attempt ID, resolved text, project key and picker backend for
`/original`. Switching projects rebinds or clears the picker; when
[confirmation arrives](../packages/rune-app/src/composer/actions/reconcile.rs),
`settle_recall` consumes the receipt once and enqueues `Job::Append` for `/original`.

Now follow `draft_review_retry_keeps_history_written_by_another_window`
in the same fixture. Window A's `PUT` for `first` returns 503. Window B
saves `other` and changes the `build` model. When A submits `second`, a
fresh `GET` lets `PendingChanges::rebase` apply A's pending edits to B's
document. The resulting order is `second`, `first`, `other`, `old`, and
the model stays at B's choice.

Check the bounds if history is incomplete: up to 100 entries within a
1 MiB encoded document on write, 24 deferred receipts and 16 projects
with pending edits in `FailedWrites`.
