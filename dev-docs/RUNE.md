# Rune application

`packages/rune-app` builds `codenomad-rune` for Windows, macOS, Linux, WebAssembly and iOS, and an Android library for the APK. `crates/codenomad-client` owns the shared HTTP, SSE and WebSocket API client for `codenomad-rs`.

## Code style

- Organize Rust by domain, with state and actions separate from views. Keep test probes in test-only modules, fixtures or separate targets.
- Use plain functions and data. Reuse Rune Kit, Rune, the standard library and existing CodeNomad code before adding abstractions. Prefer short code and explain non-obvious decisions; require a concrete second caller before abstracting a local pattern.
- Network, disk and user inputs need bounded validation and an actionable error state. Never `unwrap` or `expect` them.
- Fix a shared bug at its owning boundary. Use the smallest change that preserves the complete behavior.

## UI rules

Finish scrollable viewports with `Layout::hover_scrollbar` (vertical) or `Layout::hover_scrollbars_xy` (both axes) after attaching their keys, children and scroll observers. Inside `crates/rune-theme-codenomad`, use `layout::scroll_bar_style()` for Kit controls, with `.horizontal()` for horizontal-only viewports. The history and session list use `thin_scroll_bar`, the timeline has its own rail, and tabs use their top lane. Markdown code blocks use `MarkdownStyle::code_scroll_bar` with `layout::scroll_bar_style()`; Markdown tables require both `table_scroll_bar` and a measured `text_width`.

1. Style values live in `crates/rune-theme-codenomad` (`assets/theme.json`, `assets/palettes.json`, `src/shell.rs`). `crates/rune-style-policy` enforces the style boundary across `packages/rune-app/src/` (raw style APIs, UFCS/alias/macro bypasses, builder dimension overrides and low-level theme escapes). Responsive layout thresholds live in `packages/rune-app/src/breakpoints.rs`.
2. Assemble public Rune Kit components or shared CodeNomad controls. Set visual options and actions before `build(kit)`; keep the callback scoped to its captured screen and keep disabled controls inert. Never restyle a built control for one screen. A genuine variation belongs in the shared component.
3. Build general text inputs and text areas on `field_kit` (`layout::field`, `layout::literal_field`, `layout::hinted_field`, `layout::hinted_literal_field`, `layout::textarea`, `layout::hinted_textarea`, or `settings::text_field` / `settings::tracked_text_field`) so every field shares the `surface-field` background, border, inset focus ring and square corners. Build search and filter rows with `crates/rune-theme-codenomad/src/search_field.rs` (`SearchField::boxed` for standalone bordered fields, `SearchField::row` for full-bleed floating/popover search bands) using `FieldSize` tiers (`Compact`, `Regular`, `Prominent`), optional leading icon, `window_control::close_button(CloseKind::Clear, ...)` clear button, status / prev-next navigation, and filter-toggle or trailing slots; the document reader search bar uses `rune_kit::FindBar` on `field_kit` in `crates/rune-theme-codenomad/src/document_reader/toolbar.rs`. Use `code_kit` in `crates/rune-theme-codenomad/src/document_reader/editor.rs` (`surface-inset`, `source_font`, `ty.mono`, seamless inset gutter tokens and source padding) for read-only and editable source views and config-file editors. Reading surfaces use the canvas role.
4. Localize accessible names, labels and descriptions in every catalogue. Expose role and state on interactive elements, keep disabled menu entries reachable where they carry explanations, and give confirmation dialogs an explicit initial focus.
5. Build icon-only controls with `crates/rune-theme-codenomad/src/icon_button.rs`. Use **Action** for one-shot commands, **Toggle** for value and favorite (checked/pressed) or disclosure (expanded), and **Selection** for the current item in an exclusive group (option, radio, tab or tree item). Keep visual emphasis independent of accessible state. Select the shared `IconButtonProfile` matching the control's surface and role (`RowInline`, `Compact`, `CompactBordered`, `Toolbar`, `CanvasToolbar`, `ControlToolbar`, `Header { touch }`, or `Window`) so comparable actions share target size, glyph scale, surface chrome, focus ring and touch scaling everywhere. Geometry, RTL mirroring and hover-group reveal are orthogonal options. Info actions open a pinned tip or the relevant help section on activation.
6. Build text buttons and inline link-like buttons with `crates/rune-theme-codenomad/src/button.rs`. Use `ButtonVariant::Primary` for the main action (submit, create a pairing link, report a bug), `Secondary` for default bordered commands (with `ButtonSurface::Canvas` or `Outline` where resting on a canvas toolbar or status bar), `Ghost` for borderless actions, `Danger` for destructive commands and confirmations, and `Link` for inline accent actions or navigation links (`navigation_link(true)` sets `role="link"`). Primary actions and the interactive **Open** badge in Recent tabs use the palette's solid accent in both appearances. Height tiers follow `ControlSize` with square corners, shared focus rings, Enter/Space activation (Enter only for navigation links), and inert disabled states (or `focusable_when_disabled(true)` for focusable `aria-disabled` controls). Lay out dialog and confirmation footers with `button::modal_footer` or `button::confirm_footer` (cancel leading, primary or destructive action trailing), and mount centered confirmations through `layout::confirmation`, `layout::confirmation_danger` and `layout::confirmation_with_danger`.
7. Elements with the same function or icon use the same shared component everywhere. `favorite_star` uses a normal outline when inactive and an accent fill on the star when active; the button background stays the same. Disclosure chevrons indicate expansion by rotation alone. Sessions and Missions share the tree expander, including descendant status and **Mark as read**; other disclosures use `disclosure`. All dropdown selects, searchable comboboxes and anchored pickers build on `crates/rune-theme-codenomad/src/select/` and the shared `popup_list.rs` helper over `rune_kit::headless::Listbox`: field triggers share `surface-control` fill, a 1px inset `border-base` ring, the rotating `disclosure::selector_chevron` and unified focus/hover/disabled states (keeping disabled triggers with explanations reachable via `disabled_reason`); composer bar selectors share the compact inline trigger; open listboxes share the `surface-overlay` frame, scroll viewport, `menu-item-selected-bg` / `menu-item-hover-bg` option rows, Escape/outside dismissal with focus return, and closed arrow stepping where enabled.

Shared dialogs and comboboxes supply localized close/search labels. Standalone select pickers support stepping while closed. Shared `tabs/scroll.rs` provides horizontal scrolling and drag-reorder for project and right-panel tabs via Rune's `El::scroll_x_wheel`, Rune Kit's `RovingFocus`, `landing_slot_along`, `AutoScrollConfig`/`compute_auto_scroll_axis` with `Tx::drag_repeat_after`, and the top overlay `ScrollBar`; dragged tabs follow the pointer while siblings make room. Preserve the project tab's close slot while close is blocked. Status-section reorder (`status_panel/section_drag.rs`) shares `SectionDragState` and `status_sections_viewport` for the out-of-flow insertion preview, floating header ghost, mid-drag scroll sync, and Rune's `DragAutoScroll::on_pointer_drag`.

Shared menu and window primitives live under `crates/rune-theme-codenomad/src/` (`action_menu/`, `layout.rs`, `output_window.rs`). Build all in-window `…` overflow triggers and anchored action menus with `action_menu::MenuTrigger` (`compact` and `toolbar` sizes, built on `IconButton::disclosure` with `HasPopup::Menu` and `controls`) and `action_menu::{view, trigger_view, surface, item_row, item_icon}`. Menu state lives outside a virtual row. Pointer-opened menus focus the group and keyboard openings focus the first or last item according to direction; closing restores focus only if the closing menu still owns it. Disabled items stay focusable and inert so their explanations remain reachable. Keep `Cx::web_focus()` in the shared render path (`theme_context.rs` via `layout::render`) so ordinary pressable controls can take focus without `.focusable(true)`. Rune's keyboard focus and the web accessibility mirror are distinct paths; qualify both.

Use `window_control::close_button` for an X. Choose the surface, toolbar, project-tab, field-clear or item-dismiss variant and pass its localized action label for both the accessible name and tooltip. Put utility and preview closes at the trailing edge of the top toolbar, except for enlarged attachments where Rune Kit owns the zoom bar and close action. Close and Danger icons use neutral ink at rest, then `text-on-error` ink over the palette's `status-error` fill at 65% opacity on hover and 100% on press. Enter (including Shift+Enter) and Space activate the X; Escape belongs to the surface.

Use `info_trigger` (`tip`, `structured_tip`, `link`) for Info (`i`) triggers everywhere (Settings, Status, Missions and Launcher). All variants share the 12 px `INFO` vector glyph, 20 px desktop / `TouchTarget` touch sizing, neutral ghost hover treatment without rollover tooltips, and Enter/Space activation; pinned tips expose disclosure state (`expanded`) with neutral fills, anchor Rune's shared `HelpLook` tooltip to the `INFO` glyph via `El::help_anchor` and `El::help_open`, and dismiss on Escape or focus loss, while help links use plain `Action`. Inside Status panel overlay scopes, pinned tips anchor a scrollable overlay outside the scroll clip; rich timeline preview tooltips stay separate (`timeline/preview.rs`).

`crates/rune-theme-codenomad/src/theme_context.rs` installs appearance, touch-control mode, product-default palette override and active built-in/custom palette through Rune's `Cx::provide` subtree context (`Provided<ThemeScope>`) together with Rune Kit's `KitCx::with_kit` (`KitTheme`) and shared `Cx::help_look` (`layout::tooltip_look`) on every window render (`layout::render`, `layout::render_with_dark`, `settings::render`). Deferred virtual-row builders inherit the provided scope automatically, while closure-scoped overrides (`with_appearance`, `with_touch_controls`, `with_source_palette`, `palettes::with_resolved`) are available for callers without `Cx` and propagate into virtual rows when active. On Windows, macOS and Linux, `layout::fix_control_sizes` keeps the pointer sizes: a tap on a touch screen must not lay the window out again. Size controls with `layout::touch_controls` or `layout::touch_sizes`; ask `s.shell.touch()` only for what a finger cannot do, such as hover or type.

Use `selection_controls` (`crates/rune-theme-codenomad/src/selection_controls/`) for every switch, checkbox and radio control. `Switch` wraps `rune_kit::Switch` with capsule tracks and circular thumbs (`Regular` for lone settings, `Compact` for dense status rows; `Accent` or `Success` tone for plain plugins). `Checkbox` uses `rune_kit::Checkbox::hide_label` for standalone cells and `rune_kit::headless::Checkbox` for composed rows. Both share square `16×16` indicators (`kit.radius.sm`), checked accent fill with palette-derived white/black ink (`text-on-accent`, and `text-on-success` for green `Switch` thumbs), high-contrast unchecked contour, and `locked(true)` when a non-toggleable row must keep keyboard focus for reordering. `Radio` and `RadioGroup` wrap `rune_kit::headless::RadioItem` and `RadioGroup` with circular `16×16` indicators (`8×8` inner dot), roving arrow navigation for instant-select groups, and individual `Radio` items where arrow keys must not commit changes. All three activate on pointer click, Space and Enter, expose `switch`, `checkbox` or `radio` roles and checked/disabled states, and expand standalone hit targets to `TouchTarget` in touch mode.

Use `ButtonSkin` for button-local surface and ink changes. The title bar uses `Menu::modal(false)` so pointer hover reaches adjacent triggers while outside presses dismiss. Status sections use `resolve_pointer_target_with_policy` with `EdgeBand(0.0)` on stationary slots, so crossing a header suffices to move past an expanded section.

Shared chips, status dots, empty states, feedback banners and loading indicators live under `crates/rune-theme-codenomad/src/`: `chip.rs` (`Chip`, `ChipTone`, `status_badge`, `metadata`, `section_counter`, `metric`) renders pill tags, semantic status badges, counters and token chips using `Length::ChipRadius` (keeping square corners for control-surface badges like the launcher's open-project badge); `status_dot.rs` (`StatusDot`, `DotTone`, `ServiceDot`, `service`) renders round semantic status dots (6 px compact inside list pills, 8 px standard for services, connections, tabs and launcher rows); `empty_state.rs` (`EmptyState`, `branded`) and `feedback.rs` (`Feedback`, `FeedbackTone`, `inline_error`, `inline_status`, `inline_alert`, `error_banner`, `retry_row`, `retry_block`, `empty_box`, `note_box`) render square-cornered inline errors, callouts, banners, retry rows and empty states with `role("alert")` for errors/urgent notices and `role("status")` for empty/informational states; `loading.rs` (`LoadingIndicator`, `LoaderSize`, `status`, `card`, `conversation_skeleton`) shares the rotating `icons::LOADER_CIRCLE` spinner, inset loading cards and conversation skeleton.

Shared cards, section headers and utility window frames live under `crates/rune-theme-codenomad/src/`: `card.rs` (`Card`, `CardSurface`, `CardBorder`, `CardPadding`, `framed`) renders square-cornered containers keyed by semantic surface role (`Canvas`, `Inset`, `Code`, `Secondary`, `Overlay`, `Transparent`) with `border-base` or role-specific separators and normalized padding across Settings, Status, provider usage, launcher, Missions, transcript tool/reasoning/patch/system cards, previews and shell/log panes; `section_header.rs` (`SectionHeader`, `HeaderScale`, `heading_text`) shares card, compact, service, label, launcher and category heading typography with optional leading controls or icons, inline `info_trigger` controls and right-aligned status text, `Chip` counters or actions; `window_frame.rs` (`UtilityHeader`, `HeaderSurface`, `WindowFrame`, `WindowElevation`, `ModalWidth`, `centered_backdrop`, `mount_sized_dialog`) renders dialog, panel and floating utility frames with `role("dialog" | "alertdialog" | "region")`, `surface-overlay` fills, shared scrim backdrops, responsive modal widths (`ModalWidth`) and `window_control::close_button` at the trailing edge of the existing top toolbar. Quota progress bars in `provider_usage.rs` use `rune_kit::Progress::new(Some(ratio))` with `.height(...)`, `.color(...)` and `.track_color(...)` for per-bar threshold fill color and track height, setting headerless accessible names via `.build(k).label(...)`.

Build selectable and clickable list rows and their trailing hover/focus action strips with `crates/rune-theme-codenomad/src/list_row/` (`ListRow`, `selectable_row_shell`, `RowRole`, `RowSelection`, `RowFocusRing`, `RowDivider`, `RowActions`, `RowActionReveal`, `row_action`, `row_favorite`, `row_overflow_trigger`, `row_title`, `row_literal`). Enclosing rows enable `hover_group()` so trailing `RowActions` reveal automatically on pointer hover and keyboard focus-within, stay visible at rest (`RowActionReveal::Always`) for touch layouts, active pinned actions and open overflow menus, keep disabled inline actions focusable with their explanations, and share inset focus rings, hairline dividers, truncation and `IconButtonProfile::RowInline` sizing across sessions, workspace files, Git changes and history, worktrees, launcher lists, Missions, history search, notifications and Settings lists.

The main window registers a fallback for popup menus the native platform delegates (`packages/rune-app/src/platform/titlebar.rs`). `shell/render.rs` appends it to the shell overlays on Linux. On Android and iOS, `settings/appearance.rs` places it above Settings and sign-in, outside the safe-area wrapper so it uses window coordinates.

## Deletion dialog actions with a long title

Open a session deletion dialog for a long session title in a small viewport. Both **Cancel**
and **Delete** stay inside the viewport, respond to pointer and keyboard input, and keep focus
and assistive controls inside the modal:

1. **Layout bounds.** [`request_delete`](../packages/rune-app/src/shell/session_actions/actions.rs)
   (and `request_bulk_delete`) opens `DeleteDialog` with `input_scope`, label, optional
   favorite-child warning and `return_focus`, then calls `tx.focus_when_shown(theme::DELETE_CANCEL, true)`.
   [`shell/render.rs`](../packages/rune-app/src/shell/render.rs) passes bounds to
   [`session_actions::measure`](../packages/rune-app/src/shell/session_actions/mod.rs) and mounts
   [`session_actions::overlay`](../packages/rune-app/src/shell/session_actions/dialogs.rs).
   [`delete_dialog`](../crates/rune-theme-codenomad/src/shell/dialogs.rs) clamps width via
   [`clamped_modal_width`](../crates/rune-theme-codenomad/src/window_frame.rs) to
   `(vw - inset * 2.0).clamp(0.0, 440.0)` (fallback `1400.0`), caps height at `vh * 0.8`
   (fallback `900.0`), wraps text with `.wrap_anywhere()` inside a `.min_h(0.0).shrink().scroll(...)`
   body, and places [`confirm_footer`](../crates/rune-theme-codenomad/src/button.rs) (`.flex_wrap()`,
   Cancel leading, Delete trailing) in `WindowFrame::footer` outside the scroll area.
2. **Keyboard, focus and cancellation.** [`render_with_scope`](../crates/rune-theme-codenomad/src/theme_context.rs)
   calls `cx.web_focus()` and `DELETE_CANCEL` sets `.autofocus(true)`, so immediate `Enter` or
   `Space` activates Cancel via [`Button`](../crates/rune-theme-codenomad/src/button.rs) and
   `cancel_delete` restores `return_focus` through `tx.return_focus`. [`shell::keys`](../packages/rune-app/src/shell/mod.rs)
   routes bare `Escape` to [`session_actions::handle_key`](../packages/rune-app/src/shell/session_actions/dialogs.rs),
   which swallows it; [`centered_dialog`](../crates/rune-theme-codenomad/src/window_frame.rs) mounts
   `role = "alertdialog"` with `close = None`, leaving backdrop clicks inert. Changing `input_scope`
   dismisses the dialog on [`poll`](../packages/rune-app/src/shell/session_actions/poll.rs) without deleting.
3. **Witness coverage and limits.** In [`dialogs.rs`](../crates/rune-theme-codenomad/src/shell/dialogs.rs),
   `delete_session_keeps_both_actions_reachable_with_a_long_title` formats `"Alpha ".repeat(250)` in
   a `320 × 360` viewport, asserts both button rects fit inside it, and clicks both centers
   (pointer clicks and geometry only; keyboard focus and AccessKit checks live in the sibling tests).
   `modal_dialogs_trap_window_and_modal_scope_isolates_host_only` checks whole-window `Tab` trapping,
   outside-click blocking and AccessKit hiding against `El::modal_scope("dialog-host")`. In
   [`dialogs_and_expansion.rs`](../packages/rune-app/src/shell/session_actions/tests/dialogs_and_expansion.rs),
   `rename_respects_escape_and_ime_and_delete_ignores_escape_and_scope_change_dismisses` compares
   rename `Escape` dismissal against delete ignoring `Escape` and closing on scope change, and
   `debug_shell_parent_delete_warns_for_favorite_child` checks `sessionList.favorite.deleteWarning`
   in `rt.accessibility_json()`.

## Tests

- Use `#[test]` and the standard Rust harness through the same entry points as callers; reuse fixtures. For data loss, admission, parsing or transactional bugs, start with a test that fails without the fix. Assert behavior such as keyboard focus or error recovery rather than implementation shape; rework brittle tests around the behavior.
- Inspect real rendered captures with the same data at applicable desktop and phone widths. Use structure assertions for semantic behavior such as role or focus, and captures for appearance.
- `packages/rune-app/fixtures/` contains integration harnesses; [`scripts/rune/QUALIFICATION.md`](../scripts/rune/QUALIFICATION.md) lists commands. Use isolated `trial-*` profiles and owned processes without modifying installed profiles, user sessions or the shared OpenCode daemon. Gate synthetic scenes and probes compiled into Rune behind `test-support`. The connected browser launcher fixture requires the default product bundle (`testSupport: false`). Keep execution evidence with CI or ignored output.
- For offscreen file reader qualification, build `codenomad-rune` with `--features test-support` and run it with `--gallery-reader --tree <tree.json> --snap <image.png>`. Set `RUNE_READER_CASE` to `source` (default), `tree`, `error` or a filename from `packages/rune-app/tests/fixtures/reader-content.json`; `RUNE_READER_LOCALE` selects a supported locale (default `en`).

## Platform

Shared code uses asynchronous reads and sends; isolate blocking desktop work and capabilities in `packages/rune-app/src/platform/`. Android and iOS share the touch shell and connect to a remote server. Android uses `--example android --features android` with the Kotlin/Gradle host (`scripts/rune/bundle-android.mjs`); iOS uses the native executable (`scripts/rune/bundle-ios.sh`). See [platform packaging](../BUILD.md) and [browser/mobile qualification](RUNE_WEB.md).

Windows setup (`crates/codenomad-rune-setup`) unpacks the embedded installation per user. `crates/codenomad-windows-install` registers the Start menu and Apps & features entries and handles `--uninstall`; only the registered installation owns those entries. The updater (`crates/codenomad-desktop-updater`) verifies the detached `latest-rune.json` signature and requires an artifact SHA-256 for stable desktop releases and every Android update. Desktop prereleases skip detached manifest verification and can omit the hash. Every staged artifact is verified with minisign, and any listed SHA-256 is checked. Supported desktop installations and release-signed Android builds can stage in-place updates. See [desktop updates](TAURI_UPDATER.md#rune).

`preview/mod.rs` selects WebView2, WKWebView, WebKitGTK or Android WebView via `crates/codenomad-desktop-webview`, or the sandboxed iframe on Web. Desktop `preview/native_browser_bridge/` handles agent browser actions. Desktop and Web also have element comment inspection. `panel_scripts/` uses `crates/codenomad-panel-script` for permission-scoped JavaScript/TypeScript panels. See [browser automation](BROWSER_AUTOMATION.md) and [panel extensions](PANEL_EXTENSIONS.md).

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

`shell/notifications/` routes screen bubbles, the 50 newest history notices and system delivery independently. System notices qualify events for bound root conversations and pending requests, deduplicate per server/conversation/event, respect permission and focus, and revalidate the destination on activation. A notification click is consumed once. Windows taskbar, macOS Dock, Linux LauncherEntry and the browser favicon project unread history. See [Settings](SETTINGS.md).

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

- The [tree](FILES_PANEL.md#large-inventories) and [central reader](FILES_PANEL.md#central-reader) have independent visibility and demand. Tree suspension cancels obsolete reads. Native ICU and browser Intl preserve input order on ties. A failed refresh retains the last complete listing.
- File previews, Git diffs and Mission readers share the central region. Status and history use the platform's [shared read budget](CACHE_REFRESH_CONVENTIONS.md#implementations-and-limits); preview and diff reads have a separate slot through decode or cancellation.
- [Row actions](../packages/rune-app/src/files/view/actions.rs) copy relative paths from the displayed row. Local shell, open and reveal actions revalidate the host checkout. For focus and clipping see [short panels](FILES_PANEL.md#can-you-click-the-last-row-in-a-short-panel).
- On Windows, the Files panel classifies the resolved file by extension before opening it (`platform/workspace_open/windows.rs`). Scripts such as `.ps1` use the Windows **Edit** verb and fall back to **Choose an application** if it fails. Executables such as `.exe` go directly to the chooser.
- `files/document/` classifies strict UTF-8/BOM text and falls back to binary. Source wrap is window-wide and Web shares it through localStorage. Source selection and scroll restore per checkout/path using line and UTF-16 column, clamped to valid UTF-8 boundaries. Markdown `<details>` uses a keyboard disclosure; source and rendered scroll positions are retained independently.
- The reader owns both scroll axes. `document_reader/editor.rs` builds `rune_kit::TextArea` on `code_kit` with external scrolling and the reader's syntax and search spans. Read-only views pair a selectable `file-source-text` element with `LineNumberGutter` or the projected `file-line-numbers` gutter and localized `file-fold-*` controls. `files/document/folding.rs` derives visible lines and a reusable `FoldByteMap` from `FoldMap` on each fold change. `document_reader/editor/anchor.rs` converts UTF-16 columns to bytes and queries `CodeLayoutSnapshot` on the target line.
- [Draft recovery](FILES_PANEL.md#central-reader) and [saving the file](FILES_PANEL.md#saving-a-source-file) have different destinations. **Restore previous state** gates the close-time checkpoint. A successful checkpoint can still leave over-budget drafts for copying. If disabled or failed, offer all dirty drafts. Preserve malformed store bytes.
- [Browsing a checkout](FILES_PANEL.md#which-checkout-did-the-user-select) and [moving a conversation](PROJECTS.md#moving-a-conversation-to-another-worktree) have different owners. Git mutations retain the captured checkout and selection, including both paths for renames. Refresh index authority before dependent writes.

### Settling a file save after PUT

Suppose the editor sends `b` for `first.txt` and the user types `c` before
the [server](architecture.md#conditional-file-write-path) responds. A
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
   and exits **Replace**. A [branch conflict](architecture.md#git-commit-replacement-path)
   keeps the draft, clears the prefill marker and requests fresh worktree data.

### Missions

- `missions/directory/` and `missions/detail/` keep last-good project and Mission rows, and load only visible demand. The open Mission and each probed row are one `map` read, so header, steps and actors share a revision. Virtual rows resolve dependencies outside the viewport. `missions/task_seen/` retains up to 680 task versions per Mission within a 2 MiB shared store.
- Creation captures the native Location and exact followed-conversation selection. One-time controls retain the request UUID and selected revision; explicit resend requires a fresh read and the original intent. A newer revision needs a new Stop confirmation. A new deletion reads `missionDeleteSessions` immediately before dispatch and sends nothing if that read fails; retry of a dispatched request keeps the original value (`missions/lifecycle.rs`, `missions/one_time/poll.rs`).
- Programmed launches default to paused unless explicitly set to start automatically. Keep the calendar ID and submitted inputs frozen until an uncertain save is checked. Pause settles the calendar before pausing the launch; Resume settles the launch before resuming the calendar. See [Missions](MISSIONS.md) and [schedules](MISSIONS_RECURRING.md).
- `missions/reader/graph_view.rs` draws the overview's node view from the loaded task rows, without a read or a write of its own: one node per task, one curve per `blockedBy` entry, states from `missions/graph.rs`. Tasks sit below everything they depend on, at most four per row, and unlinked tasks come last; a dependency cycle still places every task. Cards mount without virtualization, which suits the 128-task limit of a Mission. The chosen mode lasts as long as the panel.
- `missions/reader.rs` owns overview, task and playbook targets. Hidden right-panel views can retain the open reader; inactive tabs and sign-in cancel its reads. The 4 MiB/128-entry body cache keeps active keys, holds whole texts and renders up to 9,000 UTF-16 units per page. [Missions](MISSIONS.md#server-routes) says when a text is read again; a failed read leaves the shown text and is retried at a newer Mission revision. Closing returns focus to the opening control or panel toggle.

### Transcript, history and media

- The Files reader keeps a `StageZoom` per image. It uses `rune_kit::image_zoom::Stage::build_auto` for the initial measurement, then passes the space above the floating controls to `Stage::build`. Rune tracks both rectangles so the fit and pan bounds follow reader resizes. [Enlarged transcript images](#switching-images-while-a-read-is-pending) use `Preview::build_auto` with the native zoom and close controls. `chat/media.rs` owns `ImageZoom` and `chat/actions.rs` advances its glide. Both views use `Kit::metrics.image_zoom`.

- `chat/reader/` admits bounded history, fences late completions and reconciles with the native stream. Cold prefetch requires an agreeing server, native session, project, directory and undo boundary. A gap or streaming activity leaves the placement-checked first window provisional. Live history governs mutations, prompt receipts and attachment admission. A parked tab retains its observer but releases reader state and resumes around the top reading anchor or tail. Start passive panel and outline reads after the foreground conversation draws its first window, empty state or error.
- `chat/session_cache.rs` retains settled warm snapshots (up to 120 rows and 4 MiB per session on native, 2 MiB on WebAssembly), including message parts. On native desktop, total warm retention is sized to ~1.5% of physical memory (clamped to 32–512 MiB) without a fixed session-count cap; mobile keeps up to 12 sessions and 24 MiB, and WebAssembly keeps up to 12 sessions and 8 MiB. The separate prose-only startup snapshot retains up to 12 sessions, 32 rows and 48 KiB per session; the native disk file is capped at 1 MiB (`chat/session_cache/disk.rs`).
- `chat/reading/` and `timeline/` own bookmarks, directed edge paging and jump cancellation. **Hold long assistant replies** detaches following when the start of the active reply would scroll out and allows a return to the tail while it streams (`chat/reading/long_reply.rs`). The rail follows the first mounted message crossing the reading line. Outlines restore as bounded checked structure with per-open-session invalidation, and revalidate by checkpoint. Hover/keyboard previews use resident text or cancellable `outlinePreview` batches. The non-modal search separates literal and ranked broker reads, checks current filtering and placement on a jump, and can open the matching tool/reasoning content without changing saved filters.
- `chat/transcript.rs` and `chat/tools/` display ordered native text, reasoning and tool snapshots. Live deltas retain native identity and phase; bounded authoritative history repairs missing transitions. Filters preserve the visible message-relative reading anchor and keep pending input tools reachable. Token lines group relevant assistant steps and format counts in the active locale. Tool source, ANSI output, JSON, diffs and Mermaid use bounded presentation and preserve copyable native content. Expanded root running shell/bash cards with a valid `metadata.shellID` and empty `metadata.output` stream live output by cursor through `chat/tools/live_shell.rs` (256 KiB tail per card, up to 8 cards, visible read lane with transient backoff, silent stop on 404/405/501, and last live text preserved across pending backfill until authoritative final output arrives). Native inbox entries at the live tail reconcile independently of history and retain an edit/recovery slot when an in-flight cancellation meets a changed draft.
- `chat/media.rs` and `chat/attachments.rs` keep image sources, filenames and owned download authority separate. `chat/document/local_images.rs` can match an exact normalized absolute path to a completed tool image in the owning conversation. A relative suffix must resolve uniquely and requires complete history: the root history must be attached with no older pages, and a child uses its own verified tool history with no older pages. Unmatched paths fall back to their labels. Public HTTP images load without credentials or a referrer, and Web requires CORS for bytes. Passive raster decoding enforces format, byte and dimension bounds. Owned images can use [deferred references](architecture.md#deferred-transcript-media). Attachment enlargement is keyboard-operable and restores focus on close.
- Permission receipts are demand-loaded read-only annotations: visible message rows request anchored receipts, and the session disclosure shows unanchored receipts. Automatic refresh starts each mounted scope at its first page. **Load more decisions** follows the latest server cursor one page at a time, including through empty pages. Hidden tabs retain invalidations and suspend reads. See [Reviewing a permission patch](#reviewing-a-permission-patch) for dock patch approval and denial. Native answers preserve free text across display reveals.
- Inbox entries appear in authoritative order at the live tail; committed history wins over overlapping rows. Cached entries stay inert until the active reader generation has revalidated the inbox. One in-flight queue mutation disables its controls. An edit cancellation that settles after the draft changes or the conversation suspends saves the cancelled text in the original conversation's recovery slot.

### When attachment names appear before their thumbnails

In the [binding tests](../packages/rune-app/src/chat/media/binding_tests.rs),
`m_visible` already contains `alpha.png` and `beta.png` when the conversation
first renders. Keep the viewport still. Compare the two `prefetched_visible_attachments`
cases: one delivers `Event::Connected` after the first frame, the other
renders several frames after switching from `ses_prev` to `ses_short`.

1. **Before connection**, expect zero `session-attachment` reads.
   [Switching sessions](../packages/rune-app/src/chat/actions/lifecycle.rs)
   unbinds the previous backend. For a deferred attachment,
   [`attachment_chip`](../packages/rune-app/src/chat/media/view.rs) can
   show the filename immediately. It installs `on_visible` only when
   `presentation_active` and `can_observe` both hold. A pending session
   selection also blocks reads.
2. **On connection**, [`handle_connected`](../packages/rune-app/src/chat/events/connection.rs)
   renews the input scope and binds the backend. In
   [`observation_key`](../packages/rune-app/src/chat/media.rs), the scope,
   binding generation and observation flag join the image storage key.
   The new key lets Rune report visibility again at the same scroll position.
   The callback checks the scope and generation before starting a read.
3. **After connection**, look for both `-enlarge` buttons and exactly two
   attachment requests for `ses_short/m_visible`, one each for ordinals
   `0` and `1`. A request for `ses_prev` points to a stale binding;
   one for `m_offscreen` means the fixture fetched `off.png` outside the viewport.

For a reconnect, follow `terminal_ruptures_block_stale_reads_and_resume_after_real_bind`.
Clear the attachment log and close the incoming channel. The log stays
empty until a fresh connection triggers both reads again.

#### Which tabs lose access when a connection expires?

In the [two-server fixture](../packages/rune-app/src/chat/media/binding_tests/connections.rs),
tabs 0 and 1 share a connection to `srv-a`. Tab 2 uses `srv-b`. Both
servers call the workspace `owned` and the session `ses_short`. Clear
both attachment logs and expire tab 0 while tab 2 is active.

1. Compare the picture backend with the expired client using
   [`same_connection`](../crates/codenomad-client/src/http/auth.rs).
   [`authentication_required`](../packages/rune-app/src/settings/connection.rs)
   requests revocation before comparing the expired client with the current
   connection. Check that tab 2 keeps both enlargement buttons
   without a fresh read. Revisit tabs 1 and 0: expect zero reads on A.
2. Repeat with tab 1 active. [`poll_cached`](../packages/rune-app/src/workspace/state/observation.rs)
   parks the active tab while processing tab 0. [Settings](../packages/rune-app/src/settings/mod.rs)
   records the expired client during that interval. When the
   [workspace poll](../packages/rune-app/src/workspace/state/polling.rs)
   restores the workspace, `resume_workspace_picture_unbinds` repeats the
   check across the active transcript, cached tabs and stashed temporary tab.
   On tab 1, `assert_pictures_unbound` expects no backend, zero decode
   slots and zero live `-enlarge` buttons. The [shared helper](../packages/rune-app/src/chat/media/binding_tests.rs)
   `live_media_keys` skips elements marked `exiting`.
3. Replace A's client while tab 0 is cached. In
   [`renew_connection`](../packages/rune-app/src/workspace/state/lifecycle.rs),
   follow `rebind_after_send` for the saved session. Expect zero reads on
   the old connection and two visible attachments after the new binding.

For a catalogue `Stopped` event, inspect
[`unbind_stopped_pictures`](../packages/rune-app/src/workspace/state/panel_state/detached.rs).
It matches the workspace ID and, when available, the catalogue connection.
Check the picture binding directly: `deliver_detached_events` also reports
events handled by Git, Files and status services.

### Switching images while a read is pending

Open `First.png` with **Enter** in the [navigation tests](../packages/rune-app/src/chat/media/navigation_tests.rs).
At fit scale, **Right** skips `Notes.txt` and shows `Second.png`. In Hebrew,
**Left** advances. [The key handler](../packages/rune-app/src/chat/media/view.rs)
consumes both bare arrows while zoomed. **Escape** fits the image again.
At fit scale, **Escape** closes the preview and returns focus to `First.png`,
even after visiting other images.

[`GalleryScope`](../packages/rune-app/src/chat/media/gallery.rs) collects images
as they appear in one response or attachment group. Navigation stops at
the ends. Each tool call in a [child task](../packages/rune-app/src/chat/tools/task/steps.rs)
has its own gallery.

In the HTTP fixture, `A.png` and `C.png` are ready. `Slow.png` sits between
them. Trace [`step_preview`](../packages/rune-app/src/chat/media/full_res.rs)
with the current and pending indices side by side:

1. Open A. The server sees no request for Slow.
2. Step forward. `GET /slow.png` starts and A stays visible. Step back
   before the reply. The request disconnects and A stays selected.
3. Step forward twice. The second step starts from the pending index,
   reaches C and cancels the new read for Slow. `promote` advances the
   generation, clears the pending target and resets zoom.
4. `Shared.png` reuses the visible row's read. The decoder can finish
   between looking up the image and deciding whether to fetch it. While
   the row still holds the image, let [its poll](../packages/rune-app/src/chat/media/poll.rs)
   consume the result. `Broken.png` exercises this order on a decode error:
   only `Missing.png` should reach the server. Its `404` moves to C;
   stepping back skips both failed items and returns to A.

For a disappearing source, follow the [ownership tests](../packages/rune-app/src/chat/media/authority_tests.rs).
Remove the child while `ChildB.png` is loading. The second **Right**
lands on C exactly once. Removing the source of the **displayed** image
closes its preview. At the end of the [window poll](../packages/rune-app/src/main.rs),
[`reconcile_preview`](../packages/rune-app/src/chat/media/poll.rs) checks
the transcript revision and row count, child generation, queue revision,
detached state and child epochs. This catches a queued prompt removed
after media polling. Leaving the conversation cancels pending preview reads.

### Downloading a transcript attachment

Open the [attachment fixture](../packages/rune-app/src/chat/attachments/tests.rs)
with `Inline.png`, `Local.png`, `Bad.png` and `Notes.txt`. Only `Inline.png`
has a download button. Its valid inline image is available without a backend.
The two `file:` URLs and the invalid image bytes supply no downloadable source.

[`download_source`](../packages/rune-app/src/chat/attachments.rs) prefers a
[stored file reference](architecture.md#deferred-transcript-media) when present.
`Reader::request_source` checks that the source still belongs to the transcript,
then acquires a preview read permit. Follow two ways to lose the source:

- **While waiting for bytes:** remove the message. `poll` cancels the pending
  read before starting a save, even if a result is waiting.
- **While the desktop save dialog is open:** the callback checks the input
  scope. `confirm_save_dialog` checks the active save token and source again
  before starting the write. Dismissing an older dialog leaves a newer save
  alone. Web uses `download_file` directly.

### Matching a report to a subagent launch

Open the first card in the [two-launch fixture](../packages/rune-app/src/chat/tools/task/tests.rs).
Both launches use the same child session and call ID. The first card shows
`Bounded prompt` and `First result`. The [transcript](../packages/rune-app/src/chat/transcript.rs)
hides the synthetic rows that carry the reports.

| Time | What arrives |
|---|---|
| 10 | First launch acknowledged |
| 20 | `First result` |
| 30 | Second launch acknowledged |
| 40 | `Second result` |

For a completed `task` or `subagent` tool whose metadata still says `running`,
the [card renderer](../packages/rune-app/src/chat/tools/render/body.rs) uses
[`resolve_delivery`](../packages/rune-app/src/chat/tools/task/delivery.rs) for two decisions:

- **Body.** Starting at the tool's start time (or message creation time),
  find the first report for this child. The next launch strictly after that
  report ends the interval. Use the latest report inside it, breaking ties
  by row ID. Here the first card's interval ends at 30. Until a report is
  available, the output stays empty.
- **Status and end time.** Look for the latest report at or after the child's newest
  launch. Between 30 and 40, the first card can still show `First result`
  while the child is running. A `completed` report settles the status;
  `error` and `cancelled` both map to the error state.
  Each timer measures from its own tool start to the terminal report's
  creation time. In the [duration test](../packages/rune-app/src/chat/tools/render/tests/duration_clock.rs),
  launches 15 seconds apart share an end time. The cards show `21s` and
  `6s`. For other tools, check [the call's own timer](STREAMING.md#the-tool-timer-stops-before-the-result-arrives).

If a result disappears after a refresh, follow
[the live report into history](STREAMING.md#a-subagent-report-arrives-before-history).
For a nested card, inspect the parent child's retained steps and reports
instead of the top-level message list.

### Reviewing a permission patch

Start copying a long patch. While the clipboard operation is pending, replace
the patch on the same permission request. The clipboard can receive the old
text, but approval must stay locked for the new patch. Follow
`copy_completed_after_replacement_cannot_review_the_new_patch` in the
[dock tests](../packages/rune-app/src/agent/shortcut_tests/diff_review.rs).

- **Read and copy.** Deferred patches load for the selected request in
  [`permissions_sync.rs`](../packages/rune-app/src/agent/permissions_sync.rs).
  [`permission_diff.rs`](../packages/rune-app/src/agent/permission_diff.rs)
  splits patches into pages of up to 10,000 UTF-16 units. One page meets the
  review requirement immediately. For a longer patch, reach the final page
  or copy the full text successfully. A NUL character disables the copy path.
  `reconcile` replaces the review when the fingerprint changes. The callback
  holds only a weak reference to the original review's copy state.
- **Approve or deny.** Buttons (`allow_once`, `allow_always`, `reject`) and
  shortcuts in [`view.rs`](../packages/rune-app/src/agent/view.rs) call
  `reply_permission` ([`actions.rs`](../packages/rune-app/src/agent/actions.rs))
  to queue `PendingJob::Act` on [`worker.rs`](../packages/rune-app/src/agent/worker.rs).
  `can_reply_permission` requires `Review::can_approve` and blocks `Deferred` or
  `Unavailable` patches. Denial checks `can_reject_permission` alone, stays
  available, and sends `diff = None`.
- **Client and relay.** In
  [`agent_api/actions.rs`](../crates/codenomad-client/src/agent_api/actions.rs),
  approvals re-read pending state and send `x-codenomad-permission-review: v1`
  with the SHA-256 `x-codenomad-permission-diff` proof.
  [`finalize.rs`](../packages/server-rs/src/opencode_proxy/mutation/finalize.rs)
  and [`controls.rs`](../packages/server-rs/src/opencode/controls.rs) recheck
  the exact pending request (`404`) and proof (`400` missing,
  `409 permission_diff_changed` on mismatch). Denial skips the pre-read and
  diff proof. The server uses `read_denial` to check the request and session
  IDs while streaming the response.
- **Witnesses.**
  [`diff_review.rs`](../packages/rune-app/src/agent/shortcut_tests/diff_review.rs)
  tests dock gestures against `PendingJob` and a memory clipboard. HTTP
  revalidation, `409` conflict and streaming denial live in
  [`permissions_tests.rs`](../crates/codenomad-client/src/agent_api/tests/permissions_tests.rs)
  and [`session_controls.rs`](../packages/server-rs/src/auth/remote_tests/session_controls.rs).

### Choosing a message action

Suppose the transcript contains a saved user prompt, its completed reply and a
new reply still streaming. Check [which actions the row offers](../packages/rune-app/src/chat/message_actions/menu.rs)
before tracing the request. With settled history, the earlier prompt can
still offer Fork and Undo, and the completed reply can offer Fork. An
optimistic user row and the unfinished reply are ineligible fork targets.
The [streaming fixture](../packages/rune-app/src/chat/message_actions/tests/fork_and_streaming.rs)
compares these rows in the same frame.

The [action checks](../packages/rune-app/src/chat/message_actions/state.rs)
also require a current selection and authoritative history. During a
provisional preview or a pending reconnect sync, visible rows can still be
waiting for confirmation. Keep disabled menu entries inert and explain their state.

- [**Fork after this message**](SESSION_HISTORY_NAVIGATION.md#forking-from-an-existing-message)
  copies context through the chosen message. Rune checks the returned
  boundary before opening the new conversation.
- [Undo from a user message](SESSION_RECOVERY.md#undo-and-redo-on-a-message)
  stages a revert in the same conversation.
  The [receipt handler](../packages/rune-app/src/chat/message_actions/dispatch.rs)
  can replace an existing unsent draft with the original prompt text.
  It checks the input scope, [draft text, attachments and Shell mode](../packages/rune-app/src/composer/actions/mod.rs)
  and whether the composer device is busy. Redo clears the confirmed boundary.
- [**Remove tools and reasoning from this response**](SESSION_PRUNING_SAFETY.md#message-prune-flow)
  waits for idle. Pruning confirms the preview, indices and revision,
  then reloads native history after
  the write attempt.

### Composer and delivery

- The composer adapts to viewport room, reserving accessible chrome and keeping a focused field or caret reachable. When the conversation runs, the alternate follow-up action inverts the confirmed delivery preference. More actions also owns file selection, recall, jump and undoable clear.
- `composer/clipboard.rs`, `draft.rs` and `draft_storage.rs` scope picked, pasted and dropped attachments to the current draft. A clipboard read blocks sending until admission and checks the original conversation, draft and selection. Native history must confirm `userFiles: "reference-v1"` before device attachment admission; lost restored parts require **Keep text only**. Snapshots can retain up to 64 MiB of digest-bound device blobs and sweep unreferenced blobs: native ones in profile files, Web ones [in IndexedDB per tab](SESSION_RECOVERY.md#web-attachment-bytes). Long pastes expand placeholders within the 32 MiB serialized prompt budget; literal fallback bypasses mention interpretation.
- On an older page, Send and Enter show the latest messages as **Latest** does and
  keep the draft, its attachments and the caret; nothing is sent. Once there, the
  composer applies as usual. Starting live voice goes there first.
- [Line-range mentions](#which-bytes-does-a-line-mention-send) capture the selected text when the user activates a range in the file picker.
- [Draft media mentions](#how-does-a-draft-media-mention-attach) list image, audio and video `Attachment::Device` items already attached to the current draft under the `@` picker's **Attachments** section without reading blobs or hitting the server.
- `composer/recall/` keeps up to 100 resolved inputs in instance storage owned by the backend and exact directory, including linked checkouts. Reads start on focus after the visible transcript installs. Draft edits retain priority across refused or lost sends; cached command attempts cannot be replayed automatically.
- `!` at the start of an empty composer enters session Shell mode and changes the field and Send action. Empty Backspace or the configured exit shortcut returns to normal. Shell expands pasted text inside the 128 KiB bound and submits the native attempt ID. Prompt, command and Shell paths preserve uncertain delivery until exact native evidence or an authoritative route settles it. Local sends waiting for admission can be cancelled without discarding the draft.

An SSE drop alone keeps the bound session's HTTP send authority. For a lost
response, check [delivery evidence](PROMPT_DELIVERY.md#which-evidence-settles-the-attempt)
before [recovering the draft](SESSION_RECOVERY.md#unconfirmed-sends).
A slash command needs its exact receipt. An unmarked `401` leaves Shell
delivery uncertain. Autosave sheds the oldest receipts for sessions without an open tab first,
drops empty archives and prioritizes archives with drafts. Open tabs stay
in place.

For a command entered with `!`, trace the [session Shell receipt](PROMPT_DELIVERY.md#did-the-shell-command-run).
For a running process in Status, follow the [workspace inventory](OPENCODE_COMPATIBILITY.md#background-shell-inventory)
and [output window](UI_SHELL.md#following-a-background-shell). The server proxy
allowlists PTY list, get, create, update and delete operations. Attaching an
interactive terminal requires routes outside that allowlist.

### Why can a root session still offer Explore?

Compare three cases in the [agent picker tests](../packages/rune-app/src/composer/aside_and_focus_tests/selectors.rs).
Build is a primary agent and Explore is a subagent.

| Session | What the picker offers |
| --- | --- |
| Root using Build | Build only |
| Child using Build | Build and Explore, with a subagent badge on Explore |
| Root with `Explore` saved as its current agent | Build and Explore. Selecting Explore again requests the native ID `explore`. |

The [picker](../packages/rune-app/src/composer/selectors.rs) checks
[`active_is_child`](../packages/rune-app/src/workspace/state/idle_markers/api.rs).
At the root, [`selectable_agents_for`](../packages/rune-app/src/agent/session.rs)
keeps primary agents and the current agent. Check the directory's catalog:
`decode` skips hidden entries and counts both `primary` and `all` as primary.
[`resolve_agent_id`](../crates/codenomad-client/src/prompt_catalogue.rs)
prefers an exact ID and accepts a display name only when it matches one entry.

To confirm a change, follow the [client requests](../crates/codenomad-client/src/agent_api/actions.rs).
The client rereads the session and its directory's catalog, checks eligibility,
posts the exact ID and checks that the session returns that ID. In the
[HTTP fixture](../crates/codenomad-client/src/agent_api/tests/control_tests.rs),
the client rejects `Plan` before the POST. The server records `build`,
`my-Custom_Agent` and `explore`.

#### The model change failed. Which agent was saved?

`default_model_for_agent` checks the agent's configured model, the saved
choice for that agent, then recent models. The [model selection test](../packages/rune-app/src/composer/parity_batch3_tests.rs)
shows which pair the picker sends. `apply_agent_and_model` confirms the
agent before attempting the model change.

On failure the [worker](../packages/rune-app/src/agent/worker.rs) reads the
session again. Check `data.agent` in that [session read](../crates/codenomad-client/src/agent_api/control.rs).
[`Result::Act`](../packages/rune-app/src/agent/poll.rs) can report an error
and still apply the new agent. [`apply_session`](../packages/rune-app/src/agent/session.rs)
updates `current_agent` only for a known session and a matching model
generation. If the read also fails, get a fresh session before retrying.

### Which bytes does a line mention send?

Type `@foo#7` with both `dir/foo` and `dir/foo#7` in the
[picker fixture](../packages/rune-app/src/composer/picker/tests/line_ranges.rs).
Check the selected row before inspecting the prompt:

| Selection | What the draft holds |
|---|---|
| `dir/foo · line 7` | A `text/plain` device attachment named `dir/foo#7`. Its decoded bytes are `l7`. |
| `dir/foo#7` | A project file reference to `file:///project/dir/foo%237`. The `#` belongs to the filename. Selecting this row skips the preview read. |

For a range, **Tab** completes the text and keeps the picker open.
**Shift+Enter** keeps the path and suffix as text in the prepared prompt.
Neither action reads file contents. Follow **Enter** or a click on the
range row for `@main#2-3`:

1. Typing searches paths with `q=main`. Activation starts a cancellable
   [`preview_file`](../crates/codenomad-client/src/files.rs) read through
   `Reads::visible`. The 5 MiB limit applies to the whole preview, even
   when selecting one line.
2. [`slice_lines`](../packages/rune-app/src/composer/line_snapshot.rs)
   checks UTF-8, rejects NUL and strips a leading BOM. Both
   [line numbers](../packages/rune-app/src/composer/picker/line_range.rs)
   are positive and inclusive. From `one\r\ntwo\r\nthree\r\nfour\r\n`,
   it keeps `two\r\nthree`, including only the internal line ending.
3. The fixture changes the backing bytes after `[./src/main.rs#2-3]`
   appears. Decode the sole `data:text/plain;base64,` attachment from
   `draft.prepare`: it still contains `two\r\nthree`. Selecting the same
   range again with identical bytes reuses the attachment.

**If the excerpt is missing**, check the worktree and draft separately.
With a known inventory, `resolve_preview_scope` maps `/mnt/d/repo-wt1`
to `D:/repo-wt1` for the active `wt-1`. Marking that checkout missing
stops the read before `/files/preview`. During a read, Send is locked.
Editing the draft, pressing **Escape**, starting IME composition or
renewing the input scope cancels the pending attachment. A late reply
leaves the current draft and its notices alone.

### How does a draft media mention attach?

Start with two files named `photo.png` in the
[draft media fixture](../packages/rune-app/src/composer/picker/tests/draft_media.rs).
Type `@photo`. **Tab** completes `@photo.png` and leaves the picker open.
Highlight `photo.png (#2)`, swap the two attachments, then press **Enter**.
The bytes `SECOND_PNG` now occupy the first slot and receive `[Image #1]`.
The row number distinguishes names. The marker number comes from the
unused numbers for that media kind.

[`DraftMedia::find_in_draft`](../packages/rune-app/src/composer/draft_media.rs)
checks the buffer identity, length, occurrence, name, MIME, kind and raw
token. The picker holds `Weak<[u8]>` references to non-empty image, audio
and video device attachments in the current draft. Removing the selected
file before activation leaves the typed query intact. Selecting an existing
file reuses its unique canonical marker or allocates one in place.
**Shift+Enter** inserts the marker without adding a path attachment.

#### Which occurrence reaches the prompt?

In the `msg_media` case, inspect `prompt.text` after
[`Draft::prepare`](../packages/rune-app/src/composer/draft/submission.rs)
resolves paths and expands the long paste:

```text
See [Image #1] 🦀 decoy [Image #1] expanded ./src/main.rs [Image #1], [Audio #1] [Video #1] [Image #1]
```

The first marker is literal text. The second belongs to the expanded
paste. [`mention_span`](../packages/rune-app/src/composer/tokens.rs) skips
both and any range already claimed by another file. The third marker
starts at UTF-8 byte 60. The image's `mention` uses UTF-16 code units:
`start: 58`, `end: 68` (exclusive). The crab takes four UTF-8 bytes and
two UTF-16 units. The last marker reuses the same image. The prompt has
four files: image, audio, video and the project file.

Compare `msg_safe`: two restored images claim `[Image #1]`, one claims
`hello`, and another claims an audio marker. All four files have
`mention: None`. Removing a contested or invalid marker's attachment
leaves the prose intact. For a valid marker repeated twice,
[`delete_mention`](../packages/rune-app/src/composer/draft.rs) keeps the
attachment when only the first occurrence is deleted. Extending that
selection into the second occurrence detaches it.

### Which file dialog can release Send?

Choose **Attach file…** on a native host. While the dialog is open,
[`can_send`](../packages/rune-app/src/composer/actions/send.rs) sees the
device as busy. The [picker tests](../packages/rune-app/src/composer/device_picker.rs)
show why `finish_choose` checks two identities in order:

1. **Dialog owner.** A second dialog can open in the same composer or a
   replacement composer. A late cancellation from the first leaves the
   second busy, even if the input scope stayed the same.
2. **Input scope.** The current dialog clears `choosing` before checking
   its captured scope. If a reconnect renewed the scope, the fixture can
   send the original text again and `note.txt` stays out of the draft.

If the dialog returned before the scope changed, follow the queued file
into [`device::poll`](../packages/rune-app/src/composer/device.rs). It checks
the document's scope before reading and again before attaching the bytes.
The Web picker supplies its result through a
[browser input](../packages/rune-app/src/platform/device_picker.rs);
`poll` checks the saved scope before queuing those files.

### When is a browser's file attached?

The composer and the [Direct reply field](DIRECT_CHANNEL.md#files-in-a-reply) take
browser drops as handles (`El::on_drop_file_handles`) while they can attach.
A browser paste lists its files in `ClipboardContent::web_files`, a dropped one
also in its text or image. [`attaches_web_files`](../packages/rune-app/src/composer/device_picker.rs)
decides:

| Pasted content | Result |
|---|---|
| A file other than a raster image | Every file is attached |
| Images with blank text | One decoded image follows the `clipboard.png` path; several, or one the browser can't decode, are attached as files |
| Images with their names as text | The files are attached |
| Images beside any other text | The text is pasted |

A drop that no target claims reaches the focused field as such a paste. While
the composer can't attach, it registers no target and a dropped text file's
content is pasted.

### Pasting into a changing draft

Start a paste with the caret after `hello`. Type `x`, delete it and start
another paste. Both callbacks can see `hello` and the same caret position.
Only the second can insert ` world`.

Follow [`finish_request`](../packages/rune-app/src/composer/clipboard.rs)
and the tests in that file. The callback first checks whether it owns the
pending read. A stale callback leaves the newer request alone. The owner
clears its wait, then checks the input scope,
[draft epoch](../packages/rune-app/src/composer/actions/mod.rs), text and
selection. An observed move away from the original selection and back
also invalidates the paste.

For an accepted text read, follow the
[four-line fixture](../packages/rune-app/src/composer/long_paste.rs):

1. Select `selection` in `before selection after`. The incoming text
   contains `@./literal` and `[pasted #8]`. Three newline characters
   trigger compact paste, as would more than 150 UTF-16 units.
2. The editor shows `before [pasted #9] after`. The new marker avoids the
   incoming ID. Undo restores the selection text and hides the attachment;
   redo brings it back.
3. [Prompt preparation](../packages/rune-app/src/composer/draft/submission.rs)
   expands the marker once. The single outgoing prompt contains normalized
   line endings, the literal path and `[pasted #8]`. Its file list is empty.

If a paste leaves the editor unchanged, check the
[serialized body limit](../crates/codenomad-client/src/prompt.rs).
The backslash fixture fits in 16 MiB before JSON escaping. Escaping doubles
the backslashes, leaving no room for the rest of the 32 MiB request.

## Workspace and qualification

The root `Cargo.toml` pins Rune and the platform patches; `Cargo.lock` records resolved dependencies. Packaging scripts resolve Rune assets from locked Cargo metadata. Use [the qualification commands](../scripts/rune/QUALIFICATION.md) for native builds and [the web harness](../scripts/rune/web-README.md) for browser and Android runs. Keep physical-device focus, IME, accessibility and performance observations distinct from automated scenes.
