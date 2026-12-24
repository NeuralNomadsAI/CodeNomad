# Keyboard shortcuts

## Discover commands and open help {#discover-commands}

1. Open **Command Palette** using `Ctrl+Shift+P` on Windows/Linux or `Cmd+Shift+P` on macOS, or use its visible button/menu item.
2. Type part of a label, keyword, multiple words, a file path or a `ses_…` session ID (for example, `resume` matches `résumé`). Exact and prefix matches rank first, an empty search keeps category order for commands only, availability depends on the active view, open confirmations and server capabilities, and commands with an active shortcut show it beside the action when space allows (including in the header overflow menu):
   - **Commands and Settings**: application actions and direct navigation to **Notification Settings**, **Voice settings**, **Remote Access**, **Providers**, **SideCars**, **OpenCode logs** and **About CodeNomad**; non-empty searches also include **Chat**, **Keyboard shortcuts**, **Missions**, **Advanced**, and when supported by the server **Servers**, **Stats** and **Config Files** under **Settings**. Custom commands live in the composer's `/` menu.
   - **Open Sessions**: on non-empty searches, sessions already loaded in this window's open authorized project tabs (up to 100 per search, without opening closed projects or fetching unloaded history).
   - **Files**: on non-empty searches, matching paths from the active project's selected **Workspace** checkout (up to 100 at the end of the list, even with the **Files** panel hidden or without an active session, excluding directories and `.git` paths, and opening in the **Workspace** reader without creating a session).
3. Run **Open help** to open this guide in the current UI language in an external browser context. Native **Help → CodeNomad Help** opens the same guide. **Support CodeNomad** (native **Help → Support CodeNomad**) opens the [Support CodeNomad](sponsor.md) page the same way.

Help leaves the application view and draft untouched. A command being discoverable does not mean it has a customizable shortcut: the shortcut manager covers 69 core configurable actions across clients plus 7 local desktop actions (folder browsing, project-folder, terminal and editor commands), 76 in total, rather than every palette or menu action. It includes palette commands such as **Compact Session**, **Remove Session Tools and Reasoning**, **Undo Last Message**, **Redo Last Message**, **Open help**, **Support CodeNomad** and **About CodeNomad** that start with **No shortcut**.

## Record, disable and reset {#customize}

1. Open **Settings → Keyboard shortcuts** and use **Filter shortcuts** to find the action or a key combination.
2. Choose **Edit**, then press the desired combination in **Press a key combination**. Recording saves that binding.
3. Use **Clear shortcut** (×) to remove that action's renderer binding, **Reset** to restore its default, or **Reset all** for all renderer bindings.
4. Resolve warnings on every conflicting row; conflicts are reported, not silently disabled.

Bindings are saved in CodeNomad UI configuration and affect clients sharing that configuration. They do not edit OpenCode's CLI/TUI bindings or native menu accelerators. On Windows and Linux, in-window application menus show active shortcuts beside matching actions when space allows. Recording suppresses app renderer shortcuts, but cannot suppress the operating system or native menu. **Cancel**, focus loss, closing the section or leaving the window ends recording. Bare modifiers and IME composition are ignored; plain Tab/Shift+Tab moves focus, and bare `F6`/`Shift+F6` are reserved for cycling focus between UI regions and floating panels.

## Renderer defaults {#renderer-defaults}

`Mod` means `Ctrl` on Windows/Linux and `Cmd` on macOS. These are defaults, not guarantees that the OS/native host will deliver the key. Scope matters: the same key can serve a different action in an empty tab, in a composer or in search.

| Action | Default |
| --- | --- |
| Open command palette | `Mod+Shift+P` |
| **New tab** (project tab) / **Browse for a folder** (ready empty tab) | `Mod+N` |
| Close app tab | `Mod+W` |
| Previous / next app tab | `Mod+[` / `Mod+]` |
| App tab 1–9 | `Mod+1` through `Mod+9` |
| Rename tab (tab context) | `F2` |
| New session | `Ctrl+Alt+N` (Windows desktop); `Mod+Shift+N` (browser and other desktop builds) |
| Close session | `Mod+Shift+W` |
| Previous / next session | `Mod+Shift+[` / `Mod+Shift+]` |
| Session tab 1–9 | `Mod+Shift+1` through `Mod+Shift+9` |
| OpenCode | `Mod+Shift+L` |
| Search session history | `Mod+F` |
| **Previous User Message** / **Next User Message**, also in the composer's **More actions** menu | `Alt+ArrowUp` / `Alt+ArrowDown` (Windows, Linux) or `Mod+Alt+ArrowUp` / `Mod+Alt+ArrowDown` (macOS) |
| Next / previous search result (search focused) | `Enter` / `Shift+Enter` |
| Focus prompt / Clear prompt | `Mod+P` / `Mod+K` |
| Open model / agent selector | `Mod+Shift+M` / `Mod+Shift+A` |
| Select model variant | `Mod+Shift+T` |
| Dictate (tap to start or stop, hold to talk) | `Mod+Shift+D` |
| Move blocking tools to background (composer) | `Mod+B` |
| Send prompt | `Enter` |
| Send with alternate follow-up behavior | `Alt+Enter` (Windows, Linux) or `Mod+Shift+Enter` |
| Insert new line | `Shift+Enter` or `Mod+Enter` |
| Previous / next prompt (composer) | `ArrowUp` / `ArrowDown` |
| Unfocus prompt / Exit shell mode | `Escape`, according to composer context |
| Stop session | Press `Escape` twice; the first press displays confirmation |
| Send side question (`/btw` window) | `Mod+Enter` |
| Save file (workspace editor) | `Mod+S` |

For a configuration with Enter-to-submit disabled, **Send prompt** defaults to `Mod+Enter` and **Insert new line** to `Enter` or `Shift+Enter`. An explicit shortcut override replaces that default. Use the manager to see the effective binding. On macOS, `Option+Return` stays a line break, so only `Cmd+Shift+Return` sends with the alternate behavior; the composer's **More actions** menu offers the same choice (**Queue message** or **Steer now**) while a session is working. Actions in **More actions** with an active shortcut show it beside the action when space allows. **Clear prompt** runs the composer's own Clear action, including in a new conversation's first draft. Previous/next session cycles the session list; it is not the sidebar's browser-like **Back**/**Forward** history, which has no shortcut.

## Native keys and platform interception {#native-keys}

Native keys are fixed and remain active even after you change or disable renderer bindings. In the Windows desktop app, native **New Window** uses `Ctrl+Shift+N`, so **New session** defaults to `Ctrl+Alt+N`. In the browser client on Windows, **New session** defaults to `Ctrl+Shift+N`. `Mod+W` stays assigned to **Close app tab**, while native **Close Window** uses `Ctrl+Alt+W` on Linux and `Cmd+Option+W` on macOS. Bare `F6` and `Shift+F6` are always reserved for region focus navigation.

| Native action | Windows | Linux | macOS |
| --- | --- | --- | --- |
| New Window | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Close Window | Menu / window close | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Minimize | Window control | Window control | `Cmd+M` |
| **Refresh** / **Force refresh** (Windows); **Reload** / **Force Reload** (Linux, macOS) | `Ctrl+R` / `Ctrl+Shift+R` | `Ctrl+R` / `Ctrl+Shift+R` | `Cmd+R` / `Cmd+Shift+R` |
| Actual Size / Zoom | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Cmd+0` / `Cmd++` / `Cmd+-` |
| Full Screen | `F11` | `F11` | `Ctrl+Cmd+F` |
| Developer Tools | `Ctrl+Alt+I` | `Ctrl+Alt+I` | — |

In an ordinary web browser tab, browser-reserved defaults (`Mod+N`, `Mod+W`, `Mod+Shift+N`, `Mod+Shift+W`, `Mod+1`–`9`, `F5`, `F12` and `Mod+V`) stay with the browser unless remapped in **Settings → Keyboard shortcuts** or run in an installed app window; inside the web composer, bare or Alt-only printable keys stay with text entry. If a binding never reaches CodeNomad, choose another combination rather than disabling security or changing OS-wide keys.

## Keyboard layouts and text entry {#layouts-ime}

On Windows, the shortcut manager shows the active keyboard layout. Digit and bracket shortcuts show the key you press on that layout, such as `Ctrl+&` for the first project tab on French AZERTY.

Click another project tab with an open conversation and use the arrow keys to scroll, or start typing to edit the draft. With the session list focused, a letter jumps to a session by name. Use `Mod+P` to return to the prompt.

Digit-row and square-bracket shortcuts use physical key positions for recording, execution and conflict checks, including AZERTY/QWERTZ layouts. Other keys use their logical values. Record on the keyboard you intend to use, then check the displayed result.

During IME composition, text entry takes precedence. Prompt history and Escape actions also depend on focus, picker/shell state and the current operation; do not assume every ArrowUp or Escape is an unconditional global action. On desktop, sending moves focus to the conversation so arrows, paging keys and Space scroll it; typing a character returns to the composer with that character, and **Focus prompt** returns there before using prompt history.

[New tab](projects.md#new-instance-launcher).
