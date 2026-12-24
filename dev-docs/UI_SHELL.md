# Application shell

## Selecting a session from the sidebar

Click B while reading A, then click A again. If B is still loading and A
remains active, the second click can cancel the switch. If B has already
opened, returning to A starts a new selection. The two paths can finish
on the same conversation with different requests in flight.

1. **Record the destination.** A row click in
   [`rows.rs`](../packages/rune-app/src/shell/sidebar/rows.rs) checks
   [`can_select_session`](../packages/rune-app/src/launcher/mod.rs) (allowing
   a switch to supersede an in-flight selection) and calls
   [`choose`](../packages/rune-app/src/launcher/sessions/select.rs). Unless
   [`active_rebinding_failed`](../packages/rune-app/src/launcher/sessions/lifecycle.rs)
   holds an active reconnect, `choose` advances `navigation_ticket` via
   [`supersede_navigation`](../packages/rune-app/src/shell/notifications.rs).
2. **Keep active or launch a switch.** `decide_choose_action` drops stale
   explicit tickets (`IgnoreStaleTicket`). Returning to the active session
   in chat with a phase other than `Failed` takes `KeepActive`:
   [`cancel_pending_selection_for_active`](../packages/rune-app/src/launcher/selection.rs)
   aborts an in-flight switch with no bind request. Selecting another session
   takes `StartSelection`: `choose_from_inner` cancels any prior `PendingSelection`,
   allocates a monotonic `occurrence` (`next_selection_occurrence`), stores
   `(occurrence, ticket, connection_generation)` and runs
   [`bind_history_selection_with_revert`](../crates/codenomad-client/src/catalog/binding.rs).
3. **Admit the reply.** [`poll`](../packages/rune-app/src/launcher/poll.rs) checks
   `Reply::Selected(occurrence, ..)` via `PendingSelection::decide`. Mismatched
   `occurrence` or `ticket` (or no pending selection) yields
   `SelectionAdmit::Superseded`. Even a reply for A must belong to the
   current attempt. For `StaleConnection`, follow the retry checks in
   [`reply.rs`](../packages/rune-app/src/launcher/reply.rs); `Current` calls
   [`bind_selected`](../packages/rune-app/src/launcher/sessions/bind.rs) once
   auth, workspace and placement checks pass.

The [selection fixtures](../packages/rune-app/src/launcher/cold_selection_occurrence_tests.rs)
check the draft and reading position across a round trip, cancellation
before binding and a stale ticket arriving after a newer selection.

## Why an archived parent stays visible

In the [sidebar fixture](../packages/rune-app/src/shell/sidebar/tests/tree_and_archive.rs),
`ses_arch_live_root` is archived. Its child `ses_arch_live_child` is working.
The parent stays visible even with its children collapsed. Other archived
roots disappear despite having unarchived children.

Start at [`compute_visible_rows`](../packages/rune-app/src/shell/sidebar/projection.rs)
and check `show_search`:

- **Ordinary tree.** `project_node` passes the archived flag down to
  descendants. Selection, [live activity and pending input](../packages/rune-app/src/workspace/state/idle_markers/api.rs)
  keep a branch reachable. The function propagates `branch_live` and
  `branch_needs_input` back up to the root before deciding which rows to
  show. A deep permission request can therefore keep its ancestors visible.
  Expansion determines whether the child rows themselves appear.
- **Search and filters.** `collect_filter_candidates` tests each session's
  own archive flag. In the archive filter fixture, opening the filter bar
  with **Unarchived sessions** hides the selected archived session
  `ses_active_arch`. Choose **Archived sessions** to see it again.

If an older root such as `ses_m26` is missing, first check whether
[the next page arrived](CACHE_REFRESH_CONVENTIONS.md#loading-older-sidebar-sessions).
The fixture receives that root only on the `older-page` request.

## Marking a session tree as read

Open the context menu on a collapsed parent's chevron and choose
**Mark as read**. In the [tree fixture](../packages/rune-app/src/shell/sidebar/tests/tree_and_archive.rs),
the parent, `unread`, `archived` and `level-9` lose their Idle badges.
`working` stays busy and `level-10` still needs input. The branch stays
collapsed.

To explain why the chevron can still show activity, trace two decisions:

- **What the chevron shows.** [`descendant_activity`](../packages/rune-app/src/shell/sidebar/badges.rs)
  groups pending permissions and questions together. They take priority
  over work (including retries), compaction, interruption and idle, in
  that order. Archived descendants contribute active work and requests
  but their Idle and Interrupted badges are omitted from this summary.
- **What the action clears.** [`known_session_tree`](../packages/rune-app/src/shell/sidebar/rows.rs)
  starts at the parent and follows known child IDs, visiting each once.
  At activation the handler checks each ID again and calls
  [`clear_session_badge`](../packages/rune-app/src/workspace/state/idle_markers/api.rs)
  only for Idle or Interrupted. This includes hidden descendants such as
  `archived` in the fixture.

If a badge returns after a refresh, compare the
[saved acknowledgement](SESSION_RECOVERY.md#display-acknowledgement) with
the latest native interruption.

## Adding a child session to favorites

Mark a child as a favorite while a sidebar refresh is in flight. If the
star disappears, compare two responses: the favorites snapshot and the
session listing.

1. [`toggle_favorite`](../packages/rune-app/src/shell/session_actions/actions.rs)
   marks the ID pending and [sends a PUT](../crates/codenomad-client/src/session_actions.rs).
   The [server](../packages/server-rs/src/sessions/favorites.rs) checks the
   target's placement, walks its parents and saves their IDs with the child
   in `state.yaml`. The response lists the favorite IDs with a source and
   revision. The child and its recorded ancestors are protected during
   [blank-session cleanup](SESSION_RECOVERY.md#blank-session-cleanup).
2. [`apply_favorites`](../packages/rune-app/src/shell/session_actions/mod.rs)
   accepts newer revisions from the same source. In the
   [ordering fixture](../packages/rune-app/src/shell/session_actions/tests/favorites_sync.rs),
   a GET at revision 2 arrives after a PUT at revision 3. The star stays.
   Switching from `srv-a` to `srv-b` retires `srv-a` in that scope, so
   even revision 99 from `srv-a` is ignored.
3. Check the [listing fixture](../packages/rune-app/src/launcher/tests/listing_and_visits.rs)
   separately. A protected parent survives omission from a passive refresh
   or the first page. An ordinary unprotected row can disappear on a
   complete refresh.

Explicit deletion follows another path. The
[dialog fixture](../packages/rune-app/src/shell/session_actions/tests/dialogs_and_expansion.rs)
requests deletion of `first` with a known favorite child. `deletes_favorite`
checks the subtree and the confirmation dialog shows a warning.

## Following a background shell

Open **Status → Background Shells** for `ses_bg`. In the
[panel fixture](../packages/rune-app/src/shell/status_background_shells/tests.rs),
the [workspace inventory](OPENCODE_COMPATIBILITY.md#background-shell-inventory)
returns two running shells in `/repo`. Only `sh_live` appears.

1. **Find the row.** The [panel](../packages/rune-app/src/shell/status_background_shells/mod.rs)
   keeps both rows in `workspace_items`. `filter_for_session` checks
   `metadata.sessionID`, so `sh_other_session` stays out of the list.
   Switching sessions in the same checkout closes the output window,
   filters the cached rows immediately and requests a refresh.
2. **Read the output.** The clipped command opens a draggable, non-modal
   [output window](../crates/rune-theme-codenomad/src/output_window.rs).
   The [client](../crates/codenomad-client/src/background_shells.rs) requests
   `/api/shell/sh_live/output` through the instance proxy with the directory,
   byte cursor and a 1 MiB limit. The fixture returns `Server listening`
   with ANSI escapes and cursor 27. Use that returned cursor for the next
   read. **Copy** takes the [retained buffer](../packages/rune-app/src/shell/status_background_shells/label.rs)
   of up to 4 MiB. The view follows new output while the reader stays at
   the bottom.
3. **Stop the shell.** While it runs, **Stop and remove** in the output
   window sends `DELETE /api/shell/sh_live` through the same proxy. A
   successful removal clears the row, closes its output window and marks
   the inventory for refresh.

If the shell exits on its own, a successful inventory can omit its ID.
The [output dialog](../packages/rune-app/src/shell/status_background_shells/output_dialog.rs)
then reads the tail, requesting another page while the cursor advances
and remains below `size`. A failed inventory read keeps the previous rows.
An output read error preserves the displayed text. **Refresh** resets the
error backoff and requests output from the current cursor.

Compare two interruptions in the panel fixture. Going offline cancels the
read and leaves the window open. Reconnecting requests another read.
`location_moved` closes the window, clears the directory and both lists,
and starts a check for the new Location.

## Reading a session's context usage

In the [client fixture](../crates/codenomad-client/src/context_usage_tests.rs),
`ses_1` has `window.measured = 30250`, `estimatedTotal = 31000` and
`window.limit = 0`. Keep the measured prompt and the estimate separate.
Zero means the limit is unknown, so leave the percentage unset. The prompt
shrinks from 35,000 tokens at sequence 8 to 30,250 at sequence 9.
The signed `delta` is −4,750. Read the steps in the order received.

1. [`Backend::session_context_usage`](../crates/codenomad-client/src/context_usage.rs)
   requests `GET /api/workspaces/ws1/sessions/ses_1/context/usage` without
   query parameters. The [server](../packages/server-rs/src/sessions/context_usage/mod.rs)
   checks the ordinary session and its directory against the workspace,
   then requests `/api/experimental/session/ses_1/context/usage?topItems=1&includeText=false`.
2. The [projection](../packages/server-rs/src/sessions/context_usage/parse.rs)
   checks `data.sessionID` and builds the response from counters, sequence
   and compaction data. A bucket keeps its ID, token total and count, even
   for `unknown_bucket`. The [server fixture](../packages/server-rs/src/sessions/context_usage/tests.rs)
   includes prompt text, paths, item labels, model details and media.
   Check the returned JSON for their omission.
3. Before returning the counts the server rechecks the caller, endpoint,
   workspace, session placement and directory ownership. A move during
   the read can invalidate an otherwise valid response. A missing native
   route yields `501 unsupported` (`ContextUsageError::Unavailable`).
   A matching `SessionNotFoundError` on a native 404 yields `404 Session not found`
   (`SessionUnavailable`). Never substitute zero usage or fetch history
   to fill either gap.

In the conversation header, [`context_meter`](../packages/rune-app/src/shell/panels/header.rs)
keeps its gauge calculation and resting display while becoming a dialog trigger
([`context_meter_button`](../crates/rune-theme-codenomad/src/shell/header_tabs/indicators.rs))
when [`session_target`](../packages/rune-app/src/shell/session_target.rs) resolves
an active ordinary session. Opening or refreshing
[`context_inspector`](../packages/rune-app/src/shell/context_inspector/mod.rs)
starts one visible cancellable read under `platform::reads::cancellable` with no
background polling. Closing (`Escape`, close button, backdrop) or clicking
**Cancel** aborts the in-flight request without retaining another target's state,
and dismissing restores focus to `context-meter`. Switching sessions, backends,
or input scopes dismisses the dialog and fences late replies by generation,
connection, and session ID. The shared [dialog](../crates/rune-theme-codenomad/src/shell/context_inspector.rs)
separates the measured last prompt (`limit == 0` shown as **Unknown** without a
progress bar) from the estimated breakdown (preserving unknown bucket IDs in LTR),
shows cache and compaction counts, renders recent prompt and signed-delta steps
with Kit charts, distinguishes `Unavailable` from empty sessions, and maps all
errors to localized `contextUsage.*` strings.

For a late response, compare the two cases in the
[inspector fixture](../packages/rune-app/src/shell/context_inspector/tests.rs).
With generation 2 open, `poll` discards a buffered result from generation 1
even for the same session. A generation 2 request bound to `other-session`
also fails the target check. Both leave `data` empty.

## Exporting a session as JSON

Choose **Export conversation (JSON)** in the
[Command Palette](../packages/rune-app/src/shell/command_palette/mod.rs).
The [dialog](../packages/rune-app/src/shell/command_palette/export.rs)
captures the current input scope and session backend. Each opening starts
with **Partially redact sensitive data** checked. **Export** starts the
request with the chosen `sanitize` value.

Follow the [palette fixture](../packages/rune-app/src/shell/command_palette/p0_tests/session_export.rs)
through two exports of `ses-1`:

1. Clear the checkbox, choose **Export**, then cancel the native file
   picker. The server has already received `sanitize=false`. Cancelling
   at this point skips the file write.
2. Open the command again and accept the default. The request sends
   `sanitize=true`. The saved bytes include the message `outside-window`
   and the extra field in `info`. The file comes from the response,
   independent of the history loaded on screen.

**If the picker answers late**, check `pick_file` before tracing disk I/O.
The callback must match the pending picker token and the
[input scope](../packages/rune-app/src/screen.rs). The dialog and the
context inspector share [`matches_active_session_read_target`](../packages/rune-app/src/shell/session_target.rs):
the base URL, workspace, session and connection must still match.
The fixture renews the scope while the picker is open. Returning `stale.json`
leaves its original bytes intact. This check precedes the asynchronous
[file write](../packages/rune-app/src/platform/mod.rs).

On the web, a successful read leaves the bytes in `Phase::Ready`.
**Download JSON** starts the [browser download](../packages/rune-app/src/platform/web_attachment.rs)
from a user gesture and reuses those bytes. A `502` on a redacted read
keeps the dialog open with an error before either save path starts.

### Checking the server response

In the [server fixture](../packages/server-rs/src/sessions/export/tests.rs),
`ses_ok` belongs to `proj_alpha`. The caller omits `sanitize` from
`GET /api/workspaces/{id}/sessions/ses_ok/export`. The
[server](../packages/server-rs/src/sessions/export/mod.rs) sends
`sanitize=true` to OpenCode. The returned `info.location.directory` is
`/[redacted:session-directory:ses_ok]`. To establish ownership, the
server reads the live session before and after the export and checks the
directory and project against the original admission.

**Treat the file as sensitive.** Identifiers, permissions and `subpath`
can survive masking. The [parser](../packages/server-rs/src/sessions/export/parse.rs)
checks the session and project IDs, rejects a non-null `location.workspaceID`
and requires a `messages` array. A masked directory that reveals the
original path triggers `502`. Plaintext requires an explicit `sanitize=false`
and an exact directory match. Never retry a failed masked request in plaintext.

The server unwraps `data` and returns the CLI-compatible `{ info, messages }`
object as UTF-8. Preserve the bytes from
[`Backend::export_session`](../crates/codenomad-client/src/session_transfer.rs)
when writing the file. The [client fixture](../crates/codenomad-client/src/session_transfer_tests.rs)
checks both the unknown field `futureRoot` and the spelling `123.450`.
Re-serializing a parsed object can change that number's representation.

## Importing a session from JSON

**Import a conversation…**, beside the export in the Command Palette, sends a
file to the current project
([dialog](../packages/rune-app/src/shell/command_palette/import.rs)). It is
listed while the server advertises `session-import`, which `/api/meta`
withdraws once the connected OpenCode lacks
`POST /api/experimental/session/import`.

`POST /api/workspaces/{id}/sessions/import`
([server](../packages/server-rs/src/sessions/import/mod.rs)) takes the file as
its body and is admitted for server devices.

- Treat the file as untrusted. [`prepare`](../packages/server-rs/src/sessions/import/prepare.rs)
  rebuilds `info` from the ID, title, usage, outcome and dates, so its
  permissions, agent, model, project, folder, parent and metadata stay out.
  The conversation goes to the project's folder with the user's
  new-conversation permissions. A creation date CodeNomad cannot read, or a
  schedule carrier's ID or title, refuses the file.
- Messages are history. `assistant`, `compaction`, `idle`, `shell`, `skill`,
  `synthetic` and `user` are accepted; `agent-switched`, `model-switched`,
  `system` and `location-switched` are dropped; any other type refuses the file.
  Never pass through what OpenCode acts on:
  - message `metadata`, beyond a shell's `background` and a compaction's
    `keepID` and `recent` (system-role reminders, attached server paths);
  - a user file's source URI, and a tool file that is not a `data:` URI;
  - an assistant's `snapshot` (revert restores files from it), unfinished tool
    calls and a completed call's `jobID` (resumed after a restart);
  - a compaction holding a provider window (replayed verbatim).
- A conversation with that ID answers `409 exists`, with `openable` when this
  project may show it; messages another conversation holds answer
  `409 conflict`. Nothing is overwritten or retried.
- Once stored, the answer is `201`; `recorded: false` says CodeNomad could not
  note the permission rules it added, so the conversation keeps them and cannot
  be switched to Autonomous.
- Keep the native import route off the workspace relay.
- 32 MiB, two imports at a time; 60 s server write, 100 s client.

## Reading a session's background jobs

`GET /api/workspaces/{id}/sessions/{session}/jobs` ([server](../packages/server-rs/src/sessions/jobs/mod.rs),
[client](../crates/codenomad-client/src/session_jobs.rs)) lists non-shell
background jobs (`subagent`, `image`, `video`, `codemode`) for the active
session without accepting query parameters.

1. Before listing jobs, the server validates the session ID, rejects
   schedule carriers, verifies the ordinary session and its directory against
   the workspace, and requests `/api/experimental/job?sessionID={session}&descendants=false`.
2. The [projection](../packages/server-rs/src/sessions/jobs/parse.rs) verifies
   every row's `sessionID`, excludes `shell` jobs, drops previews, paths,
   commands, prompts, descriptions, agent/model metadata and child session IDs,
   and keeps only `{ id, sessionId, kind, status, title?, startedMs, completedMs?, progress? }`
   with finite optional progress fields and bounded strings (`2 MiB`, `256` jobs).
3. Post-I/O checks revalidate caller, endpoint, workspace, session placement and
   directory ownership. A missing native route maps to `501 unsupported`
   (`SessionJobsError::Unavailable`) and a matching `SessionNotFoundError` maps
   to `404 Session not found` (`SessionUnavailable`). Native
   `experimental.job.updated` events for non-shell jobs emit
   `WorkspaceEvent::SessionJobsChanged { workspace_id, session_id }` so UI
   consumers refresh on demand without permanent polling.

### Why the folded job count disappears

Open **Status → Background Jobs** for `ses_1`. This section
can be hidden or reordered independently of Background Shells. In the
[panel fixture](../packages/rune-app/src/shell/status_jobs/tests.rs),
the first GET returns an empty list. Fold and reopen the section.
The next GET returns `job_reopen`, a running image job. Fold again:
the header now shows a summary.

- **While folded**, a matching `SessionJobsChanged` clears the summary.
  The [status services](../packages/rune-app/src/shell/status_services.rs)
  also invalidate it on reconnect, including `online(false)` followed by
  `synchronized()`. [`mark_reconnected`](../packages/rune-app/src/shell/status_jobs/state.rs)
  clears a cached `Unavailable` error and resets the folded section to
  page zero. The fixture checks for zero GETs until expansion.
- **While expanded**, follow the burst fixture. Five matching events
  50 ms after a completed read lead to one GET once 250 ms have elapsed
  since that read. Four more events during the request lead to one
  follow-up after the next interval. A `503` keeps the previous rows;
  **Retry** changes `job_a` from running to completed. A `403` clears
  the rows and a `401` also starts sign-in recovery.

Reads require a visible, expanded, online section and use `Reads::visible`
with [`cancellable`](../packages/rune-app/src/platform/reads.rs). Hiding or
folding the section, pending placement and authentication loss cancel
pending reads.

### Can a late job list appear in another checkout?

Start with `job_s1` in the [session switch fixture](../packages/rune-app/src/shell/status_jobs/tests.rs).
The first GET for `ses_1` in `/repo` returns one running subagent.

1. **Before the next poll**, keep `ses_1` and change `session_directory`
   to `/repo-other`, then to `None`. Both hide `job_s1`. The
   [view](../packages/rune-app/src/shell/status_jobs/view.rs) checks the
   [active session target](../packages/rune-app/src/shell/session_target.rs)
   before displaying rows. [`same_checkout_scope`](../packages/rune-app/src/shell/status_jobs/state.rs)
   compares the directory exactly, alongside the server base, connection,
   workspace and session.
2. **Switch to `ses_2`.** The section collapses and clears its snapshot.
   Expect zero GETs until expansion. Expand, accept the request and switch
   to `ses_3` before replying with `job_stale_session`.
3. **Move the location.** Expand again, accept the `ses_3` request and
   call `location_moved` before replying with `job_stale_location`.
   After each late reply attempt, the section must stay collapsed with
   an empty snapshot. The final `http.quiet()` checks for an extra request.

`reset_scope` advances the generation and drops the pending read. The
client may close the socket before the fixture writes either late reply.
The [HTTP fixture](../packages/rune-app/src/files/test_http.rs) uses
`try_reply` for those two attempts and requires `reply` to succeed for
the initial list. For a result already in the channel, inspect `still_current`
in `apply_poll`: publication requires the same generation and checkout
with the section still visible and expanded.

### Finding the last job

The [page calculation](../packages/rune-app/src/shell/status_jobs/model.rs)
slices the sorted snapshot locally. In the 256-job fixture, page one shows
`job_000` and 31 other rows. Activate **Next page** six times, then press
**Enter** on it once more. Page index 7 displays `job_255` on page eight.
**Previous page** moves back within the same snapshot.

The [rows](../crates/rune-theme-codenomad/src/status_panel/jobs.rs)
show a progress bar only for a determinate ratio and an ETA only while
running. Hover, keyboard focus, **Enter**, **Space** or a tap reveal
bounded details. The touch fixture retains the same overlay state across
frames so the second tap can dismiss the details. For shell output,
follow [Background Shells](#following-a-background-shell).

### Stopping a job

A running row carries a Stop button when the list reports `canCancel`
(OpenCode declares job cancellation). It sends `{ "id": job }` to
`POST /api/workspaces/{id}/sessions/{session}/jobs/cancel`
([server](../packages/server-rs/src/sessions/jobs/cancel.rs)). OpenCode cancels
any job by ID, so the server first reads that session's own list with the same
admission and ownership checks, and names to OpenCode only a job running there;
otherwise it answers success without a request. OpenCode tells the conversation
that its job was cancelled. The section then reads the list again and shows the
reported state. A failed request shows an error until that job has ended or
another stop is asked; a refused authentication reads nothing more.

## Agent conventions

- The application shell lives in `packages/rune-app/src/shell/`: `render.rs` assembles views, `panels.rs` owns docking, `sidebar/` owns session rows, and `right_panel.rs` and `right_panel_customize/` own the right panel. `packages/rune-app/src/workspace/` owns tab state and persistence. Native title bars and menus live in `packages/rune-app/src/platform/titlebar.rs` and `platform/titlebar/`.
- Session and connection status indicators use static state colors. Local and remote project tabs keep their accessible names and expose their status as a description; active work uses a different shape from idle.
- Session badges track retry or idle expiry independently of list ordering (`packages/rune-app/src/workspace/state/idle_markers/`, `shell/sidebar/`).
- The header and `shell/retry.rs` share the active session’s retry marker. The temporary notice above the composer uses the scheduled time and looks up the provider by `assistantMessageID` in the session’s message metadata. Keep it outside transcript history and keep provider response bodies out of the marker.
- The launcher updates a selected child's title in the project tree (`launcher/sessions/bind.rs`). An opened session keeps a provisional row until a reachable ancestor is available. `launcher/sessions/tree.rs` reconciles local and linked rows after pagination, direct opening and independent parent updates. `shell/session_actions/` remembers the provisional root across project switches and reconnects, opening only newly loaded ancestors above it to preserve manual folds. Check `selecting_a_working_child_keeps_its_subtree_under_the_parent`, `opening_a_parent_then_learning_its_own_parent_reconciles_without_a_page` and `selected_branch_follows_a_provisional_parent_across_projects`.
- Workspace tabs and mounted surfaces (conversation, web preview, file viewer/editor, Mission reader) are owned by `packages/rune-app/src/workspace/state/`. Browser targets bind to a native session (`packages/rune-app/src/preview/`); file targets retain their worktree/project lifetime and Workspace file previews, along with schedule and playbook readers, can open without a conversation. Duplicate project tabs can show different surfaces or the same conversation with independent transcript positions.
- Right-panel tab selection, widths and layout live in `packages/rune-app/src/shell/panels.rs`, `right_panel.rs`, `right_panel_customize/`, and `packages/rune-app/src/panel_layout.rs`. Status is the first right-panel tab by default; saved tab orders take precedence. In right-panel customization, Status's always-available row carries a chevron folding only the customization's section checkboxes, preserving visibility and order. Multi-toggle selection and customization checkboxes use `crates/rune-theme-codenomad/src/toggle_sweep.rs` (`Sweep`, `Timing::Live` / `Timing::OnRelease`).
- **Status → Goal and Automations** (`packages/rune-app/src/shell/status_goal.rs`, `status_automations/`): Goal shows the session's active, paused or complete goal. Automations shows entries including completed ones, or a load error on its own. Controls expose their disabled state while commands run and retain keyboard focus across row reordering.
- [Background Shells](#following-a-background-shell) marks its list stale on
  [`shell.exited` for the bound workspace](../packages/rune-app/src/shell/status_services.rs).
  Reconnection and the transition to idle each trigger a check even while
  the panel is hidden. While any shell in the mounted
  Location runs, refresh the inventory every 10 s. A running shell or a
  pending idle check can [keep the host awake](../packages/rune-app/src/platform/wake_lock.rs).
  After three consecutive failed reads the panel drops that claim. The
  desktop server holds [its own](../packages/server-rs/src/host/wake_lock.rs)
  while `ui.settings.keepComputerAwake` is enabled or a session works, even
  with no window open. Watch
  only the mounted Location. The open output window uses a visible read
  permit under `platform::reads::cancellable` and polls running output
  at one-second intervals after successful reads.
- Modules such as Missions and Background Shells use the project's advertised [route families](architecture.md#server-metadata-contract).
- `packages/rune-app/src/shell/panels.rs` reserves the theme's minimum center width, then fits wanted panels using the theme's preferred and minimum widths with left dock priority. A panel opened without room floats over the conversation; dismissing it preserves the docked choice, and widening can dock it again. Touch layouts remember the wanted panels per orientation. A panel hidden by layout hands focus back to its toggle. Choosing from a floating session panel closes it while Back/Forward keep it open.
- Session rows (`packages/rune-app/src/shell/{sidebar,session_actions}/`) share favorite, rename, copy ID, reload, archive/restore and delete actions. Pending requests retain branch priority; at each depth a favorite ranks within its siblings while preserving expansion. Session search traverses native session pages in the chosen worktree and archive scope (Unarchived / Archived / All), including subsessions. Bulk deletion rechecks selected results before dispatch.
- A confirmed deletion (`shell/session_actions/deletion.rs`) leaves every list of its own project at once and erases nothing until OpenCode's answer: a list or selector that offers conversations skips `State::being_deleted`. A 4xx other than 401, 404, 408 and 429 is a refusal (except the saved-server relay's 403 `auth`). Other failures but 401 are settled by reading the conversation: readable means refused, `SessionNotFoundError` means deleted, anything else is read again until the project is closed.
- Idle and Interrupted badges are keyboard-activatable clear buttons beside
  each session row. Clicking or sweeping clears Idle and acknowledges
  Interrupted. For a whole branch, use [Mark as read](#marking-a-session-tree-as-read).
- The conversation header offers Web Preview whenever a session is active (`packages/rune-app/src/shell/panels/header_menu.rs`). Opening it requests a backend preview when proxying is needed (`packages/rune-app/src/preview/mod.rs`).
- Keep [context usage](#reading-a-sessions-context-usage), [JSON export](#exporting-a-session-as-json) and [session background jobs](#reading-a-sessions-background-jobs) on dedicated, on-demand GET routes in the [remote catalogue](../packages/server-rs/src/auth_types/catalog.rs). All use `Cache-Control: no-store`, cancel on caller revocation, endpoint retirement or workspace closure, and return `413 too_large` on overflow. Keep native response text out of errors.
- Context usage and JSON export share [`session_target`](../packages/rune-app/src/shell/session_target.rs) to guard reads during placement, pending selection and revoked attestation.
- Context usage: 12 s server / 15 s client, 2 MiB upstream, 64 buckets, 256 steps. OpenCode 2.6.6 retains up to 200 recent steps. Map a missing native route (generic 404, 405 or 501) to `501 unsupported`.
- JSON export: 30 s server / 35 s client, 32 MiB for the unwrapped object (`MAX_SESSION_EXPORT_BYTES`). Preserve `RawValue` and distinct `SessionTransferError` cases.
- The session sidebar header groups Back/Forward beside the leading fixed panel toggle, centres Sessions between navigation and trailing New session/Search, and maintains an in-memory per-tab visit history (at most 50 entries, distinct from Previous/Next session list cycling, skipping unavailable/deleted sessions; never add keyboard shortcuts or persistence to this history).
- Application menus and the title bar live in `packages/rune-app/src/platform/titlebar.rs` and `packages/rune-app/src/platform/titlebar/accelerators.rs`, following the active UI locale. On Windows and Linux local windows render the Rune title bar with menus and window controls; on macOS menus sit in the global menu bar alongside native window controls. The project tab bar holds Settings (`settings/window.rs`), notification history (`shell/notifications.rs`) and Remote connect (`shell/mod.rs` `remote_control_entry`) on desktop and Web; below `640 px` (`packages/rune-app/src/breakpoints.rs`), those three actions fold into the `shell/tab_strip_menu.rs` overflow menu (`…`) with the unread notification badge carried on its trigger.
- Rune's Windows and Linux File menu quits the current profile after its Preferences windows are closed. Edit routes commands (`Undo`, `Redo`, `Cut`, `Copy`, `Paste`, `Select All`) to the text field focused when the menu opened (`EditTarget`). View refreshes the current window's data in place; Force refresh includes preferences and controls. Developer Tools (`platform/titlebar/devtools.rs`, Windows/Linux `Ctrl+Alt+I`) opens a snapshot of the Rune element tree with roles and geometry.
- About CodeNomad opens Settings → Info (`open-about`); Support CodeNomad opens the sponsor help page in the UI locale (`open-sponsor`, `open_sponsor_page` in `shell/shortcuts.rs`).
- `scripts/rune/web-shell.mjs` generates browser shell HTML and CSS. Validation lives in `scripts/rune/web-shell.test.mjs`, the `--web-mobile-drawers` mode of `packages/rune-app/fixtures/launcher-fixture.mjs`, and co-located Rust tests under `packages/rune-app/src/shell/`.
