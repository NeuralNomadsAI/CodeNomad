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

## Agent conventions

- The application shell lives in `packages/rune-app/src/shell/`: `render.rs` assembles views, `panels.rs` owns docking, `sidebar/` owns session rows, and `right_panel.rs` and `right_panel_customize/` own the right panel. `packages/rune-app/src/workspace/` owns tab state and persistence. Native title bars and menus live in `packages/rune-app/src/platform/titlebar.rs` and `platform/titlebar/`.
- Session and connection status indicators use static state colors. Local and remote project tabs keep their accessible names and expose their status as a description; active work uses a different shape from idle.
- Session badges track retry or idle expiry independently of list ordering (`packages/rune-app/src/workspace/state/idle_markers/`, `shell/sidebar/`).
- The header and `shell/retry.rs` share the active session’s retry marker. The temporary notice above the composer uses the scheduled time and looks up the provider by `assistantMessageID` in the session’s message metadata. Keep it outside transcript history and keep provider response bodies out of the marker.
- The launcher updates a selected child's title in the project tree (`launcher/sessions/bind.rs`). An opened session keeps a provisional row until a reachable ancestor is available. `launcher/sessions/tree.rs` reconciles local and linked rows after pagination, direct opening and independent parent updates. `shell/session_actions/` remembers the provisional root across project switches and reconnects, opening only newly loaded ancestors above it to preserve manual folds. Check `selecting_a_working_child_keeps_its_subtree_under_the_parent`, `opening_a_parent_then_learning_its_own_parent_reconciles_without_a_page` and `selected_branch_follows_a_provisional_parent_across_projects`.
- Workspace tabs and mounted surfaces (conversation, web preview, file viewer/editor, Mission reader) are owned by `packages/rune-app/src/workspace/state/`. Browser targets bind to a native session (`packages/rune-app/src/preview/`); file targets retain their worktree/project lifetime and Workspace file previews, along with schedule and playbook readers, can open without a conversation. Duplicate project tabs can show different surfaces or the same conversation with independent transcript positions.
- Right-panel tab selection, widths and layout live in `packages/rune-app/src/shell/panels.rs`, `right_panel.rs`, `right_panel_customize/`, and `packages/rune-app/src/panel_layout.rs`. Status is the first right-panel tab by default; saved tab orders take precedence. In right-panel customization, Status's always-available row carries a chevron folding only the customization's section checkboxes, preserving visibility and order. Multi-toggle selection and customization checkboxes use `crates/rune-theme-codenomad/src/toggle_sweep.rs` (`Sweep`, `Timing::Live` / `Timing::OnRelease`).
- **Status → Goal and Automations** (`packages/rune-app/src/shell/status_goal.rs`, `status_automations/`): Goal shows the session's active, paused or complete goal. Automations shows entries including completed ones, or a load error on its own. Controls expose their disabled state while commands run and retain keyboard focus across row reordering.
- **Status → Background Shells** (`packages/rune-app/src/shell/status_background_shells/` `mod.rs`, `label.rs`, `output_dialog.rs`) lists running shells from `GET /api/workspaces/:id/background-shells?directory=…` for a directory owned by the workspace. The section loads while visible, refreshing on shell lifecycle, tool completion and reconnect; a conversation going idle lists once even while hidden, and while any workspace shell runs the list refreshes every 10 s, visible or not. A running shell in the mounted conversation's Location is wake-lock work, and so is the pending check after a conversation goes idle (`BackgroundShellsPanel::keeps_awake`, `platform/wake_lock.rs`); after three consecutive failed reads the panel stops vouching for running shells. Inactive tabs and other Locations are not watched. A read error keeps the output already shown. The inventory lists running shells only, so the output window treats a shell missing from it as ended: it reads the remaining output once and stops polling. Each shell row shows a clipped command button (`label.rs`) opening its live output in the shared non-modal draggable `output_window` (`crates/rune-theme-codenomad/src/output_window.rs`, `output_dialog.rs`, 1 s incremental polling with a visible read permit under `platform::reads::cancellable`) with Copy, Refresh and Stop & Remove controls; its keyed body follows the end of the output while the reader stays at the bottom.
- Modules such as Missions and Background Shells use the project's advertised [route families](architecture.md#server-metadata-contract).
- `packages/rune-app/src/shell/panels.rs` reserves the theme's minimum center width, then fits wanted panels using the theme's preferred and minimum widths with left dock priority. A panel opened without room floats over the conversation; dismissing it preserves the docked choice, and widening can dock it again. Touch layouts remember the wanted panels per orientation. A panel hidden by layout hands focus back to its toggle. Choosing from a floating session panel closes it while Back/Forward keep it open.
- Session rows (`packages/rune-app/src/shell/{sidebar,session_actions}/`) share favorite, rename, copy ID, reload, archive/restore and delete actions. Pending requests retain branch priority; at each depth a favorite ranks within its siblings while preserving expansion. Session search traverses native session pages in the chosen worktree and archive scope (Unarchived / Archived / All), including subsessions. Bulk deletion rechecks selected results before dispatch.
- Idle and Interrupted badges (`shell/sidebar/badges.rs`) are keyboard-activatable clear buttons beside each session row. Clicking or sweeping clears Idle and acknowledges Interrupted while preserving active work, retry and pending input/permission. Parent expander chevrons reflect the most urgent descendant state and offer **Mark as read** for the full known session tree in the context menu.
- The conversation header offers Web Preview whenever a session is active (`packages/rune-app/src/shell/panels/header_menu.rs`). Opening it requests a backend preview when proxying is needed (`packages/rune-app/src/preview/mod.rs`).
- The session sidebar header groups Back/Forward beside the leading fixed panel toggle, centres Sessions between navigation and trailing New session/Search, and maintains an in-memory per-tab visit history (at most 50 entries, distinct from Previous/Next session list cycling, skipping unavailable/deleted sessions; never add keyboard shortcuts or persistence to this history).
- Application menus and the title bar live in `packages/rune-app/src/platform/titlebar.rs` and `packages/rune-app/src/platform/titlebar/accelerators.rs`, following the active UI locale. On Windows and Linux local windows render the Rune title bar with menus and window controls; on macOS menus sit in the global menu bar alongside native window controls. The project tab bar holds Settings (`settings/window.rs`), notification history (`shell/notifications.rs`) and Remote connect (`shell/mod.rs` `remote_control_entry`) on desktop and Web; below `640 px` (`packages/rune-app/src/breakpoints.rs`), those three actions fold into the `shell/tab_strip_menu.rs` overflow menu (`…`) with the unread notification badge carried on its trigger.
- Rune's Windows and Linux File menu quits the current profile after its Preferences windows are closed. Edit routes commands (`Undo`, `Redo`, `Cut`, `Copy`, `Paste`, `Select All`) to the text field focused when the menu opened (`EditTarget`). View refreshes the current window's data in place; Force refresh includes preferences and controls. Developer Tools (`platform/titlebar/devtools.rs`, Windows/Linux `Ctrl+Alt+I`) opens a snapshot of the Rune element tree with roles and geometry.
- About CodeNomad opens Settings → Info (`open-about`); Support CodeNomad opens the sponsor help page in the UI locale (`open-sponsor`, `open_sponsor_page` in `shell/shortcuts.rs`).
- `scripts/rune/web-shell.mjs` generates browser shell HTML and CSS. Validation lives in `scripts/rune/web-shell.test.mjs`, the `--web-mobile-drawers` mode of `packages/rune-app/fixtures/launcher-fixture.mjs`, and co-located Rust tests under `packages/rune-app/src/shell/`.
