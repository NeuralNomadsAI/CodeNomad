# Desktop windows and data

## Windows, tabs and the shared service {#windows-tabs}

On Windows and Linux, open a menu and move the pointer over another menu title to switch menus.

1. Use **New tab** to open an empty tab in the current window, then choose a project.
2. Use **Window → New Window** for a separate application window: `Ctrl+Shift+N` on Windows, `Ctrl+Alt+N` on Linux, or `Cmd+Option+N` on macOS.
3. In **Settings → Advanced**, enable **Focus existing window on second launch** to return to an existing window instead of opening a new one.

For a local project, the **File** menu and the Command Palette can open the active checkout in your file manager, terminal, or a supported editor. Use the actions on a row in **Files → Workspace** to open a file or folder in your system.

Project tabs, selected conversations and layout belong to a window. OpenCode sessions/messages belong to the shared native OpenCode service: another window can see the same conversation. Closing a project tab closes that project in CodeNomad, not its OpenCode sessions; reopen it to find them again. Another window displaying the same project connection also closes its tab and shows a notification; separately opened tabs of the same folder are unaffected. When you close or reload a window or quit the app, CodeNomad releases its backend project connections once the window state is saved. Startup restore reconnects the saved tabs; see [Projects](projects.md). OpenCode work and scheduled Missions can continue after the window closes.

Desktop automation stays on the window the agent inspected, even when you switch windows. The agent can list eligible windows, including those of other computers connected to this server, with `codenomad.inspect({targets:true})` and inspect another by its returned identifier.

An agent can open **Settings** from the main window, select the `settings` window, change preferences and close it. Unsaved changes use the same confirmations as manual input.
Native pointer and keyboard input in the app window requires its main page. Use the separate browser-preview tools for a conversation's web preview.

Application menus use CodeNomad's interface language once a window has loaded. **Help → About CodeNomad** opens **Settings → Info** with the version, updates and diagnostics. **Help → Support CodeNomad** opens the [Support CodeNomad](sponsor.md) page in your browser.

## Desktop launch arguments {#desktop-cli}

Pass these arguments after the desktop executable (`CodeNomad`), in a terminal or the **Target** field of a Windows shortcut. Replace the example executable paths with yours.

| Argument | Effect |
| --- | --- |
| `--new-window` | Request a new application window in the same profile (attaching to the running local backend), even when **Focus existing window on second launch** is enabled. |
| `--uninstall` *(Windows)* | Remove a per-user Windows installation. Add `--quiet` for a silent uninstall. |

In **PowerShell**:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

In a Windows shortcut’s **Target**, put `"C:\path\to\CodeNomad.exe" --new-window` (the `&` belongs to PowerShell). On Linux, use the AppImage executable, for example `./CodeNomad-linux-x64-<version>.AppImage --new-window`.

To connect to another CodeNomad server or open local and remote projects in tabs, use **Browse** in an empty tab or **Settings → Servers**; see [saved servers](remote-access.md#saved-servers) and [remote project tabs](remote-access.md#remote-project-tabs).

For desktop profiles and configuration, set `CODENOMAD_PROFILE` and `CLI_CONFIG` before launch; see [Data profiles](#data-profiles). Backend listening, TLS and authentication options are in the [server CLI reference](server.md#cli-reference).

## Settings and startup restore {#preferences-startup}

1. Open **Settings** from the desktop window you want to configure. The native window uses the active project's Location, including for a saved remote project.
2. In **General**, turn **Restore previous state** on or off. If the switch is disabled while the window applies a change, wait for it to become available before quitting.
3. Before choosing **Clear saved startup state**, back up important unsent drafts from every open window in this profile. The action resets the saved window list and clears saved startup data and window positions without asking for confirmation.

Restore can reopen workspace/SideCar tabs and active sessions, unsent text, scroll positions, panels, window placement and zoom. Tabs, drafts and layout are saved per window. Each open window applies the clear separately. CodeNomad settings and OpenCode conversations are preserved.

Each project tab restores its own right-panel selection, Files mode and Mission reader/selection, including duplicate tabs for the same conversation.

Clearing startup state or turning off restoration removes the history of closed [web previews](browser-sidecars.md#session-browser) across the profile’s open windows. Previews still open keep their pages and navigation history.

Startup controls in **Settings** use the window that opened it, or the most recently used window if the opener is closed or unknown. The controls show the current window's values before applying edits. To configure a specific window or project's Location, open **Settings** from it. When **Settings** reopens at launch, project controls reconnect after the project opens. For an ambiguous folder open in several tabs, reopen **Settings** from the intended tab.

Browser and mobile apps show settings inside the main view.

[Restore remote tabs](projects.md#restore-remote-tabs).

## Desktop data profiles {#data-profiles}

1. In native **Settings → General**, under **Restore previous state**, unfold **Data profile**. It lists every profile on this computer with its size, creation date and last use, the open one first.
2. Select the profile the next launch opens, or choose **New profile** and enter a name of 1–64 lowercase letters, digits, dots, dashes or underscores, starting with a letter or digit.
3. Choose **Restart in** to switch now; otherwise the chosen profile opens at the next launch. Selecting the open profile again cancels the change.

Profiles from another configuration are listed but cannot be chosen there. Without a remembered choice, a packaged launch checks the default, `dev` and `dev-v2` profiles for restorable work and opens the most recently used one, or the default when none has any. Choosing a profile does not move, merge or delete profile data.

`CODENOMAD_PROFILE` set before launching the executable overrides the choice; **Data profile** then shows the profiles without letting you choose one. `default` or `stable` selects the default profile, and an invalid name prevents launch instead of selecting another profile. For example, in PowerShell, before launching the desired desktop executable:

```powershell
$env:CODENOMAD_PROFILE = "review"
```

For an independent server configuration, set `CLI_CONFIG` to a separate configuration file before launch as well. The default is `~/.config/codenomad/config.yaml`. A profile name by itself does not change that file or the shared OpenCode service.

| Isolated by a desktop data profile | Not automatically isolated |
| --- | --- |
| Window/tab restore state, unsent drafts and desktop singleton/backend scope | OpenCode sessions, messages, provider credentials and execution |
| Embedded WebView preview and SideCar storage associated with that profile, subject to OS limits | CodeNomad configuration/preferences, speech keys, SideCars and extension activation when configuration is shared |
| Native preview storage within its profile/configuration scope | Files in opened projects; remote servers' data |

On macOS 14 and later, embedded WebKit previews and SideCars use per-profile `WKWebsiteDataStore` containers managed by macOS outside profile folders. On earlier versions, web previews use shared WebKit storage and SideCars use nonpersistent storage. Do not use profile names as account-security isolation. Installed version and **Update feed** never select another data profile. Unpackaged debug builds use the `dev` profile unless explicitly selected.

## Delete a saved profile {#delete-profiles}

1. Unfold **Data profile** as above and refresh the list if needed.
2. Choose the delete button on the profile to remove. The open profile has none.
3. Confirm only after saving any drafts you need elsewhere and preserving any sign-ins you need. Deleting a profile permanently deletes its unsent drafts. Inspect any incomplete-removal report before retrying.

Deletion removes that profile’s saved tabs, drafts, layout and web data in its profile folders, including for a listed profile from another configuration. It preserves the open profile, OpenCode conversations and project files. A profile that is open or in an unknown state cannot be deleted; close the relevant CodeNomad windows, refresh the list and retry. Unrecognized content is retained and reported.

On macOS, deleting a profile leaves its system-managed WebKit store and website data intact. To reset startup data for the open profile, see [**Clear saved startup state**](#preferences-startup).

## Zoom and panel geometry {#zoom-panels}

Hover over overflowing content to reveal its scrollbar. For a wide Markdown table, drag the bar along the bottom to see the other columns without moving the conversation.

1. Use **View → Zoom In**, **Zoom Out** or **Actual Size** (`Ctrl++`, `Ctrl+-`, `Ctrl+0` on Windows and Linux; `Cmd++`, `Cmd+-`, `Cmd+0` on macOS).
2. Use **Left panel** and **Right panel** at the fixed outer header corners to toggle panels. Pin/unpin drawers when that layout permits it.
3. If controls no longer fit, reduce zoom or widen the window; narrow layouts move controls into menus and close panels that no longer fit.

Main desktop windows enforce a minimum content size (480 × 360 logical pixels), and application zoom scales between 50% and 200%. **Settings** and browser-preview windows have separate size rules.

Panels keep a minimum conversation width (390 pixels). A docked panel that no longer fits closes, the right panel first, and returns when the window has room again unless you closed it while it was docked; a panel you open without room floats over the conversation. Below 420 pixels of conversation width, the timeline hides and its saved preference is preserved. Header actions always move into the overflow menu below 480 pixels of conversation width, and may move there at wider sizes if space is tight. These layout changes preserve your prompt draft and native session. See [Settings and layout](settings.md) and [Browser previews and SideCars](browser-sidecars.md).
