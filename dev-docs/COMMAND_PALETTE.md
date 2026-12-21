# Command Palette

The Command Palette (`packages/rune-app/src/shell/command_palette/`) discovers and executes scoped application commands, Settings navigation actions, quick preference toggles and navigation to already-loaded sessions across open authorized tabs using the shared chrome in `crates/rune-theme-codenomad/src/shell/command_palette.rs`.

## Loaded-session targets

- `packages/rune-app/src/workspace/state/session_targets/` (`mod.rs`, `authorize.rs`, `walk.rs`) provides read-only enumeration (`visit_loaded_session_targets`) and activation-time revalidation (`open_session_target`) over loaded, unarchived sessions belonging to open authorized project tabs in the current window. It reuses `strip::entry_stopped`, `strip::nested_open_tab_directories`, `catalogue::families::{exact_key, path_within_or_equal}` and `Ui::entry_can_change_session` without cloning session lists or issuing network reads.
- Window and per-tab openability guards (`confirmation_blocked`, `busy`, `entry_can_change_session`) are evaluated once per tab during projection and revalidated live at activation time.
- Enumeration skips blank, SideCar, deferred-closing, stopped, unrestored (`cache.is_none()`), `background_only`, unauthenticated, attestation-revoked and server-mismatch tabs, enforces `settings::multi_backend` and host `allows_servers()` for saved servers, and excludes archived sessions (and descendants of archived roots), deleting sessions, local draft IDs and `ses_cn_schedule_*` internal sessions. Roots refused by `root_placed` are not traversed for children, child sessions listed as fallback/linked rows require a complete unarchived non-deleting ancestor chain up to a loaded placed root in the same tab (refusing orphans whose root is unloaded), and each session ID emits at most once per tab.
- Each target carries an opaque `SessionTarget` sharing a lazily allocated `Rc<TabIdentity>` (`tab_key`, `occurrence`, `workspace_id`, `folder`, `backend_id`, `backend_url`, `server_id`) and `Rc<str>` `session_id` so duplicate folder occurrences and identical `ses_…` IDs across distinct servers stay isolated without cloning per-tab metadata per row.
- `open_session_target` revalidates authorization, target identity, placement, non-modal confirmation guards and `hooks::modal_open`, advances `s.notifications.supersede_navigation()`, routes through `tabs::select_destination` and `hooks::launcher_choose_destination`, and protects composer drafts, dirty/pending file editors, detached reader windows (`files::close_clean_docked_preview`) and open confirmations. The Command Palette cancels pending timeline search jumps when navigation succeeds.

## Settings navigation targets

Settings navigation entries dispatch through the existing `settings::open_*` handlers in `packages/rune-app/src/settings/window.rs`, which route to the native Preferences window on desktop (`open_window` -> `view::navigation::apply_requested_section`) and the inline Settings panel on WebAssembly and mobile (`web::navigation::open_section`). Both hosts apply their own unsaved-draft, busy-state and section-support guards.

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

Settings section entries carry `settings.title` as search context and their section label as an alias when the displayed command label differs, so queries combining Settings and section names resolve cleanly without duplicate commands.

## Search and ranking

`packages/rune-app/src/shell/command_palette/search.rs` implements bounded ranking over `(FieldRole, &str)` fields (`Primary`, `Alias`, `Secondary`, `Context`) via `PreparedQuery`, `SearchScratch` and `PreparedQuery::rank_scored`. `packages/rune-app/src/shell/command_palette/targets.rs` is the single ranking and grouping path unifying commands and loaded-session targets (and serves as the `Group` / `EntryId` extension point for future file targets):

- **Empty query**: whitespace-only input returns commands only in canonical category order with category headings.
- **Session targets on non-empty valid queries**: `targets::visible_entries` prepares the query once, scores each command and each borrowed `LoadedSessionCandidate` once, keeps all matching commands intact, and retains up to `MAX_SESSION_RESULTS` (100) highest-ranked sessions across the window in a bounded heap (preserving exact matches and canonical active-tab-first tie order) under a distinct localized `commandPalette.category.sessions` group. Queries containing a `ses_…` token (or exact session ID) promote the session ID to `FieldRole::Primary` and show the ID in the row detail; visible homonyms are detected in one pass and append the ID alongside the disambiguated project/server label.
- **Category grouping during search**: matching groups are ordered by their highest-ranked result (ties preserve canonical order), and matches within each group are ordered by rank so every matching heading appears once and keyboard navigation follows the exact displayed order.
- **Unicode matching**: contiguous matching delegates to Rune Kit's `Fold::for_language(locale)`, `FoldSearcher::find_into` and reusable `FoldScratch` (re-exported from `crates/rune-theme-codenomad/src/shell/command_palette.rs`), providing Unicode full case folding, Turkic dotted/dotless `I`, NFC/NFD equivalence, asymmetric accent folding, ligatures and width normalization with exact source byte ranges.
- **Multi-word matching**: splits on whitespace (AND across tokens, in any order) and boosts matches of the whitespace-collapsed full query without penalizing phrases on negative subsequence scores.
- **Ranking order**: prioritizes `Exact` > `Prefix` > `WordPrefix` > `Substring` > `Subsequence`, and `Primary` (label) > `Alias` (keywords) > `Secondary` (description) > `Context` (category, project/server and Settings parent context). Subsequence matching runs only on `Primary` and `Alias` fields and delegates directly to Rune Kit's `score_combobox_match`.
- **Bounds and stability**: raw queries over `MAX_RAW_QUERY_BYTES` (512, checked before trimming), trimmed queries over `MAX_QUERY_BYTES` (256), `MAX_QUERY_CHARS` (128) or `MAX_QUERY_TOKENS` (12), or non-empty queries with no match (including lone combining marks) return empty so activation stays inert. Fields are bounded to `MAX_FIELD_BYTES` (512) on UTF-8 boundaries, and subsequence queries are capped at 64 characters. Ties preserve canonical input order.

## Keyboard, shortcuts and accessibility

- Typing updates the filtered list and `activeDescendant` on the search input without executing any command or issuing network requests. Activation requires explicit `Enter` (non-repeat, when focus is outside the close button) or a pointer click on an enabled row.
- Selection is pinned by stable `EntryId` (command ID or full `SessionTarget`) on open, query edits, clear and navigation (`Selection::Pinned` / `Selection::Empty`). Async changes under the selection never redirect `Enter` or a click to a different action: if the pinned target disappears, `resolve_selection` returns `None` so `Enter` stays inert, and an empty result stays inert until the user edits the query or navigates.
- When the top search result is a disabled exact match, default selection stays on that row so `Enter` remains inert instead of implicitly running another command.
- `ArrowDown`, `ArrowUp`, `Home`, `End` navigate all visible rows (including disabled rows so their states remain reachable) and suppress stale hover updates under a stationary pointer. Disabled rows stay inert on `Enter` and click.
- Effective shortcuts resolve live through `settings::shortcut_label`, reflect overrides and disabled bindings, and expose assistive metadata through `El::shortcut_hint` while keeping row accessible names independent of the binding.
- Regression coverage lives in `packages/rune-app/src/workspace/state/tests/session_targets.rs`, `packages/rune-app/src/shell/command_palette/target_tests.rs`, `search_tests.rs`, `tests.rs`, `behavior_tests.rs` and `p0_tests.rs`.
