# Command Palette

The Command Palette (`packages/rune-app/src/shell/command_palette/`) discovers and executes scoped application commands, Settings navigation actions and quick preference toggles using the shared chrome in `crates/rune-theme-codenomad/src/shell/command_palette.rs`.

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

`packages/rune-app/src/shell/command_palette/search.rs` implements bounded ranking over `(FieldRole, &str)` fields (`Primary`, `Alias`, `Secondary`, `Context`) via `PreparedQuery`, `SearchScratch` and `rank_indices`:

- **Empty query**: whitespace-only input returns items in canonical category order with category headings.
- **Category grouping during search**: matching categories are ordered by their highest-ranked result (ties preserve canonical category order), and matches within each category are ordered by rank so every matching category heading appears once and keyboard navigation follows the exact displayed order.
- **Unicode matching**: contiguous matching delegates to Rune Kit's `Fold::for_language(locale)`, `FoldSearcher::find_into` and reusable `FoldScratch` (re-exported from `crates/rune-theme-codenomad/src/shell/command_palette.rs`), providing Unicode full case folding, Turkic dotted/dotless `I`, NFC/NFD equivalence, asymmetric accent folding, ligatures and width normalization with exact source byte ranges.
- **Multi-word matching**: splits on whitespace (AND across tokens, in any order) and boosts matches of the whitespace-collapsed full query without penalizing phrases on negative subsequence scores.
- **Ranking order**: prioritizes `Exact` > `Prefix` > `WordPrefix` > `Substring` > `Subsequence`, and `Primary` (label) > `Alias` (keywords) > `Secondary` (description) > `Context` (category and Settings parent context). Subsequence matching runs only on `Primary` and `Alias` fields and delegates directly to Rune Kit's `score_combobox_match`.
- **Bounds and stability**: raw queries over `MAX_RAW_QUERY_BYTES` (512, checked before trimming), trimmed queries over `MAX_QUERY_BYTES` (256), `MAX_QUERY_CHARS` (128) or `MAX_QUERY_TOKENS` (12), or non-empty queries with no match (including lone combining marks) return empty so activation stays inert. Fields are bounded to `MAX_FIELD_BYTES` (512) on UTF-8 boundaries, and subsequence queries are capped at 64 characters. Ties preserve canonical input order.

## Keyboard, shortcuts and accessibility

- Typing updates the filtered list and `activeDescendant` on the search input without executing any command. Activation requires explicit `Enter` (non-repeat, when focus is outside the close button) or a pointer click on an enabled row.
- When the top search result is a disabled exact match, default selection stays on that row so `Enter` remains inert instead of implicitly running another command.
- `ArrowDown`, `ArrowUp`, `Home`, `End` navigate all visible rows (including disabled rows so their states remain reachable) and suppress stale hover updates under a stationary pointer. Disabled rows stay inert on `Enter` and click.
- Effective shortcuts resolve live through `settings::shortcut_label`, reflect overrides and disabled bindings, and expose assistive metadata through `El::shortcut_hint` while keeping row accessible names independent of the binding.
- Regression coverage lives in `packages/rune-app/src/shell/command_palette/search_tests.rs`, alongside `tests.rs`, `behavior_tests.rs` and `p0_tests.rs`.
