# Rune modules and qualification

| Sub-guide | Topics |
|---|---|
| [RUNE_MODULES_TRANSCRIPT.md](RUNE_MODULES_TRANSCRIPT.md) | Transcript, history and media, attachment thumbnails/switching/downloads, subagent launch reports, permission patch review, and message actions |
| [RUNE_MODULES_COMPOSER.md](RUNE_MODULES_COMPOSER.md) | Composer and delivery, Explore on root sessions, line and draft media mentions, file dialogs, browser file attachment, and pasting into a changing draft |

Module-specific contracts and qualification notes extracted from [RUNE.md](RUNE.md).

## Modules and qualification

Client paths below are relative to `packages/rune-app/src/`.

| Domain | Source and contract |
|---|---|
| Workspace, launcher and shell | `workspace/`, `launcher/`, `shell/`: owned project occurrences, tabs, drawers, session navigation, command palette, temporary workspaces and Status. See [projects](PROJECTS.md) and [shell](UI_SHELL.md). |
| Preferences | `settings/`: scoped owners, native window or inline mobile/web Settings. `settings/sidecars/mod.rs` manages SideCars. See [sections and save contracts](SETTINGS.md). |
| Conversation and composer | `chat/`, `composer/`, `agent/`: transcript, native sends, Forms, permissions and recovery. See [interruption UX](NATIVE_INTERRUPTION_UX.md), [session recovery](SESSION_RECOVERY.md) and [display bounds](TEXT_DISPLAY_BOUNDS.md). |
| Timeline and full-history search | `timeline/`, `chat/reading/`, `workspace/outlines.rs`; [navigation](SESSION_HISTORY_NAVIGATION.md) and [queries](SESSION_HISTORY_QUERIES.md). |
| Files, Git and document reader | `files/` and `git/` use the shared clients in `crates/codenomad-client/src/files.rs` and `crates/codenomad-client/src/git.rs`. Shared reading controls live in `crates/rune-theme-codenomad/src/document_reader.rs`. See [Files panel](FILES_PANEL.md) and [worktree placement](WORKTREE_SESSION_PLACEMENT.md). |
| Missions | `missions/`, including directory and detail views in `missions/view/mod.rs`, and `settings/missions/`. See [Missions](MISSIONS.md) and [schedules](MISSIONS_RECURRING.md). |
| Platform launch and data | `platform/boot.rs`, `platform/host/`, `platform/launch.rs`, `platform/window_restore.rs`; [desktop profiles](DESKTOP_DATA_PROFILES.md). |

### Projects and restoration

- Each project tab owns a logical backend occurrence and per-session drafts and readers. Launch and restore reattest the server and validate native session placement. The window retains selected project/session, layout and drafts. Open conversations and pending or uncertain actions keep their originating authority across tab changes.
- Desktop `platform/storage/native/windows.rs` stores the profile's `windows-v1.json`. The saved primary window opens first, secondary windows open by ID, and the last focused window requests activation. Ordinary secondary close removes that window; profile quit retains the open set. On Wayland a second launch forwards the compositor activation token through the authenticated launch channel.
- `workspace/persistence.rs` can import a saved desktop snapshot for the same profile and config when no current state exists. Import verifies referenced partitions, carries tabs, panel widths and bounded drafts, and revalidates placement; saved remote targets retain their backend identity and require their own sign-in. Clearing startup state prevents reimport.
- Web departure (`platform/storage/web.rs`) checkpoints drafts, snapshot and release marker before keepalive deletion of owned occurrences. Storage failure, unknown restoration preference or an unsettled startup-state change keeps the records. With restoration disabled or a snapshot suppressed after Clear, departure can release records without writing the snapshot. BFCache preserves the live document and occurrences.
- `workspace/memory_budget.rs` tracks transcripts, rendered content, Files/Git, Missions, window caches and protected drafts. On native desktop, global eviction starts above ~4% of physical memory (clamped to 256–1536 MiB, with inactive history targets at one quarter of the global limit); mobile uses 256 MiB / 64 MiB and WebAssembly uses 96 MiB / 48 MiB. It evicts eligible caches in deterministic order, shedding inactive tabs' file, Git and secondary caches (plus cached inactive worktrees) before warm conversation snapshots; the active transcript, visible previews and unsaved drafts are protected, so usage can remain above the threshold. Desktop windows built through `rune_theme_codenomad::shell::{app,window}` release their GPU device, renderer and swap-chain surface after 30 s minimized (`release_gpu_when_minimized`). `App::on_rest` trims transient non-visible caches (streaming Markdown prefixes when idle, inactive-scope timeline hover excerpts and off-screen decoded transcript images) without requesting a redraw; `App::on_memory_warning` also clears thread-local syntax-highlight caches and evicts all unprotected reloadable tiers while preserving the active transcript, visible previews and unsaved drafts.
- Temporary workspaces retain their identity and hourglass in saved and live tabs (`workspace/state/temporary.rs`, `shell/temporary/`). Closing an untouched one attempts an empty-only discard; Keep/Discard/Cancel rechecks the owned occurrence, and refusal restores the displaced tab. A successful discard or `workspace.stopped` detaches locally without another deletion. Active and cached tabs share close guards for pending replies and edited Forms. `shell/blank_cleanup/` checks native emptiness before deletion and protects active, draft, attachment, unconfirmed and scheduled sessions.

### Preferences and Status

Preferences distinguishes the host config/state from the captured project backend. Providers and Stats can use the project with no active conversation; Stats uses the service-wide aggregate and invalidates on terminal events without loading transcripts. Confirmed transcript filters, notifications, palettes and shortcut bindings publish through their owner. Dirty drafts and unconfirmed writes retain their own close and revalidation rules. On native startup, an auth refusal is checked against the host auth status before showing the sign-in dialog; recovery retains the original server, conversation and draft (`chat/authentication.rs`). See [Settings](SETTINGS.md), [Stats restoration](CACHE_REFRESH_CONVENTIONS.md#stats-restoration-and-native-cost) and [session recovery](SESSION_RECOVERY.md).

Palette writes use unconditional JSON Merge Patch on `/api/storage/state/ui` (`settings/palettes.rs`). Preset selection, custom palette selection, preset saves and edits to individual built-in colors always read a fresh snapshot first. Built-in switches read first when a slot needs migration. Full override saves, resets and custom palette saves read first for slot migration, a missing or invalid mode, or a missing sibling slot with legacy data. Preset deletion, mode changes and built-in switches without migration patch directly.

`shell/notifications/` routes screen bubbles, the 50 newest history notices and system delivery independently. System notices qualify events for bound root conversations and pending requests, deduplicate per server/conversation/event, respect permission and focus, and revalidate the destination on activation. A notification click is consumed once. Windows taskbar, macOS Dock, Linux LauncherEntry and the browser favicon project unread history. See [notifications and badge counts](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md).

Status modules under `shell/` scope Permissions, Usage, MCP, Plugins, Goals, Automations and Background Shells to the mounted conversation, backend and admitted capabilities. Permission writes pause prompt admission until the family mode has been read again. Usage revalidates on relevant provider/model events and preserves the last reading across visible-section changes. MCP and Plugins load when demanded; mutations revalidate Location after stream loss or moves. Plugin catalog, package check/update and activation are separate from integration actions. See [Provider accounts](PROVIDER_ACCOUNTS.md), [Plugin controls](PLUGIN_CONTROLS.md) and [Shell](UI_SHELL.md).

### Which sessions contribute to Total In?

Expand **Status → Tokens** in a conversation with subagents. The
[header](../packages/rune-app/src/shell/right_panel/sections.rs) shows
the current session's usage. The [body](../packages/rune-app/src/chat/usage.rs)
adds a conversation total when descendants are available. Start with
`totals_include_the_root_once_and_replace_live_child_usage` in the
[application](../packages/rune-app/src/chat/usage/family.rs):

- The root has 50 input tokens, its child 8 and the grandchild 13.
  **Total In** is 71. The grandchild's model is included in the plan,
  so its tokens count while its cost contributes zero.
- A live update puts the child at 16. The total becomes 79. An update
  for an unrelated session leaves the total unchanged. The fixture keeps
  **Partial conversation total** because the snapshot is incomplete.

If the header has figures but the body shows **Conversation total
unavailable**, trace [`family_scope`](../crates/codenomad-client/src/content/usage/family.rs)
before pressing **Retry**. The client reads the current session's
`projectID` and chooses the scope before listing children. Compare the
[request fixtures](../crates/codenomad-client/src/content/usage/family_tests.rs):

| Workspace | First child query | What to check |
|---|---|---|
| Folder outside Git | `parentID=ses_short&limit=100&directory=C%3A%2Fplain-dir` | The root's `serviceDirectory` supplies the path. Two pages contribute 12 + 8 input tokens. A row from another project contributes none. |
| Git repository | `parentID=ses_git&limit=100&project=proj_git` | The child in `/repo/.wt/1` contributes 33. A `403` ends the read without a directory retry. |
| Literal `global` project ID | `parentID=ses_global&limit=100` | The client skips the worktree lookup. |

For other project IDs, an unknown repository state stops the read before
the first child query. A continuation uses the cursor alone. The client
tracks cursors per parent and retains up to 1,024 descendants. If another
eligible child would exceed the limit, the retained total is partial.

### Files and Git

- The [tree](FILES_PANEL.md#large-inventories) and [central reader](FILES_PANEL_READER.md#central-reader) have independent visibility and demand. Tree suspension cancels obsolete reads. Native ICU and browser Intl preserve input order on ties. A failed refresh retains the last complete listing.
- File previews, Git diffs and Mission readers share the central region. Status and history use the platform's [shared read budget](CACHE_REFRESH_CONVENTIONS.md#implementations-and-limits); preview and diff reads have a separate slot through decode or cancellation.
- [Row actions](../packages/rune-app/src/files/view/actions.rs) copy relative paths from the displayed row. Local shell, open and reveal actions revalidate the host checkout. For focus and clipping see [short panels](FILES_PANEL.md#can-you-click-the-last-row-in-a-short-panel).
- On Windows, the Files panel classifies the resolved file by extension before opening it (`platform/workspace_open/windows.rs`). Scripts such as `.ps1` use the Windows **Edit** verb and fall back to **Choose an application** if it fails. Executables such as `.exe` go directly to the chooser.
- `files/document/` classifies strict UTF-8/BOM text and falls back to binary. Source wrap is window-wide and Web shares it through localStorage. Source selection and scroll restore per checkout/path using line and UTF-16 column, clamped to valid UTF-8 boundaries. Markdown `<details>` uses a keyboard disclosure; source and rendered scroll positions are retained independently.
- The reader owns both scroll axes. `document_reader/editor.rs` builds `rune_kit::TextArea` on `code_kit` with external scrolling and the reader's syntax and search spans. Read-only views pair a selectable `file-source-text` element with `LineNumberGutter` or the projected `file-line-numbers` gutter and localized `file-fold-*` controls. `files/document/folding.rs` derives visible lines and a reusable `FoldByteMap` from `FoldMap` on each fold change. `document_reader/editor/anchor.rs` converts UTF-16 columns to bytes and queries `CodeLayoutSnapshot` on the target line.
- [Draft recovery](FILES_PANEL_READER.md#central-reader) and [saving the file](FILES_PANEL_READER.md#saving-a-source-file) have different destinations. **Restore previous state** gates the close-time checkpoint. A successful checkpoint can still leave over-budget drafts for copying. If disabled or failed, offer all dirty drafts. Preserve malformed store bytes.
- [Browsing a checkout](FILES_PANEL.md#which-checkout-did-the-user-select) and [moving a conversation](PROJECTS.md#moving-a-conversation-to-another-worktree) have different owners. Git mutations retain the captured checkout and selection, including both paths for renames. Refresh index authority before dependent writes.

### Settling a file save after PUT

Suppose the editor sends `b` for `first.txt` and the user types `c` before
the [server](ARCHITECTURE_BOUNDARIES.md#conditional-file-write-path) responds. A
successful save establishes `b` as the new baseline. The editor must keep
`c` as an unsaved change, even if the user has opened another file.

[`write`](../packages/rune-app/src/files/document/editor/save.rs) sets
`Pending::Write`, opens a
[`PreviewFence`](../packages/rune-app/src/files/document/store/preview.rs)
and deactivates the reader. The fence protects the draft from older previews
([`fencing_and_lifecycle.rs`](../packages/rune-app/src/files/document/editor/tests/fencing_and_lifecycle.rs),
[`project_and_peers.rs`](../packages/rune-app/src/files/document/editor/tests/project_and_peers.rs)).

On success, `original` takes the submitted snapshot and the editor records
the version from `ETag` when available. It clears `pending` and `error`,
updates the [draft store](../packages/rune-app/src/files/document/store.rs)
and increments the write counter to invalidate listings.

[`Editor::close`](../packages/rune-app/src/files/document/editor/lifecycle.rs)
cancels only pre-`PUT` checks when closing or switching readers. A readerless
`PUT` keeps the shared `Draft` and fence, updates the saved baseline and
`ETag`, and holds reopen reads until settlement
([`save_and_conflicts.rs`](../packages/rune-app/src/files/document/editor/tests/save_and_conflicts.rs)).
A floating reader window
([`detached.rs`](../packages/rune-app/src/files/detached.rs)) keeps the live
`Ui`, `Editor`, draft and selection across detach, redock and tab switches
([`floating.rs`](../packages/rune-app/src/files/view/tests/floating.rs)).
Closing it redocks the reader.

`409` conflicts and explicit refusals such as `AccessDenied` preserve the
draft and report the specific error. A lost response leaves the sent snapshot in `uncertain` with
`Error::Uncertain`. Passive reads in
[`sync.rs`](../packages/rune-app/src/files/document/editor/sync.rs) preserve
`uncertain` drafts, even after undoing to clean. Explicit **Save** rereads
first. Matching disk bytes promote `uncertain` to `original`. Newer edits then
issue one conditional `PUT`; an unchanged body settles without another `PUT`
and still fences peers and listings. Explicit **Refresh** clears a clean
`uncertain` draft and its saved entry.

### Staging and replacing a commit in Changes

Stage a file in **Changes**, enable **Replace** and edit the suggested
message. If another process advances the branch before submission, check
the displayed target as well as the text in the editor.

1. **Why can I stage but not commit?**
   [`can_change_index`](../packages/rune-app/src/git/actions.rs) can permit
   staging during a refresh when the loaded inventory is complete
   ([`worktree_menu_and_staging_tests.rs`](../packages/rune-app/src/git/worktree_menu_and_staging_tests.rs),
   [`refresh_and_invalidation.rs`](../packages/rune-app/src/git/tests/refresh_and_invalidation.rs)).
   `can_commit` also requires settled worktree and preference reads, a
   current checked index and a nonblank message. An ordinary commit needs
   staged rows. **Replace** needs a branch and HEAD.
2. **Replace toggle and prefill.**
   [`commit_box`](../packages/rune-app/src/git/view/changes_panel.rs) shows
   the toggle with staged rows or an active replacement. `toggle_amend`
   can prefill an empty draft from matching details or a matching history
   page. When full details are missing, it requests them separately from
   the commit selected in history.
   [`accept`](../packages/rune-app/src/git/settle.rs) fills empty or untouched
   `amend_prefilled` drafts for `head_commit_id()`; unchecking clears untouched
   prefill ([`amend_tests.rs`](../packages/rune-app/src/git/amend_tests.rs)).
3. **Checkout or HEAD shift before submit.**
   A `branch` or `head` update calls
   [`invalidate_checkout_content`](../packages/rune-app/src/git/refresh.rs),
   clearing `amend_head_message` and `can_use_checked_index()`. `commit_box` binds
   the rendered `(head, branch)` so `commit` rejects stale clicks.
   [`reset_tree`](../packages/rune-app/src/git/lifecycle.rs) bumps `tree_epoch`,
   clears `amend` and drops untouched `amend_prefilled` drafts.
4. **Late mutation result.**
   `commit` captures `(tree_epoch, tree, draft)` and calls
   [`git_commit_amend`](../crates/codenomad-client/src/git_ops.rs) for
   `(head, refs/heads/{branch})`.
   [`settle_mutation`](../packages/rune-app/src/git/settle.rs) fences UI updates on
   `tree_epoch` and `origin`. A late success after a checkout switch can
   clear only the matching saved draft in `checkout_drafts`
   ([`worktrees_and_placement.rs`](../packages/rune-app/src/git/tests/worktrees_and_placement.rs),
   [`mutations_and_history.rs`](../packages/rune-app/src/git/tests/mutations_and_history.rs)).
   On the original checkout and epoch, success clears an unchanged draft
   and exits **Replace**. A [branch conflict](ARCHITECTURE_BOUNDARIES.md#git-commit-replacement-path)
   keeps the draft, clears the prefill marker and requests fresh worktree data.

### Missions

- `missions/directory/` and `missions/detail/` keep last-good project and Mission rows, and load only visible demand. The open Mission and each probed row are one `map` read, so header, steps and actors share a revision. Virtual rows resolve dependencies outside the viewport. `missions/task_seen/` retains up to 680 task versions per Mission within a 2 MiB shared store.
- Creation captures the native Location and exact followed-conversation selection. One-time controls retain the request UUID and selected revision; explicit resend requires a fresh read and the original intent. A newer revision needs a new Stop confirmation. A new deletion reads `missionDeleteSessions` immediately before dispatch and sends nothing if that read fails; retry of a dispatched request keeps the original value (`missions/lifecycle.rs`, `missions/one_time/poll.rs`).
- Programmed launches default to paused unless explicitly set to start automatically. Keep the calendar ID and submitted inputs frozen until an uncertain save is checked. Pause settles the calendar before pausing the launch; Resume settles the launch before resuming the calendar. See [Missions](MISSIONS.md) and [schedules](MISSIONS_RECURRING.md).
- `missions/reader/graph_view.rs` draws the overview's node view, whose scene `missions/reader/workflow/` builds from the loaded task rows: a root node, one node per task, multi-round loops and sub-Missions that fold, one curve per `blockedBy` entry, states from `missions/graph.rs`. Tasks sit below everything they depend on, at most four per row, and unlinked tasks come last; a dependency cycle still places every task. Expanding a sub-Mission reads it, at most 16 of them and three levels deep. Selecting a task keeps the built scene (`compute_sig`) and marks a completed task seen. The chosen mode lasts as long as the panel.
- `missions/reader.rs` owns overview, task and playbook targets. Hidden right-panel views can retain the open reader; inactive tabs and sign-in cancel its reads. The 4 MiB/128-entry body cache keeps active keys, holds whole texts and renders up to 9,000 UTF-16 units per page. [Missions](MISSIONS.md#server-routes) says when a text is read again; a failed read leaves the shown text and is retried at a newer Mission revision. Closing returns focus to the opening control or panel toggle.
