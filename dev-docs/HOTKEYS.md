# Custom keyboard shortcuts

## Can one Escape stop the next turn?

With the default bindings, try the three cases in the
[shortcut test](../packages/rune-app/src/shell/shortcuts_tests/active_catalog.rs):

1. **Idle, prompt focused.** Escape runs `prompt-blur`. The prompt loses focus.
2. **Running.** The first press of `session-abort` records `escape_abort_at`.
   Holding Escape generates repeats, which cannot confirm the stop. A second
   press within one second calls
   [`interrupt`](../packages/rune-app/src/composer/actions/send.rs).
   A later press starts a new confirmation window.
3. **The turn ends after one press.** As soon as the
   [draft poll](../packages/rune-app/src/composer/actions/recover_draft.rs)
   observes an idle session, it clears the timestamp, even with no draft
   check pending. The next turn then needs two presses of its own.

If Escape does something else, check which handler took the key. The
[composer](../packages/rune-app/src/composer/view/input.rs) handles Shell
mode and live voice before checking for an abort. Both the composer and
[shell dispatcher](../packages/rune-app/src/shell/shortcuts.rs) use
[`is_session_busy`](../packages/rune-app/src/composer/shortcuts.rs).
In a conversation with placement resolved, either a running phase or a
running agent is enough to keep the stop shortcut active.

## Did Mod+B reach the running session?

With the default **Move blocking tools to background** shortcut, the
[keyboard fixture](../packages/rune-app/src/shell/shortcuts_tests/active_catalog.rs)
records no request while idle. Once `session-1` is running, the same keys
send `POST /workspaces/ws-m4/instance/api/session/session-1/background`.

If the request is missing, check the [composer](../packages/rune-app/src/composer/view/input.rs)
for an active composition or a repeated key event. Both the composer and
the [shell dispatcher](../packages/rune-app/src/shell/shortcuts.rs) check
whether the session is busy. The [request handler](../packages/rune-app/src/chat/tools/children/navigation.rs)
needs a bound backend and resolved placement. It ignores another request
while `background_pending` holds the first reply receiver.

If the request arrived, follow the [client](../crates/codenomad-client/src/backend.rs)
and [proxy tests](../packages/server-rs/src/opencode_proxy/background_tests.rs).
The empty POST reaches OpenCode as `/api/session/{session}/background`
with no body or `Content-Type`. The proxy preserves a `204` response.
It rejects a session owned elsewhere with `403` and passes through an
upstream `409 SessionBusyError`. Both failures produce **Unable to move
blocking tools to the background** in `poll_actions`; the HTTP status
distinguishes them.

## Agent conventions

- Rune-rendered menus and Command Palette options expose effective bindings through `MenuItem::shortcut` or `El::shortcut_hint`, independently of the visible hint budget. `primitives::shortcut_keys` converts the display separator ` / ` to a space for assistive technology. Keep action names and descriptions independent of the binding.

- Settings → Keyboard shortcuts (`packages/rune-app/src/settings/shortcuts.rs` and `settings/shortcuts/`) reads definitions from `crates/rune-theme-codenomad/assets/hotkeys.json`. `catalog.rs` owns platform availability; `browse-folder` depends on the platform folder picker and `open-workspace-*` actions depend on the platform workspace launcher. Unbound actions, including System preference commands from `packages/rune-app/src/shell/command_palette/behavior.rs`, show “No shortcut”; unsupported actions are inactive.
- Bindings live in the UI config owner's `settings.hotkeyOverrides`: a missing ID uses its platform default, `[]` disables it, merge-patch `null` resets one ID, and **Reset all** deletes the overrides map. The saved `settings.promptSubmitOnEnter` selects between Enter and modified-Enter defaults until an explicit composer override replaces them. `settings/shortcuts.rs` shares key identity, decoding and matching with `packages/rune-app/src/shell/shortcuts.rs` and Files (`file-save`); the UI config owner confirms each edited binding before dispatch uses it.
- Recording in `settings/shortcuts/editor.rs` is target-scoped: it suppresses app shortcuts (not OS/platform accelerators), ignores IME composition and bare modifiers, lets unmodified Tab leave normally, and ends on blur, cancellation, filter edits, inactive settings or disposal. Conflicts warn on every affected row available on the current platform and never silently disable a binding.
- Digit-row and bracket keys share one physical identity for recording, dispatch and conflicts (`Digit1` → `1`, `BracketLeft` → `[`, including AZERTY and QWERTZ); other keys stay logical. Saved layout-symbol overrides (`&`, `ü`, `!`) must be re-recorded to bind physical slots; never guess or silently migrate them. `packages/rune-app/src/platform/keyboard.rs` supplies the displayed glyphs through Rune's `Shortcut::keycaps` on Windows, macOS and Linux (with `keyboard_layout_generation` on Windows and Linux, plus the Windows layout name) and `navigator.keyboard.getLayoutMap` in Chromium; mobile, Firefox and Safari show US names.
- Shell dispatch lives in `packages/rune-app/src/shell/shortcuts.rs`, respecting modal dialogs (`modal_open`), overlays (`overlay_open`), IME composition (`any_editor_composing`), focused text-field guards (`field_key_blocked`), active project/session state and command disabled state. Only relative cycling (`instance-prev`/`next`, `session-prev`/`next`) repeats when held; creation, close, tab-index, cleanup, search and initially unbound commands ignore key repeat. Global commands also work in the empty tab.
- `session-tab-1..9` jumps directly to the 1-based visible session entry in the active project's sidebar (`packages/rune-app/src/shell/sidebar/`), silently ignoring out-of-range indices. `app-tab-1..9` selects the 1-based project tab.
- Menus (including the Command Palette) display each action's active shortcut beside the action when space allows and leave that slot empty when its shortcut is unbound or disabled (`crates/rune-theme-codenomad/src/shell/command_palette.rs` hides the visual hint when the modal is too narrow to keep the command text readable while preserving the row's accessible name and tooltip). Outside menus (buttons and other controls), shortcut hints live only in hover tooltips and the shortcut manager, never in status strips or help footers: helpers `shortcut_label`, `with_shortcut_label`, and `with_shortcut_label_excluding` in `packages/rune-app/src/settings/shortcuts.rs` format active chords for the current `KeyPlatform`, leaving accessible names unchanged and showing hints only where the shortcut performs that action in the control's current context.
- `prompt-dictate` (`Mod+Shift+D`) is the one action that also needs the key release: [Tap, hold, send and cancel](DESKTOP_SPEECH_DICTATION.md#tap-hold-send-and-cancel).
- Jump to previous/next user message (`user-message-prev`/`-next`) defaults to Alt+↑/↓, and to Cmd+Option+↑/↓ on macOS (where Option+↑/↓ moves within a text field's paragraphs), so it works from the composer without editing text while yielding to code editors, terminals, popup/picker widgets, IME composition and modal dialogs. The jump fires once per press.
- Rune reserves bare `F6` and `Shift+F6` for region focus cycling and floating panel focus (`settings/shortcuts/catalog.rs` `is_region_cycle`, `settings/shortcuts/reserved.rs` `consumed_by_editor`): saved `F6`/`Shift+F6` overrides and non-representable chord names are ignored in display and dispatch without modifying the shared config, and recording refuses bare `F6`/`Shift+F6`.
- On the web (`settings/shortcuts/reserved.rs`), `F5`/`F12` without a primary modifier stay with the browser. Composer capture rejects printable keys without a primary modifier. Primary-modifier `V` stays with DOM paste unless `Ctrl+Alt` is held or the layout reports a different base key. Remap defaults that a browser tab reserves.
- Platform menu accelerators live in `packages/rune-app/src/platform/titlebar/accelerators.rs` outside the custom shortcut manager:
  - Editing: Undo (`Mod+Z`), Redo (`Cmd+Shift+Z` on macOS, `Ctrl+Y` on Windows/Linux), Cut (`Mod+X`), Copy (`Mod+C`), Paste (`Mod+V`), Select All (`Mod+A`).
  - Window and view: New Window (`Ctrl+Shift+N` on Windows, `Mod+Alt+N` on macOS/Linux; New Session defaults to `Ctrl+Alt+N` on Windows), Close Window (`Mod+Alt+W` on macOS/Linux; `Mod+W` stays Close Project Tab), Minimize (`Cmd+M` on macOS), Reload (`Mod+R`), Force Reload (`Mod+Shift+R`), Developer Tools (`Ctrl+Alt+I` on Windows/Linux), Reset Zoom (`Mod+0`), Zoom In (`Mod++`), Zoom Out (`Mod+-`), Full Screen (`Cmd+Ctrl+F` on macOS, `F11` on Windows/Linux).
