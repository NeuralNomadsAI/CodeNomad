# Session lifecycle recovery

Part of [SESSION_RECOVERY.md](SESSION_RECOVERY.md).

## Rebinding after a worktree move

Suppose window A moves a conversation while window B has a prompt queued
for it. Follow the [queued prompt fixture](../crates/codenomad-client/src/transport_tests/queued_prompt_lifecycle.rs):
the old transport rejects the queued command before sending its HTTP POST.
This path starts when the server routes `session.moved` to the old owner
([worktree placement](WORKTREE_SESSION_PLACEMENT.md)).

At SSE ingress, [shared.rs](../crates/codenomad-client/src/stream/hub/shared.rs)
advances the session location revision.
[subscriber.rs](../crates/codenomad-client/src/stream/hub/subscriber.rs) and
[sessions.rs](../crates/codenomad-client/src/stream/sessions.rs) ignore delayed
events matching `session_directory` with no foreign `workspaceID`. Any move away
revokes the placement signal, bumps `history_revision`, and keeps the terminal
frame across queue overflow.

[relay.rs](../crates/codenomad-client/src/stream/sessions/relay.rs) closes
placement before downstream sends, fencing reads and `send_admission`.
[native_events.rs](../crates/codenomad-client/src/recovery/transport/native_events.rs)
and [settle.rs](../crates/codenomad-client/src/recovery/transport/settle.rs)
close command admission, reject queued prompts and preparing shells without HTTP
dispatch, emit `WorkspaceEvent::SessionMoved` and stop the transport. Pre-open
and cold-sync placement changes take the same close path
([transport/mod.rs](../crates/codenomad-client/src/recovery/transport/mod.rs)).

In the app, [workspace.rs](../packages/rune-app/src/chat/events/workspace.rs)
clears the session snapshot, messages and queue, cancels attachment work and
suspends the reader. For the active conversation it sets `Phase::Reconnecting`
and arms `rebind_after_send`. Catalogue watchers drop stale badges and re-arm pending
hydration
([hints.rs](../packages/rune-app/src/workspace/state/idle_markers/hints.rs)).

Once sends, launcher jobs and permission writes settle,
[the launcher](../packages/rune-app/src/launcher/poll.rs) checks that the
same conversation is still active. [`choose_destination`](../packages/rune-app/src/launcher/sessions/select.rs)
rereads its placement through
[`bind_history_selection_with_revert`](../crates/codenomad-client/src/catalog/binding.rs).
On a successful [selection reply](../packages/rune-app/src/launcher/reply.rs),
[`bind_selected`](../packages/rune-app/src/launcher/sessions/bind.rs) resets
checkout-bound surfaces, starts a fresh transport and keeps the reading anchor.
The separate `retry_cold_selection` branch handles a placement change during
cold prefetch of a different conversation.

A 403 with `session_located_elsewhere` on the selected conversation also
settles a manual reload that got ahead of the event. [Retiring the reader](../packages/rune-app/src/launcher/sessions/lifecycle.rs)
keeps the [draft and attachments](SESSION_DRAFTS_RECOVERY.md#draft-recovery) with the original tab.
The [move destination](../crates/codenomad-client/src/stream/catalogue/activity.rs)
can identify an open tab by its exact folder or a known checkout before the
conversation appears in its list. A parent folder can contain a separate
repository. A second tab on the old folder can still list the departed
conversation. Check [the listed directory](../packages/rune-app/src/workspace/state/session_targets/authorize.rs)
against the move. When the old reader closes, its connection can need
verification again. Keep the destination hint in either delivery order;
the [destination tab](../packages/rune-app/src/workspace/state/idle_markers/poll/owned_dirs.rs)
can then refresh its worktrees on the verified connection.
[Open conversation](../packages/rune-app/src/launcher/projects.rs) uses the
[notification check](../packages/rune-app/src/workspace/state/notification.rs)
to verify that server, tab and conversation again. A newer navigation wins.
Without an open target, **Browse for a folder** uses the project computer's
folders. Compare [a reload and an announced move](../packages/rune-app/src/launcher/session_switch_ux_tests/record_after_rebind.rs).

Witnesses:
[filtering.rs](../crates/codenomad-client/src/stream/hub_tests/filtering.rs),
[overflow.rs](../crates/codenomad-client/src/stream/hub_tests/overflow.rs),
[placement.rs](../packages/rune-app/src/shell/worktree_dialogs/tests/placement.rs),
[preview_and_reading.rs](../packages/rune-app/src/git/tests/preview_and_reading.rs),
[owner_move_reconnect.rs](../packages/rune-app/src/workspace/state/idle_markers/tests/owner_move_reconnect.rs).

## Restoring a sidebar branch when its parent arrives late

Open `deep-child` before `root-page2` arrives. In the
[expansion fixture](../packages/rune-app/src/shell/session_actions/tests/dialogs_and_expansion.rs),
the first lookup leaves the parent closed. The
[next page](CACHE_REFRESH_CONVENTIONS.md#loading-older-sidebar-sessions)
adds the parent without changing `listing_epoch`. Why does expansion run again?

[`expand_ancestors_for_active`](../packages/rune-app/src/shell/session_actions/filters.rs)
tracks the target ID, session revision, root and linked list lengths and
child index version. A new revision can trigger another lookup even when
the list length stays constant. Once the path reaches a listed root,
refreshing that list alone leaves a manual collapse intact.

The same fixture starts another path at `child` under a provisional `parent`.
Collapse `parent`, switch projects and return after `root` appears in the
linked list. Only `root` opens. The lookup skips the previously known
part of the path.

For activity-driven expansion, compare the
[working child and restore cases](../packages/rune-app/src/shell/sidebar/tests/tree_and_archive.rs).
`expand_active_branches` can open a visible selected branch on a new child
status. Repeating the same status leaves a manual collapse intact.
[`poll`](../packages/rune-app/src/shell/session_actions/poll.rs) saves changes
to the [active tab's view](../packages/rune-app/src/workspace/state/persistence_state.rs).
Restoring saved expansion IDs can reopen a branch without a new activity event.

## Multi-window and write authority

See [client-state capture checkpoints](CACHE_REFRESH_CONVENTIONS.md#client-state-capture-checkpoints)
and [project occurrences](PROJECTS.md#project-occurrences) for debounce and
exit release baselines.

Desktop locks isolate window stores. A window that owns its lock can still
lose permission to publish under the shared profile policy.
[Compare revision, staged sequence and profile generation](SESSION_DRAFTS_RECOVERY.md#trace-a-desktop-draft-through-restart)
before treating a save as durable. The [policy watcher](../packages/rune-app/src/platform/window_restore.rs)
compares bytes because a clear can preserve size and timestamp. A frozen
startup mutation blocks exit flush. While a window applies the shared profile
policy, an incomplete clear or an error, such as a failed generation
acceptance, sets the gate to `RestoreMode::Unknown`, which blocks writes. A
reload rereads the preference and resumes the pending policy; until the
window accepts its generation, `publish_window` rejects the window's state files.

File drafts have an independent publication boundary:

- **Native:** the [writer](../packages/rune-app/src/platform/storage/native/file_drafts.rs)
  checks the deadline and gate on both sides of the publication claim before
  rename. An idle writer must drop the store before waking its caller so an
  [immediate reopen](../packages/rune-app/src/platform/storage/tests.rs) can
  acquire `state.lock`. Failed writes stay dirty until deliberate recovery;
  [exit](../packages/rune-app/src/workspace/persistence/exit.rs) offers unsaved text for copying.
- **Web:** a failed `sessionStorage` write keeps the record and staged
  bytes for `pagehide`. [Restore policy](../packages/rune-app/src/platform/storage/web.rs)
  retains staged open drafts across a confirmed disabled-to-enabled purge.

## When a session disappears from Back and Forward

Visit `a`, `b`, then `c` in one tab. In the
[`Visits` fixture](../packages/rune-app/src/workspace/visits.rs), `b` becomes
unavailable. **Back** from `c` skips to `a`. **Forward** can still reach
`c` until the user opens `d` from `a`, replacing the forward history.

If a visit disappears after a sidebar refresh, trace the evidence:

1. In the [listing fixture](../packages/rune-app/src/launcher/tests/listing_and_visits.rs),
   a partial page containing only `b` keeps `a` reachable. Even the last
   page can omit a session that moved across the cursor.
   [`check_omitted_visits`](../packages/rune-app/src/launcher/sessions/listing.rs)
   checks previously listed visits missing from the new inventory. A child
   visited only by direct navigation can lack that listing history.
2. The [client](../crates/codenomad-client/src/catalog/binding.rs) allows
   one second per lookup. A 404 with `SessionNotFoundError` and the matching
   session ID proves deletion. A 403 with `session_located_elsewhere`
   identifies a move. A timeout or generic 404 leaves the visit intact.
3. `Visits::poll_checks` ignores an absence if the session was verified at
   or after the check started. Both accepted outcomes retire the visit.
   Only deletion sends the ID from [launcher polling](../packages/rune-app/src/launcher/poll.rs)
   to [draft recovery](SESSION_DRAFTS_RECOVERY.md#transfer-after-session-deletion).

## Blank-session cleanup

Automatic cleanup and confirmed **Scrub Sessions** share
`POST /api/workspaces/:id/session-cleanup/:sessionId`. Rune protects local
drafts, attachments and pending generation. A held slash or shell command
receipt or a pending conversation rebind also protects the session
(`packages/rune-app/src/workspace/state/cleanup.rs`). Capturing a newly
protected draft aborts that session's pending cleanup preflight. Rune
waits for the outcome of an already dispatched delete
(`packages/rune-app/src/workspace/state/drafts/capture.rs`).
The server verifies exact placement and a
worktree deletion permit. It excludes favorites, archived sessions, forks,
schedule carriers and staged reverts, and requires complete empty child and
message pages, an empty candidate Form queue and inbox, and inactive native
execution. The permission read must match the candidate's directory. A
permission row blocks cleanup if its `sessionID` matches the candidate or
is missing or non-string. Permissions with another string ID can remain
queued. The final message and favorite checks precede removal
(`packages/rune-app/src/workspace/state/blank_cleanup/`,
`packages/rune-app/src/shell/blank_cleanup/`,
`packages/server-rs/src/sessions/cleanup.rs`).

The backend reserves a session across workspace occurrences and checks
addressed proxy mutations against that reservation. A proxy write acquires
the session's cleanup guard before dispatch, so cleanup skips a session
with an admitted write. The guard stays held while the native response
drains, up to 60 seconds after the observer detaches
(`packages/server-rs/src/opencode_proxy/prepare.rs`,
`packages/server-rs/src/opencode_proxy/proxy_write.rs`).

Favorites in every stored scope protect the favorited sessions and their
recorded ancestors. Adding a
favorite holds cleanup mutation guards for the target and each ancestor
through the saved write. An unreadable or changing protection store fails
closed; the backend verifies the state-file identity, length and timestamps
around the read (`packages/server-rs/src/sessions/favorites.rs`).
Client disconnect cancels preflight; after dispatch the reservation outlives
the observer. The native delete has a 60-second response deadline. HTTP
200 or 204 confirms deletion; every other result, including an explicit
upstream error or timeout, is uncertain unless absence was already observed.
While the backend runs, its in-memory hold blocks further cleanup and
addressed mutations until exact native absence or a deletion event proves
settlement. A backend restart clears the hold; settling deletion still
requires native evidence. The native delete
accepts the session ID, so other native clients can still write between proof
and removal.
Keep explicit row deletion on its own confirmed mutation path.
See [busy-session revert recovery](SESSION_HISTORY_UI.md#busy-session-revert-recovery)
for staged undo.

After `deleted: true`, [automatic cleanup](../packages/rune-app/src/workspace/state/blank_cleanup/poll.rs)
and [Scrub Sessions](../packages/rune-app/src/shell/blank_cleanup/mod.rs) use
the [same tab selection](../packages/rune-app/src/workspace/state/cleanup.rs).
Bound tabs need the server URL and either the original connection or the
same known server identity. A confirmed result survives a lapse in
attestation; an identity mismatch blocks it. Unbound tabs use the
[launcher's saved host](../packages/rune-app/src/workspace/state/strip.rs).
In the [sweep fixture](../packages/rune-app/src/workspace/state/blank_cleanup/sweep_tests.rs),
`peer` and `renewed` lose `ses_blank`. A different server and a separate
connection with only the URL in common keep their rows, activity markers
and visit history. Check [which pages close](BROWSER_NATIVE_HOSTS.md#which-pages-a-deleted-conversation-closes)
separately.

### Cleanup stops before the first POST

Compare the activity requests. The [sidebar](SESSION_RECOVERY.md#the-last-activity-page-is-empty-but-working-remains)
can use a partial page. Both cleanup paths call
[`verify_blank_session_cancellable`](../crates/codenomad-client/src/blank_session_cleanup.rs),
which requests `/api/session/active` without pagination alongside the
inbox and child checks. An [unresolved session elsewhere in the list](WORKTREE_SESSION_PLACEMENT.md#an-active-session-lookup-failed)
can make that request return 502.

In `parallel_preflight_propagates_unavailable_even_when_sibling_is_non_empty`,
the inbox contains `queued-1` and the activity read returns 503. A queued
prompt alone would exclude that candidate. The outage stops the
[automatic sweep](../packages/rune-app/src/workspace/state/blank_cleanup/poll.rs).
[Scrub Sessions](../packages/rune-app/src/shell/blank_cleanup/mod.rs) drops
waiting candidates and pending deletes, and keeps tracking deletes already
in flight. A 401 takes priority for authentication recovery. Compare the
[deleted candidate](../packages/rune-app/src/shell/blank_cleanup/tests/errors_and_outages.rs):
a 404 identifying `ses_gone` with `SessionNotFoundError` lets the sweep
continue to `ses_blank_2`.

If a cleanup POST reached the [server](../packages/server-rs/src/sessions/cleanup.rs),
look for its own direct native activity read. It checks the candidate ID
again before the final message read.

### Selecting a session during cleanup

Start with the [Scrub Sessions fixture](../packages/rune-app/src/shell/blank_cleanup/tests/confirm_and_sweep.rs).
Of six sessions, only two reach the cleanup POST. The active session, the
one with a draft and the schedule carrier need no request. The message read
rules out `ses_non_empty`.

Now select a candidate. The [launcher](../packages/rune-app/src/launcher/sessions/select.rs)
checks manual and automatic cleanup. Compare the two sessions in the
[automatic sweep fixture](../packages/rune-app/src/workspace/state/blank_cleanup/sweep_tests.rs):

| Selection timing | Outcome |
|---|---|
| `ses_preflight` is waiting for its message page. | [`abort_for_session`](../packages/rune-app/src/shell/blank_cleanup/mod.rs) cancels verification. The session remains listed and sends no cleanup POST. |
| `ses_dispatch` already has a cleanup POST in flight. | Selection is blocked. The client keeps the request and removes the session after `deleted: true`. |

That POST starts a second set of checks on the server. When investigating
a missing reply, distinguish it from the native DELETE in
[`settle_delete`](../packages/server-rs/src/sessions/cleanup.rs). For example,
a native 202 without observed deletion leaves the backend uncertain. The
cleanup caller can receive 503 while the backend still blocks addressed
proxy writes for that session.

## When a bulk session deletion stops midway

Select several conversations in sidebar search and confirm deletion.
[`confirm_delete`](../packages/rune-app/src/shell/session_actions/actions.rs)
cancels if the search is no longer confirmed or a selected ID has left
the visible results. It orders candidates by known depth, deepest first,
and skips disabled rows and those without a cached directory.

The client processes the remaining IDs serially. For each one,
[`delete_matching_session`](../crates/codenomad-client/src/session_actions.rs)
reads the session again and checks its ID, directory, title and archive
state before issuing a separate DELETE. A rename detected here stops the
batch before that DELETE. Earlier deletions stand.

Compare the [partial results](../packages/rune-app/src/shell/session_actions/tests/bulk_delete.rs)
in [`poll`](../packages/rune-app/src/shell/session_actions/poll.rs):

- `ses_1` succeeds while `ses_2` is pending. The client removes the first
  row and defers the catalogue refresh. When `ses_2` fails, the client
  invalidates the search and schedules the refresh.
- A failed item followed by an aborted one counts as one failure. An
  authorization failure requests sign-in. Aborted items lose their
  pending markers without adding errors.

If the active session belongs to a deleted subtree, the
[parent deletion fixture](../packages/rune-app/src/shell/session_actions/tests/deletion.rs)
shows why the client skips `ses_deleting` and selects `ses_survivor`.
The fallback uses the displayed order captured before removing favorites.
Each member of the subtree retains the deletion's server when the client
checks [which preview to close](BROWSER_NATIVE_HOSTS.md#a-deletion-arrives-after-switching-servers).
The same file checks that a confirmed deletion can
[recover an unsent draft](SESSION_DRAFTS_RECOVERY.md#transfer-after-session-deletion) without waiting
for a deletion event.
