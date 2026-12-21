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
  After three consecutive failed reads the panel drops that claim. Watch
  only the mounted Location. The open output window uses a visible read
  permit under `platform::reads::cancellable` and polls running output
  at one-second intervals after successful reads.
- Modules such as Missions and Background Shells use the project's advertised [route families](architecture.md#server-metadata-contract).
- `packages/rune-app/src/shell/panels.rs` reserves the theme's minimum center width, then fits wanted panels using the theme's preferred and minimum widths with left dock priority. A panel opened without room floats over the conversation; dismissing it preserves the docked choice, and widening can dock it again. Touch layouts remember the wanted panels per orientation. A panel hidden by layout hands focus back to its toggle. Choosing from a floating session panel closes it while Back/Forward keep it open.
- Session rows (`packages/rune-app/src/shell/{sidebar,session_actions}/`) share favorite, rename, copy ID, reload, archive/restore and delete actions. Pending requests retain branch priority; at each depth a favorite ranks within its siblings while preserving expansion. Session search traverses native session pages in the chosen worktree and archive scope (Unarchived / Archived / All), including subsessions. Bulk deletion rechecks selected results before dispatch.
- Idle and Interrupted badges are keyboard-activatable clear buttons beside
  each session row. Clicking or sweeping clears Idle and acknowledges
  Interrupted. For a whole branch, use [Mark as read](#marking-a-session-tree-as-read).
- The conversation header offers Web Preview whenever a session is active (`packages/rune-app/src/shell/panels/header_menu.rs`). Opening it requests a backend preview when proxying is needed (`packages/rune-app/src/preview/mod.rs`).
- **On-demand session context usage** (`packages/server-rs/src/sessions/context_usage/`, `crates/codenomad-client/src/context_usage.rs`, `packages/rune-app/src/shell/context_inspector/`, `packages/rune-app/src/shell/panels/header.rs`, `crates/rune-theme-codenomad/src/shell/context_inspector.rs`, `crates/rune-theme-codenomad/src/shell/header_tabs/indicators.rs`): `GET /api/workspaces/:id/sessions/:session/context/usage` (no query parameters, remote `GET` admitted in `auth_types/catalog.rs`, `Cache-Control: no-store`, no `allowlist.txt` or `/raw` exposure) projects native `GET /api/experimental/session/:session/context/usage?topItems=1&includeText=false` for an ordinary session owned by the workspace (verified before and after upstream I/O, bounded by a 12 s deadline, principal cancellation, endpoint retirement, and workspace closure). The projected DTO keeps only exact `sessionId`, `throughSeq`, `compacted`, `compactionCount`, `estimatedTotal`, `window` (`limit == 0` means unknown), `cache`, bounded `buckets` (<= 64, preserving unknown IDs), and recent `steps` (<= 256, signed `delta`, native order; OpenCode v2.6.6 retains at most the last 200 steps) while stripping verbatim text, titles, excerpts, paths, labels, refs, items, prompt parts, model metadata, and media. Missing upstream routes (`404` without `SessionNotFoundError`, `405`, `501`) map to `501` `unsupported`, oversized responses (2 MiB / 64 buckets / 256 steps) return `413` `too_large`, and `Backend::session_context_usage` preserves distinct `ContextUsageError` variants without falling back to history reads or fake zeros. In Rune, the conversation header's `context-meter` keeps its existing gauge calculation and visuals and becomes a keyboard- and touch-accessible dialog trigger (`context_meter_button`) whenever an active ordinary session backend is mounted. Opening or refreshing runs one visible cancellable read under `platform::reads::cancellable` with zero background polling; closing (`Escape`, close button, backdrop click) or clicking **Cancel** aborts the in-flight request, `Escape`/close restores focus to `context-meter`, and switching sessions, backends, or input scopes dismisses the dialog and fences out late replies by generation, backend connection, and session ID. The shared `CenteredDialog` separates the measured last prompt (`limit == 0` displayed as **Unknown** without a progress ratio) from the estimated category breakdown (preserving unknown bucket IDs verbatim in LTR), shows cache and compaction metrics, renders the bounded recent step trajectory and signed deltas via Kit `LineChart` and `BarChart`, distinguishes unsupported runtimes (`Unavailable`) from empty sessions, and maps all errors to safe localized `contextUsage.*` messages.
- **On-demand session JSON export** (`packages/server-rs/src/sessions/export/`, `crates/codenomad-client/src/session_transfer.rs`): `GET /api/workspaces/:id/sessions/:session/export[?sanitize=true|false]` (default `sanitize=true`, remote `GET` admitted in `auth_types/catalog.rs`, `Cache-Control: no-store`, no `allowlist.txt` change, import kept closed) calls native `GET /api/experimental/session/:session/export?sanitize=…` for an ordinary workspace-owned session verified before and after upstream I/O (30 s server budget, 35 s client budget, principal cancellation, endpoint retirement, workspace closure). It unwraps OpenCode's `{ data: { info, messages } }` envelope into CLI-compatible `{ info, messages }` UTF-8 JSON bytes while preserving unknown fields via `RawValue`, validates `info.id`, `info.projectID`, absent `workspaceID` (and `info.location.directory` when `sanitize=false`; when `sanitize=true`, rejects exports whose `info.location.directory` still matches or embeds the session's cleartext directory with `502` rather than returning an unsanitized payload, while keeping partial fields such as IDs, permissions, and subpath), never retries a failed sanitized export in plaintext, enforces the shared `MAX_SESSION_EXPORT_BYTES` (32 MiB) cap (`413` `too_large`), and exposes `Backend::export_session(sanitize)` with distinct `SessionTransferError` variants and no native sensitive text in error messages.
- The session sidebar header groups Back/Forward beside the leading fixed panel toggle, centres Sessions between navigation and trailing New session/Search, and maintains an in-memory per-tab visit history (at most 50 entries, distinct from Previous/Next session list cycling, skipping unavailable/deleted sessions; never add keyboard shortcuts or persistence to this history).
- Application menus and the title bar live in `packages/rune-app/src/platform/titlebar.rs` and `packages/rune-app/src/platform/titlebar/accelerators.rs`, following the active UI locale. On Windows and Linux local windows render the Rune title bar with menus and window controls; on macOS menus sit in the global menu bar alongside native window controls. The project tab bar holds Settings (`settings/window.rs`), notification history (`shell/notifications.rs`) and Remote connect (`shell/mod.rs` `remote_control_entry`) on desktop and Web; below `640 px` (`packages/rune-app/src/breakpoints.rs`), those three actions fold into the `shell/tab_strip_menu.rs` overflow menu (`…`) with the unread notification badge carried on its trigger.
- Rune's Windows and Linux File menu quits the current profile after its Preferences windows are closed. Edit routes commands (`Undo`, `Redo`, `Cut`, `Copy`, `Paste`, `Select All`) to the text field focused when the menu opened (`EditTarget`). View refreshes the current window's data in place; Force refresh includes preferences and controls. Developer Tools (`platform/titlebar/devtools.rs`, Windows/Linux `Ctrl+Alt+I`) opens a snapshot of the Rune element tree with roles and geometry.
- About CodeNomad opens Settings → Info (`open-about`); Support CodeNomad opens the sponsor help page in the UI locale (`open-sponsor`, `open_sponsor_page` in `shell/shortcuts.rs`).
- `scripts/rune/web-shell.mjs` generates browser shell HTML and CSS. Validation lives in `scripts/rune/web-shell.test.mjs`, the `--web-mobile-drawers` mode of `packages/rune-app/fixtures/launcher-fixture.mjs`, and co-located Rust tests under `packages/rune-app/src/shell/`.
