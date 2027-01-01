# Authoritative session recovery

| Guide | Contents |
| --- | --- |
| [SESSION_LIFECYCLE_RECOVERY.md](SESSION_LIFECYCLE_RECOVERY.md) | Worktree move rebinding, late sidebar parents, multi-window write authority, Back/Forward, blank cleanup, and bulk deletion |
| [SESSION_DRAFTS_RECOVERY.md](SESSION_DRAFTS_RECOVERY.md) | Message undo/redo, draft recovery across tabs/restarts, and recalled command project ownership |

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
you are working in A, check [window focus and System routing](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#when-a-notification-waits-for-settings)
first. The [remote notification test](../packages/rune-app/src/shell/notifications/tests.rs)
leaves the home tab selected and the window unfocused. Once the `Studio`
watch connects, the fixture sends `session.execution.succeeded` with ID
`done-bg`. Expect one recorded System notification containing `Studio`
and `Remote Task`, with the remote tab as its click target.

The [background queue](../packages/rune-app/src/shell/notifications/background.rs)
reads from the launcher and background watches. A pending check belongs to
one watch ID and generation. Trace the [workspace on the source server](../packages/rune-app/src/workspace/state/notification.rs)
through `workspace_notification_for`, then check the [root session and idle evidence](ARCHITECTURE_BOUNDARIES.md#checking-a-question-or-completion-before-notifying).
The queue checks for a [previous System claim](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#why-do-two-tabs-produce-one-system-notification)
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
[pending recovery](NATIVE_INTERRUPTION_PERMISSIONS.md#pending-recovery).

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
