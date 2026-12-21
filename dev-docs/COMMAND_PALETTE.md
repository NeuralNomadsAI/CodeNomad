# Command Palette

The Command Palette (`packages/rune-app/src/shell/command_palette/`) discovers and executes scoped application commands, Settings navigation actions, quick preference toggles, navigation to already-loaded sessions across open authorized tabs and on-demand Workspace file-path lookup for the active checkout using the shared chrome in `crates/rune-theme-codenomad/src/shell/command_palette.rs`.

## Loaded-session targets

Search for `ses_shared_42` in the [palette fixture](../packages/rune-app/src/shell/command_palette/target_tests.rs).
Two conversations named **Deploy** share that ID and the path `/repo`.
One belongs to the home server, the other to **Studio**. Select the Studio
row with the arrow keys. Its target identifies `tab-1`.

1. **Find both rows.** [`visit_loaded_session_targets`](../packages/rune-app/src/workspace/state/session_targets/mod.rs)
   visits the active tab first, then the remaining tabs in strip order.
   It borrows loaded sessions in this window without fetching history.
   The [session walk](../packages/rune-app/src/workspace/state/session_targets/walk.rs)
   emits each ID at most once **per tab**. Each `SessionTarget` pairs the
   session ID with a shared `TabIdentity` for that occurrence.
2. **Revoke access before Enter.** When Studio fails attestation, only
   the home row remains. `resolve_selection` finds no match for the pinned
   target. **Enter** leaves the palette open, `tab-0` active and the
   notification navigation ticket unchanged.
3. **Compare a successful switch.** In the [workspace fixture](../packages/rune-app/src/workspace/state/tests/session_targets.rs),
   both servers have `ses_shared_01`. Opening Studio selects `tab-1`.
   [`matches_target`](../packages/rune-app/src/workspace/state/session_targets/authorize.rs)
   checks the tab key and occurrence, workspace, folder, backend ID and URL,
   and server ID. `open_session_target` checks admission before advancing
   the ticket and again after `tabs::select_destination`. It then calls
   `launcher_choose_destination`. On success the [palette dispatcher](../packages/rune-app/src/shell/command_palette/mod.rs)
   cancels any pending timeline search jump.

### What happens to unsaved work?

In the same workspace fixture, open `/fixture` twice. Both tabs contain
`ses_dup_01`. Leave a draft and an edited file in `fixture #1`, choose
`fixture #2`, then return to the first tab. The draft and edits survive.
Revealing the active session closes a clean docked preview and preserves
a detached reader or an edited file.

Compare an open discard confirmation. The fixture captures `ses_beta_01`
before the confirmation opens. Activation then stops on `tab-0` before
the ticket changes. Archiving the destination or requiring sign-in after
capture also blocks the saved target.

### When a row is missing

- Check `authorized_tab` for blank, SideCar, closing, stopped, unrestored,
  background-only or unauthenticated tabs, a mismatched server or revoked
  attestation. Saved servers require `settings::multi_backend` and host
  `allows_servers()`.
- Check `root_placed` and nested open directories. A linked child needs a
  complete chain of loaded, unarchived ancestors up to an admitted root
  in that tab. The walk skips deleting sessions, local drafts and
  `ses_cn_schedule_*` carriers.
- For a **visible but disabled** row, check the window and tab guards.
  At the unconfirmed draft limit the fixture can still reveal `ses_dup_01`
  in the active tab, while switching to `ses_other_target` is blocked.

## Workspace file-path targets

Search for `sstrf` in the [file-search fixture](../packages/rune-app/src/shell/command_palette/file_tests.rs) with the Files panel hidden and no active session on worktree `wt-a`, or trace `foo.rs` across a switch from `wt-a` to `wt-b`.

1. **Resolve the exact checkout.** [`workspace_path_target`](../packages/rune-app/src/files/path_search.rs) and borrowed [`workspace_path_matches`](../packages/rune-app/src/files/path_search.rs) bind the active occurrence's selected Workspace checkout without falling back to the repository root, sharing host and saved-server checks with session targets through [`Launcher::authorizes_active_backend`](../packages/rune-app/src/launcher/projects.rs). Detaching a worktree session clears `backend.session_directory` in [`files::Ui::detach_session`](../packages/rune-app/src/files/ui.rs) so `session_checkout` does not remain pending.
2. **Fetch on demand without listing fallback.** [`files.rs`](../packages/rune-app/src/shell/command_palette/files.rs) caches query validation on edits and composition end so steady-state `poll` revalidates by borrow without reallocating, debounces typing by 150 ms, and issues `Backend::prompt_files(directory, query)` (`GET /files/search`) on `Reads::visible` with `cancellable`. Empty, `.`/`./`, trailing-`/`, out-of-bounds and IME-composing queries skip reads; close, query edits, target changes and auth loss cancel any pending read and clear results.
3. **Preserve server order and read identity.** `WorkspacePathTarget::filter_matches` excludes directories, protected `.git` segments and non-previewable paths (including backslashes on POSIX) while keeping server order (up to 100 entries). Each settled batch stamps a monotonic non-reusable token and shared `Rc<WorkspacePathTarget>` into `FileTarget` (`EntryId::File(FileTarget)`) under trailing `Group::Files` (`commandPalette.category.files`), rendering file labels and directory descriptions with `literal_direction()` in RTL locales while leaving other groups untouched.
4. **Stay inert across checkouts and protect reader state.** Switching from `wt-a` to `wt-b` under the same query produces a distinct `FileTarget` token, so `Enter` on an older pinned selection and clicks on stale `wt-a` rows remain inert while `wt-b` stays navigable. [`open_workspace_path`](../packages/rune-app/src/files/path_search.rs) revalidates identity, leaves an already-open target in place, and shares [`reader_transition_blocked`](../packages/rune-app/src/files/mod.rs) with `close_clean_docked_preview` to block replacing the reader during `Editor::pending()` (`Intent::Checking`), reader IME composition, confirmations and desktop detach/redock transitions (`document_window.pending`).

## Settings navigation targets

Settings navigation entries dispatch through `settings::open_*` and `settings::open_palette_section` in `packages/rune-app/src/settings/window.rs`, which route to the native Preferences window on desktop (`open_window` -> `view::navigation::apply_requested_section`) and the inline Settings panel on WebAssembly and mobile (`web::navigation::open_section`). Both hosts apply their own unsaved-draft, busy-state and section-support guards.

| Command ID | Handler | Section | Availability / capability guard | Shortcut ID |
| --- | --- | --- | --- | --- |
| `open-settings` | `settings::open_preferences` | Default / active | Workspace or bound backend | None |
| `open-notification-settings` | `settings::open_notifications` | `Section::Notifications` | Workspace or bound backend | None |
| `open-voice-settings` | `settings::open_voice` | `Section::Voice` | Workspace or bound backend | None |
| `open-remote` | `settings::open_remote` | `Section::Remote` | Workspace or bound backend, and `shell::host_supports_remote_control` (checked in both collection and execution) | None |
| `open-providers` | `settings::open_providers` | `Section::Providers` | Workspace or bound backend | None |
| `open-sidecars` | `settings::open_sidecars` | `Section::SideCars` | Workspace or bound backend | None |
| `switch-to-info` | `settings::open_opencode` | `Section::OpenCode` | Workspace or bound backend; disabled without `opencode-admin` | `switch-to-info` |
| `open-about` | `shortcuts::open_about` (`settings::open_info`) | `Section::Info` | Always available | `open-about` |
| `settings-conversation` | `settings::open_palette_section` | `Section::Conversation` | Non-empty search only (`QueryParse::Ready`), workspace or bound backend, and `settings::can_open_palette_section` | None |
| `settings-hotkeys` | `settings::open_palette_section` | `Section::Shortcuts` | Non-empty search only (`QueryParse::Ready`), workspace or bound backend, and `settings::can_open_palette_section` | None |
| `settings-missions` | `settings::open_palette_section` | `Section::Missions` | Non-empty search only (`QueryParse::Ready`), workspace or bound backend, and `settings::can_open_palette_section` | None |
| `settings-stats` | `settings::open_palette_section` | `Section::Stats` | Non-empty search only (`QueryParse::Ready`), workspace or bound backend, and `settings::can_open_palette_section` (`service-usage` on the `Target::capture_backend` / `prefs.backend` target, revalidated in collection and execution) | None |
| `settings-advanced` | `settings::open_palette_section` | `Section::Advanced` | Non-empty search only (`QueryParse::Ready`), workspace or bound backend, and `settings::can_open_palette_section` | None |

Settings section entries carry `settings.title` as search context and their section label as an alias when the displayed command label differs, so queries combining Settings and section names resolve cleanly without duplicate commands. The five search-only entries come from the opaque `settings::PaletteSection::ALL` list (`packages/rune-app/src/settings/responsive.rs`), are appended in `targets::visible_entries_for_query` only on `QueryParse::Ready` via `commands::collect_search_settings_sections(s, query)`, keep the empty-query catalog unchanged, and leave `HostSupport`-gated **Servers** and **Config Files** outside this direct search set.

## Search and ranking

`packages/rune-app/src/shell/command_palette/search.rs` implements bounded ranking over `(FieldRole, &str)` fields (`Primary`, `Alias`, `Secondary`, `Context`) via `PreparedQuery`, `SearchScratch` and `PreparedQuery::rank_scored`. `packages/rune-app/src/shell/command_palette/targets.rs` is the single ranking and grouping path unifying commands, loaded-session targets and trailing Workspace file targets:

- **Empty query**: whitespace-only input returns commands only in canonical category order with category headings.
- **Session and file targets on non-empty valid queries**: `targets::visible_entries` prepares the query once, scores each command and each borrowed `LoadedSessionCandidate` once, keeps all matching commands intact, retains up to `MAX_SESSION_RESULTS` (100) highest-ranked sessions across the window in a bounded heap (preserving exact matches and canonical active-tab-first tie order) under `commandPalette.category.sessions`, and appends live validated matches from `files::FileSearch` under `Group::Files` (`commandPalette.category.files`) at the end in exact server order. Queries containing a `ses_…` token (or exact session ID) promote the session ID to `FieldRole::Primary` and show the ID in the row detail; visible homonyms are detected in one pass and append the ID alongside the disambiguated project/server label.
- **Category grouping during search**: matching command and session groups are ordered by their highest-ranked result (ties preserve canonical order), matches within each group are ordered by rank, and `Group::Files` always trails at the end in server order so every matching heading appears once and keyboard navigation follows the exact displayed order.
- **Unicode matching**: contiguous matching delegates to Rune Kit's `Fold::for_language(locale)`, `FoldSearcher::find_into` and reusable `FoldScratch` (re-exported from `crates/rune-theme-codenomad/src/shell/command_palette.rs`), providing Unicode full case folding, Turkic dotted/dotless `I`, NFC/NFD equivalence, asymmetric accent folding, ligatures and width normalization with exact source byte ranges.
- **Multi-word matching**: splits on whitespace (AND across tokens, in any order), prefers contiguous matches over fuzzy subsequences (including contiguous label/alias plus description/context combinations ahead of fuzzy primary/alias subsequences), and boosts contiguous matches of the whitespace-collapsed full query while using full-query subsequence scores only as a non-negative order tie-breaker.
- **Ranking order**: prioritizes `Exact` > `Prefix` > `WordPrefix` > `Substring` > `Subsequence`, and `Primary` (label) > `Alias` (keywords) > `Secondary` (description) > `Context` (category, project/server and Settings parent context). Subsequence matching runs only on `Primary` and `Alias` fields and delegates directly to Rune Kit's `score_combobox_match`.
- **Bounds and stability**: raw queries over `MAX_RAW_QUERY_BYTES` (512, checked before trimming), trimmed queries over `MAX_QUERY_BYTES` (256), `MAX_QUERY_CHARS` (128) or `MAX_QUERY_TOKENS` (12), or non-empty queries with no match (including lone combining marks) return empty so activation stays inert. Fields are bounded to `MAX_FIELD_BYTES` (512) on UTF-8 boundaries, and subsequence queries are capped at 64 characters. Ties preserve canonical input order.

## Keyboard, shortcuts and accessibility

- Typing updates the filtered list and `activeDescendant` on the search input without executing any command; non-empty valid queries schedule a debounced, cancellable Workspace file-path read for the active checkout. Activation requires explicit `Enter` (non-repeat, when focus is outside the close button) or a pointer click on an enabled row.
- Selection is pinned by stable `EntryId` (command ID, full `SessionTarget`, or identity-bound `FileTarget`) on open, query edits, clear and navigation (`Selection::Pinned` / `Selection::InitialEmpty(generation)` / `Selection::Empty`). Async changes under the selection never redirect `Enter` or a click to a different action: a pinned target stays pinned when late file results arrive, if the pinned target disappears or belongs to a superseded checkout/read token `resolve_selection` returns `None` so `Enter` stays inert, and `Enter` pressed while file results are still pending or not yet displayed stays inert without replay. When a query starts with no command or session matches (`Selection::InitialEmpty(generation)`) and only `Group::Files` arrives for that exact query generation, `view.rs` mounts a results-token-keyed `layout_probe` whose `on_mount` callback verifies scope, query generation and live first file in O(1) and promotes selection to that first `FileTarget` without changing search field focus or recomputing all entries.
- When the top search result is a disabled exact match, default selection stays on that row so `Enter` remains inert instead of implicitly running another command.
- `ArrowDown`, `ArrowUp`, `Home`, `End` navigate all visible rows (including disabled rows so their states remain reachable) and suppress stale hover updates under a stationary pointer. Disabled rows stay inert on `Enter` and click.
- Effective shortcuts resolve live through `settings::shortcut_label`, reflect overrides and disabled bindings, and expose assistive metadata through `El::shortcut_hint` while keeping row accessible names independent of the binding.
- Regression coverage lives in `packages/rune-app/src/workspace/state/tests/session_targets.rs`, `packages/rune-app/src/files/path_search/tests.rs`, `packages/rune-app/src/shell/command_palette/target_tests.rs`, `file_tests.rs`, `search_tests.rs`, `tests.rs`, `behavior_tests.rs` and `p0_tests.rs`.
