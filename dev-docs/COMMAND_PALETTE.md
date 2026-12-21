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

`packages/rune-app/src/shell/command_palette/search.rs` implements bounded ranking over `(FieldRole, &str)` fields (`Primary`, `Alias`, `Secondary`, `Context`):

- **Empty query**: whitespace-only input returns items in canonical `Category::ORDER` grouping, with category headings shown in `view.rs`.
- **Normalization**: folds case, fullwidth ASCII, common ligatures and diacritics (both precomposed forms and combining marks), and tracks word starts across separators, camelCase and digit transitions.
- **Multi-word matching**: splits on whitespace (AND across tokens, in any order) and also scores the collapsed full query so exact phrases outrank split matches.
- **Ranking order**: prioritizes `Exact` > `Prefix` > `WordPrefix` > `Substring` > `Subsequence`, and `Primary` (label) > `Alias` (keywords) > `Secondary` (description) > `Context` (category and Settings parent context). Subsequence matching runs only on `Primary` and `Alias` fields and delegates directly to `rune_kit::headless::score_combobox_match` via `rune_theme_codenomad::shell::command_palette::score_subsequence`.
- **Bounds and stability**: queries over `MAX_QUERY_CHARS` (160) or `MAX_QUERY_TOKENS` (12) return empty; fields are folded up to `MAX_FIELD_CHARS` (256); subsequence input is capped at 64 characters. Ties preserve canonical input order.
- **Local provider reuse**: `PreparedQuery` and `rank_indices` score arbitrary local items (such as sessions) by mapping their fields to `FieldRole`. Workspace file path ranking stays on the server's dedicated path ranker.

## Keyboard, shortcuts and accessibility

- Typing updates the filtered list and `activeDescendant` on the search input without executing any command. Activation requires explicit `Enter` (non-repeat, when focus is outside the close button) or a pointer click on an enabled row.
- `ArrowDown`, `ArrowUp`, `Home`, `End` navigate all visible rows (including disabled rows so their states remain reachable) and suppress stale hover updates under a stationary pointer. Disabled rows stay inert on `Enter` and click.
- Effective shortcuts resolve live through `settings::shortcut_label`, reflect overrides and disabled bindings, and expose assistive metadata through `El::shortcut_hint` while keeping row accessible names independent of the binding.
- Regression coverage lives in `packages/rune-app/src/shell/command_palette/search_tests.rs`, alongside `tests.rs`, `behavior_tests.rs` and `p0_tests.rs`.
