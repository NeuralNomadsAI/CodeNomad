# Desktop windows and data

How to use several windows, close or quit, and manage what the desktop app saves.

## Windows, tabs and the shared service {#windows-tabs}

Choose **Window → New Window**, or press Ctrl+Shift+N on Windows, Ctrl+Alt+N on Linux or Cmd+Option+N on macOS. To go back to the open window instead when you start CodeNomad again, turn on **Settings → Advanced → Focus existing window on second launch**.

Each window keeps its own tabs and layout. Conversations are shared: any window, and your terminal's OpenCode, can see them.

### Close or quit {#close-quit}

| What you close | What keeps running |
| --- | --- |
| [A project tab](projects.md#close-stop) | Its conversations. If another window shows the same project connection, its tab closes too. |
| A window, or **Quit CodeNomad** | The CodeNomad server, with conversations, Missions and connected phones. |
| **Settings → Info → Troubleshooting → Stop server** | OpenCode only. Missions and phone access wait until you open CodeNomad again, or until your next sign-in with [**Launch at startup**](opencode.md#login-start) on. |

Agents that have CodeNomad's desktop tools can read and use its windows, including **Settings**.

## Desktop launch arguments {#desktop-cli}

| Argument | Effect |
| --- | --- |
| `--new-window` | Opens another window, even when **Focus existing window on second launch** is on. |
| `--uninstall` (Windows) | Removes a per-user installation. Add `--quiet` to do it silently. |

In PowerShell:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

In a Windows shortcut's **Target**, leave out the `&`. On Linux, add the argument after the AppImage name.

To open projects from other computers, see [saved servers](remote-access.md#saved-servers).

## Settings and startup restore {#preferences-startup}

**Settings → General → Restore previous state** brings back your tabs, open conversations, unsent messages, scroll positions, panels, window placement and zoom. Conversations are kept whether it is on or off.

Turning it off erases the saved windows, tabs and unsent drafts at once, without asking, and turning it back on does not bring them back. Save important drafts from every window first.

**Clear saved startup state** erases, without asking, the saved windows, tabs, positions and the history of closed [web previews](browser-sidecars.md#session-browser). Save important unsent drafts from every window first. CodeNomad settings stay.

The **Settings** window shows the project settings of the window that opened it. In a browser and on mobile, settings appear inside the main view.

## Desktop data profiles {#data-profiles}

A data profile keeps a separate set of windows, tabs, drafts and preview sign-ins, for example to test something without touching your usual setup.

1. Open **Settings → General** and unfold **Data profile**.
2. Select a profile, or choose **New profile** and name it.
3. Choose **Restart in …** to switch now. Otherwise it opens at the next start.

| Separate for each profile | Shared by all profiles |
| --- | --- |
| Saved windows and tabs, unsent drafts | OpenCode conversations and provider sign-ins |
| Web preview and SideCar storage (limited on macOS, see below) | CodeNomad settings, project files and remote servers' data |

Do not rely on profiles to separate accounts or for security.

### Choose a profile from outside the app {#profile-variables}

Set these before you start CodeNomad:

- `CODENOMAD_PROFILE` picks the profile; you then cannot choose one in **Settings**. An invalid name stops CodeNomad from starting.
- `CLI_CONFIG` points to another CodeNomad configuration file. The default is `~/.config/codenomad/config.yaml`.

```powershell
$env:CODENOMAD_PROFILE = "review"
```

On macOS, web storage is managed by macOS outside the profile. Before macOS 14, all profiles share web preview storage and SideCars keep none.

## Delete a saved profile {#delete-profiles}

1. Unfold **Data profile** and choose the delete button on a profile.
2. Confirm.

This permanently deletes its drafts, tabs, layout and, on Windows and Linux, preview sign-ins, so save what you need first. OpenCode conversations and project files stay. On macOS, preview sign-ins and other website data stay too.

You cannot delete the open profile, or one that is in use: close its windows and refresh the list. If something could not be removed, CodeNomad says what is left.

## Zoom and panel geometry {#zoom-panels}

- Zoom from 50% to 200% with **View → Zoom In**, **Zoom Out** and **Actual Size** (Ctrl +, Ctrl -, Ctrl 0; Cmd on macOS).
- Open and close the side panels with **Left panel** and **Right panel** in the corners of the header.
- When a window gets narrow, panels close and buttons move into menus. A docked panel comes back when there is room. Your draft is kept.
- To scroll a wide table, hover over it and drag the bar at its bottom.
