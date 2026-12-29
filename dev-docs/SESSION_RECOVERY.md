# Authoritative session recovery

## Contract

Rune reconciles catalogue metadata, current native activity and pending
requests separately. `crates/codenomad-client/src/catalog/inventory.rs`
projects an explicit interrupted outcome when active, retrying and
pending-request facts permit. The idle boundary comes from native
`time.idle` and defaults to zero when absent. Interruption requires native
outcome or event evidence.

`packages/rune-app/src/workspace/state/idle_markers/` combines live events
and bounded activity/ancestry reads. An active snapshot can clear a working
marker by omission only when complete; newer activity events take precedence.
Pending requests keep their own coverage and override stale interruption
attention. Closing a subproject tab before parent inventory completes defers
its request with verified placement, directory and attested server identity
until the parent proves ownership, dropping entries settled meanwhile
(`reconcile/deferred.rs`, `authority.rs`; tests `tests/subproject_requests.rs`,
`crates/codenomad-client/src/agent_api/tests/control_tests.rs`). Reconnect
revalidates native state through read-only recovery: after a stream drop, the
reader reconciles both authoritative history order and inbox state on the new
SSE connection without duplicating silently delivered prompts
(`crates/codenomad-client/src/inbox_tests/reconciliation.rs`).

During sync, [the streaming reader](STREAMING.md#reconstruct-the-overlap)
matches live fragments against the text of unfinished replies. For a
reply missing its beginning, check the [native tail read](STREAMING.md#returning-to-latest-during-a-reply).
On close or auth expiry,
`recovery/transport/settle.rs` closes command admission before drain, waits for
admitted shell receipts and keeps current-epoch inbox evidence
(`recovery/transport/tests.rs`).

## Why does Send wait after a model selection?

An agent or model change can arrive while a local selection is in flight.
The [transport](../crates/codenomad-client/src/recovery/transport/native_events.rs)
routes both `session.agent.selected` and `session.model.selected` to
`AgentLane::Session`. The [lane test](../crates/codenomad-client/src/recovery/transport/tests.rs)
checks both names. [Chat](../packages/rune-app/src/chat/events/dispatch.rs)
requests a session read with `refresh_session(false)`. If a read or action
is already running, [the controls](../packages/rune-app/src/agent/poll.rs)
coalesce requests into one follow-up read.

Follow `previous` and `next` in the
[selection test](../packages/rune-app/src/agent/tests/session_models.rs):

1. **Rejected selection.** A session event arrives while the model change
   is pending. The rejection leaves `previous` selected and clears `model_pick`.
   The follow-up read confirms `previous`. During that read the
   [model selector stays locked](../packages/rune-app/src/agent/mod.rs),
   but the rejected pick has already released its hold on Send. The recent
   models list stays empty.
2. **Accepted selection, newer activity.** The session becomes idle and
   the model generation advances to 1. The generation 0 action reply still
   says running. [`apply_session`](../packages/rune-app/src/agent/session.rs)
   preserves the newer idle observation. Send waits for the generation 1
   read, which confirms `next` and idle. Only then does
   [the composer](../packages/rune-app/src/composer/recall/persistence.rs)
   add `fixture/next` to recent models.

## Display acknowledgement

In the [restart fixture](../packages/rune-app/src/shell/sidebar/tests/status_badges.rs),
`ses_aborted` shows Interrupted at `time.idle = 900`. Dismiss the badge
and restore the saved tab. The same interruption stays hidden at `900`.
At `1200` the badge returns. [`clear_session_badge`](../packages/rune-app/src/workspace/state/idle_markers/api.rs)
clears the in-memory marker and advances the tab's `seenInterruptions`
entry for that session when the catalogue has a newer native boundary.

For Idle, compare two ways to view a conversation:

- **View the child.** [`viewed_in`](../packages/rune-app/src/workspace/state/idle_markers/api.rs)
  checks window focus, pending selection, interruptions and covering previews.
  When the child is in view, [polling](../packages/rune-app/src/workspace/state/idle_markers/poll.rs)
  clears its Idle marker on the active tab and other tracking tabs on the
  same attested server. [Notification polling](../packages/rune-app/src/shell/notifications.rs)
  marks matching history entries read.
- **View the root.** In the [timer fixture](../packages/rune-app/src/workspace/state/idle_markers/tests/markers_and_reconcile.rs),
  `ses_child` finishes at 10 seconds. With **Keep subagent idle markers**
  enabled, viewing the root leaves the child's marker visible even at
  30 seconds. With it disabled the marker expires at 15 seconds, or
  [`mark_viewed`](../packages/rune-app/src/workspace/state/idle_markers/hydration.rs)
  clears it sooner when the known root is viewed.

To clear a collapsed branch explicitly, use
[Mark as read](UI_SHELL.md#marking-a-session-tree-as-read).

These markers drive display only; native activity, pending requests and send
admission keep their own authority.

## A finished conversation still shows Working

First identify the session that still looks busy. The
[workspace poll](../packages/rune-app/src/workspace/state/polling.rs)
processes a hidden tab's cached conversation before updating activity
markers.

### Which server can update a hidden tab?

Keep tab A selected. Read B's [accessible status description](../crates/rune-theme-codenomad/src/tabs/item.rs)
**before returning to B**. A Working tab can include a
[compacting session](../packages/rune-app/src/workspace/state/idle_markers/tracker/observe.rs).
Check the session's [sidebar badge](../packages/rune-app/src/shell/sidebar/badges.rs)
for Compacting. For a shield, check
[pending permissions and forms](../packages/rune-app/src/workspace/state/idle_markers/tracker/scope.rs):
the [tab strip](../packages/rune-app/src/workspace/state/strip.rs) gives
requests in B's scope priority over Working.

If both tabs share the [same saved connection](../packages/rune-app/src/launcher/saved_server/tests.rs),
the launcher keeps its catalogue watch. [Switching servers](../packages/rune-app/src/launcher/saved_server/selection.rs)
starts a new watch once A is connected. [`BackgroundWatches`](../packages/rune-app/src/workspace/state/background_watches.rs)
groups the remaining workspace tabs by [live connection](../crates/codenomad-client/src/backend.rs).
Each group shares one watch on its existing `Http.sse_hub()`. Closing the
last tab on B's connection drops its watch.

If several tabs stop updating together, check `BackgroundWatches::sync`.
It clears all background watches if the launcher has no connection or
requires sign-in on a direct connection to the host. A sign-in request
on a relayed connection lets other servers keep their watches. On desktop
with a saved server selected, [host recovery](../packages/rune-app/src/settings/poll.rs)
can run separately. An expired background watch waits for a fresh connection.

**B stays Working after a child finishes.** In the [two-server test](../packages/rune-app/src/workspace/state/idle_markers/tests/background_watches.rs),
B shows `ses_parent`. Wait for B's watch to read active sessions, then
finish `ses_child`. Follow [`apply_hints_for_source`](../packages/rune-app/src/workspace/state/idle_markers/hints.rs)
through [`entry_matches_source`](../packages/rune-app/src/workspace/state/idle_markers/authority.rs).
The child's Working marker clears and B changes from Working to Idle while
A stays selected. Check the [parent's own marker](#tab-and-sidebar-activity-markers)
separately.

**B's main conversation finishes silently.** An activity refresh can clear
a Working marker. A completion alert also requires a verified event. If
you are working in A, check [window focus and System routing](SETTINGS.md#when-a-notification-waits-for-settings)
first. The [remote notification test](../packages/rune-app/src/shell/notifications/tests.rs)
leaves the home tab selected and the window unfocused. Once the `Studio`
watch connects, the fixture sends `session.execution.succeeded` with ID
`done-bg`. Expect one recorded System notification containing `Studio`
and `Remote Task`, with the remote tab as its click target.

The [background queue](../packages/rune-app/src/shell/notifications/background.rs)
reads from the launcher and background watches. A pending check belongs to
one watch ID and generation. Trace the [workspace on the source server](../packages/rune-app/src/workspace/state/notification.rs)
through `workspace_notification_for`, then check the [root session and idle evidence](architecture.md#checking-a-question-or-completion-before-notifying).
The queue checks for a [previous System claim](SETTINGS.md#why-do-two-tabs-produce-one-system-notification)
before starting the read and again before using its result.

**Only A has a watch.** For a bound hidden tab, [`entry_workspace_attention`](../packages/rune-app/src/workspace/state/observation.rs)
checks B's own connection. The [test](../packages/rune-app/src/shell/notifications/tests.rs)
passes both values of `workspace_attention` to the [cached conversation](../packages/rune-app/src/chat/events/workspace.rs).
With `false`, confirming idle queues `SessionDone` for `done-unwatched`.
With `true`, `watched-skip` leaves the local queue empty.

### The hidden tab's own conversation

The [cached tab fixture](../packages/rune-app/src/workspace/state/observation.rs)
queues ten text deltas for `m_bg`, then `Event::Done`. Keep the tab hidden
and compare two frames:

1. `poll_cached` gives each cached conversation a budget of eight events.
   The first frame consumes eight deltas and leaves the conversation
   streaming. [`drain_chat`](../packages/rune-app/src/chat/events/drain.rs)
   returns `!drained` because the loop reached its limit before observing
   an empty queue. [`HiddenChatPoll`](../packages/rune-app/src/chat/events/mod.rs)
   carries that result as `has_more`. If any cached conversation sets it,
   `poll_cached` requests another frame with `wake_after(Duration::ZERO)`.
2. The next frame consumes the remaining two deltas and
   [handles `Done`](../packages/rune-app/src/chat/events/dispatch.rs),
   setting `Phase::Ready`. The fixture checks that
   [`Cache::is_session_working`](../packages/rune-app/src/workspace/cache.rs)
   returns false and no wake remains pending. An online agent that is
   still running can keep this flag true even in `Ready`.

### Tab and sidebar activity markers

For a hidden workspace tab, [`observe_bound_tab`](../packages/rune-app/src/workspace/state/idle_markers/hints.rs)
compares the flag with the previous observation for the same bound session.
Only a change from true to false calls `observe_idle` here. The
[tab strip](../packages/rune-app/src/workspace/state/strip.rs) filters out
the cache's `Working` status and checks activity markers in the tab's
scope through `fallback_status`. If the flag is false and the badge
persists, check which session still has a working marker.

The [parked tab fixture](../packages/rune-app/src/workspace/state/idle_markers/tests/edge_cases.rs)
shows the reverse: a complete empty active snapshot clears `ses_parked`
while its cache still says `Streaming`. Polling that unchanged cache
again leaves the marker clear, even after a reconnect reset.

Check whether the sidebar requested `/api/session/active` after the last
change of observer. In the [replacement test](../packages/rune-app/src/workspace/state/idle_markers/tests/owner_move_reconnect.rs),
`ses_parent` and `ses_child` finish between two catalogue observers. A
background subscriber keeps the shared event stream open. Both observers
reach generation 1, but their [watch IDs](../crates/codenomad-client/src/stream/catalogue/watch.rs)
differ. The second observer triggers a fresh read. Its empty result clears
both Working badges.

If the observer stayed in place, check for `ActivityOverflow`. The
[catalogue test](../crates/codenomad-client/src/stream/catalogue/tests.rs)
shows how `invalidate_all` produces this signal. The
[workspace](../packages/rune-app/src/workspace/state/idle_markers/hints.rs)
requests fresh activity after an overflow, a new watch ID or a new generation.

### The last activity page is empty but Working remains

Check the [watch ID and generation](../packages/rune-app/src/workspace/state/idle_markers/poll/active.rs)
first. A result from the previous watch loses authority even if the
generation matches. For the current watch, trace the **whole read** from
`/api/session/active?paginated=1` through each `after` request.

| What the client received | What to expect |
|---|---|
| Page one lists `ses_head`; `after=cur_tail` returns 503, then `ses_tail`. | The [workspace fixture](../packages/rune-app/src/workspace/state/idle_markers/tests/hydration.rs) reads the head once and the tail twice. Both show Working. The completed read clears `ses_stale`. |
| A page reports `incomplete: true`, then a clean last page arrives. | The [client](../crates/codenomad-client/src/catalog/active.rs) keeps the IDs and remembers `had_unresolved`. A missing `paginated: true` or an empty cursor string also leaves [only the listed IDs confirmed](../crates/codenomad-client/src/catalog_tests/session_pages_and_active.rs). |
| An intermediate result exceeds the workspace's tracking limit; the final page is empty. | [`merge_active_continuation`](../packages/rune-app/src/workspace/state/idle_markers/poll/active.rs) carries the gap across calls. In the [overflow case](../packages/rune-app/src/workspace/state/idle_markers/tests/edge_cases.rs), `ses_omitted_live` stays Working and another read is due. |

If a resumed call fails on its first page, a transient error keeps the
cursor for bounded retries. [HTTP 400 with `after`](../crates/codenomad-client/src/catalog_tests/regressions.rs)
discards it and the workspace restarts from the beginning after backoff.
Check the [server's placement checks](WORKTREE_SESSION_PLACEMENT.md#what-does-an-activity-cursor-cover)
when the cursor succeeds but the result stays incomplete.

Continuations retain the first observation time. In the
[marker test](../packages/rune-app/src/workspace/state/idle_markers/tests/hydration.rs),
a partial list containing only `ses_compact` keeps `ses_worker` marked
Working. The same list marked complete clears that flag if
[`apply_active_snapshot`](../packages/rune-app/src/workspace/state/idle_markers/hydration.rs)
finds no newer activity for `ses_worker`. Pending questions and permissions
have their [own coverage rules](#pending-request-recovery-after-reconnect).

## Pending-request recovery after reconnect

Suppose two global Forms were open before a disconnect. Another client
answered the one in `/wt/a`. On reconnect the first scan covers `/wt/a`
but fails to read `/wt/b`. For the server route, batching and fallback rules, see
[pending recovery](NATIVE_INTERRUPTION_UX.md#pending-recovery).

Both [live conversations](../packages/rune-app/src/chat/events/connection.rs)
and [tabs without a live agent](../packages/rune-app/src/workspace/state/idle_markers/hydration.rs)
refresh pending state. For each missing request, check
[`covers_owner`](../crates/codenomad-client/src/agent_api/types.rs) against
[`scanned_global_directories`](../crates/codenomad-client/src/agent_api/forms.rs).
Attempting a directory and covering it are separate outcomes.

| Directory | Evidence | Effect |
|---|---|---|
| `/wt/a` | A successful read omits the Form | [Retire the Form and draft](../packages/rune-app/src/agent/forms_sync/apply.rs). Keep [newer badge events](../packages/rune-app/src/workspace/state/idle_markers/reconcile/coverage.rs). |
| `/wt/b` | No verified coverage | Preserve the draft even off screen. Continue [bounded follow-up reads](../packages/rune-app/src/agent/forms_sync.rs). |

Check the [split fixture](../crates/codenomad-client/src/agent_api/tests/pending_split_tests.rs)
before interpreting a batch error: individual reads can still cover every
worktree. Compare the [client merge](../crates/codenomad-client/src/agent_api/tests/forms_reconcile_tests.rs)
with the [visible Forms](../packages/rune-app/src/agent/tests/global_forms_scan.rs)
and [tab markers](../packages/rune-app/src/workspace/state/idle_markers/reconcile/tests.rs).

## What stays on screen when the local server is killed or replaced?

The same server, folder and conversation bound again keep their fields: focus,
caret, menus, pickers, search panels, the commit message, the file editor,
Settings, pending questions and Direct replies.
[`renew_scope_if_moved`](../packages/rune-app/src/screen.rs) and
[`Backend::same_server` and `same_conversation`](../crates/codenomad-client/src/backend.rs)
tell this apart from opening something else. A restarted local server listens on
another port, so compare server identities, never addresses. A field's `TextEdit`
is edited in place: replacing the object drops its focus. A
[real reattachment](../packages/rune-app/src/launcher/session_switch_ux_tests/reattach_fields.rs)
checks each field.

A [passage selected in the conversation](../packages/rune-app/src/launcher/session_switch_ux_tests/reattach_selection.rs)
stays too, and its commands read it when picked: an undone or deleted message is
never copied. While the conversation is changing, Rune can omit undrawn lines
of a long diff. For a truncated selection, the [context menu](../packages/rune-app/src/chat/selection.rs)
uses the text captured when it opened only if all messages visible then still
appear together in the same order. The touch bar skips the action.
With a turn undone, the transcript is
hidden until the undo point is read again, which drops the selection.

On the sign-in screen Direct closes. Replies being written stay in memory under
their server's identity and return with that server only, never through an
untrusted connection. Unsent preference edits follow a new address only on the
window's own server: elsewhere two addresses may share an identity.

Whatever holds a folder ID, a base or a connection takes the new one. A rename or
delete dialog stays through the outage and keeps only which server and folder it
was opened on. [Its destination](../packages/rune-app/src/shell/session_actions/actions.rs)
is worked out on confirmation: while the server is away or gone, the folder is being
reopened or the conversations of a bulk deletion are not read again, it shows an
error and sends nothing. A cleanup confirmation closes, its plan being bound to the
former connection.

What came from the former connection dies with it: requests in flight, their
answers and their busy states. A kept agent list shows under its own folder only and
nothing is chosen from it before it is read again. A kept permission or question is
[answered only once read again](../packages/rune-app/src/agent/reauthentication_tests.rs),
in the dock and in Direct. A failed send gives the keyboard back only to a
message field which had it, on the same screen, and never on touch.

## Why can a queued prompt stay visible with its actions disabled?

After an inbox read fails, [the queue](../packages/rune-app/src/chat/queue.rs)
keeps its rows and marks them stale. The user can still
[copy text](../packages/rune-app/src/chat/queue/tests/actions_and_navigation.rs).
Changing delivery, editing or removing a prompt requires a current queue.

The [queue tests](../packages/rune-app/src/chat/queue/tests/gestures_and_attachments.rs)
separate two clocks. A newer event advances the [inbox revision](../crates/codenomad-client/src/inbox.rs).
Only a current authoritative empty list can clear stale rows and the error.
A successful **Steer now** also advances the local `mutation_epoch`.
[Reject a snapshot from before that change](../packages/rune-app/src/chat/queue/sync.rs)
even at the current revision, or the prompt reverts to **Queue**.

### What if the conversation was hidden?

In the [cancellation test](../packages/rune-app/src/chat/queue/tests/reconciliation.rs),
`InboxDelta::Removed` identifies a prompt whose HTTP reply was lost.
The [event handler](../packages/rune-app/src/chat/events/content.rs)
settles the matching attempt and drops its optimistic row before checking
visibility. The hidden tab keeps its suspended queue. If the event was
already waiting when the tab [suspended](../packages/rune-app/src/chat/reader/lifecycle.rs),
[`settle_discarded_inbox`](../packages/rune-app/src/chat/reader/sync.rs)
uses the captured ID to release the same hold on Send.

An empty inbox on return can also mean the prompt reached history. In the
[bookmark test](../packages/rune-app/src/chat/queue/tests/sync_and_bookmarks.rs),
the inbox empties before the history page arrives. While `resume_pending`
is set, [`reconcile_queued_bookmark`](../packages/rune-app/src/chat/reader/reconcile.rs)
leaves the bookmark on `q-commit`. The incoming page contains a user
message with that ID, so the reader keeps its place.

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
keeps the [draft and attachments](#draft-recovery) with the original tab.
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
[Compare revision, staged sequence and profile generation](#trace-a-desktop-draft-through-restart)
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
   to [draft recovery](#transfer-after-session-deletion).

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
See [busy-session revert recovery](SESSION_HISTORY_NAVIGATION.md#busy-session-revert-recovery)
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
and visit history. Check [which pages close](BROWSER_AUTOMATION.md#which-pages-a-deleted-conversation-closes)
separately.

### Cleanup stops before the first POST

Compare the activity requests. The [sidebar](#the-last-activity-page-is-empty-but-working-remains)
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
checks [which preview to close](BROWSER_AUTOMATION.md#a-deletion-arrives-after-switching-servers).
The same file checks that a confirmed deletion can
[recover an unsent draft](#transfer-after-session-deletion) without waiting
for a deletion event.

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
[busy-session revert recovery](SESSION_HISTORY_NAVIGATION.md#busy-session-revert-recovery)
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
Compare [turning restoration back on in one of two windows](SETTINGS.md#which-drafts-return-after-turning-restoration-back-on).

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
for [preview pages](BROWSER_AUTOMATION.md#a-deletion-arrives-after-switching-servers).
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
the [server finishes deleting the project](architecture.md#discarding-a-temporary-project).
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
