# Keyboard shortcuts

`Mod` means `Ctrl` on Windows and Linux, and `Cmd` on macOS. These are the defaults: you can [change them](#customize).

## Everyday shortcuts {#renderer-defaults}

| To | Press |
| --- | --- |
| Find any action (Command Palette) | `Mod+Shift+P` |
| Start a conversation | `Ctrl+Alt+N` in the Windows app, `Mod+Shift+N` elsewhere |
| Open a [new tab](projects.md#new-instance-launcher) | `Mod+N` |
| Previous or next conversation | `Mod+Shift+[` or `Mod+Shift+]` |
| Previous or next project tab | `Mod+[` or `Mod+]` |
| Send the message | `Enter` |
| Start a new line | `Shift+Enter` or `Mod+Enter` |
| Stop the agent | `Escape` twice, within a second |
| Search the conversation history | `Mod+F` |
| Go to the message field | `Mod+P` |
| Choose the model | `Mod+Shift+M` |
| Dictate | `Mod+Shift+D`: tap to start and stop, or hold to talk |
| Close the conversation view (nothing is deleted) | `Mod+Shift+W` |
| [Close the project tab](projects.md#close-stop) | `Mod+W` |

### Other defaults {#more-shortcuts}

| To | Press |
| --- | --- |
| Project tab 1 to 9 | `Mod+1` to `Mod+9` |
| Conversation 1 to 9 in the list | `Mod+Shift+1` to `Mod+Shift+9` |
| Rename the focused project tab | `F2` |
| Previous or next message of yours | `Alt+ArrowUp` or `Alt+ArrowDown`; `Mod+Alt+ArrowUp` or `Mod+Alt+ArrowDown` on macOS |
| Previous or next search result | `Shift+Enter` or `Enter` |
| Choose the agent or the model variant | `Mod+Shift+A` or `Mod+Shift+T` |
| Open the OpenCode settings | `Mod+Shift+L` |
| Previous or next prompt, in the message field | `ArrowUp` or `ArrowDown` |
| Erase the message being written | `Mod+K` |
| Leave the message field or shell mode | `Escape` |
| Send [the other way](conversations.md#follow-ups) (queue or steer) | `Alt+Enter` or `Mod+Shift+Enter`; only `Cmd+Shift+Enter` on macOS |
| Move blocking tools to the background | `Mod+B` |
| Send a side question (`/btw`) | `Mod+Enter` |
| Save the open file | `Mod+S` |

If your configuration sets `promptSubmitOnEnter` to `false`, `Mod+Enter` sends and `Enter` starts a new line.

## Find any action {#discover-commands}

Open the Command Palette and type part of a name. It finds actions, settings sections, conversations already loaded in your open projects and files of the current project. Commands you defined are in the `/` menu of the message field.

**Open help**, also under **Help → CodeNomad Help**, opens this guide in your browser.

## Record, disable and reset {#customize}

1. Open **Settings → Keyboard shortcuts** and find the action with **Filter shortcuts**.
2. Choose **Edit**, then press the keys. They are saved at once.
3. **Clear shortcut** removes it, **Reset** restores the default and **Reset all** removes all your changes.

A warning shows when two actions share keys: change one of them. Actions such as **Compact Session** have no shortcut until you give them one.

Your shortcuts apply everywhere the same CodeNomad configuration is used. They do not change OpenCode's own shortcuts or the menu shortcuts below. `F6` and `Shift+F6` are reserved to move between areas of the window.

## Menu shortcuts {#native-keys}

The desktop menus have fixed shortcuts that you cannot change.

| Menu action | Windows | Linux | macOS |
| --- | --- | --- | --- |
| New Window | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Close Window | Menu / window close | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Minimize | Window control | Window control | `Cmd+M` |
| **Reload** and **Force Reload** | `Ctrl+R`, `Ctrl+Shift+R` | `Ctrl+R`, `Ctrl+Shift+R` | `Cmd+R`, `Cmd+Shift+R` |
| **Actual Size**, **Zoom In**, **Zoom Out** | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Cmd+0`, `Cmd++`, `Cmd+-` |
| **Toggle Full Screen** | `F11` | `F11` | `Ctrl+Cmd+F` |
| **Toggle Developer Tools** | `Ctrl+Alt+I` | `Ctrl+Alt+I` | None |

In a browser tab, the browser keeps some keys for itself, such as `Mod+N`, `Mod+W` or `Mod+Shift+N`: record other ones, or install the web app. If a shortcut never reaches CodeNomad, choose another rather than changing system-wide keys or security settings.

## Keyboard layouts and text entry {#layouts-ime}

Number and bracket shortcuts follow the position of the key, so they work on AZERTY and QWERTZ keyboards. The Windows, macOS, and Linux apps, Chrome and Edge show the character on each key, such as `Ctrl+&` for the first tab on French AZERTY. Elsewhere, you see the US character.

With the conversation or nothing focused, typing goes to the message field. While you compose characters with an input method, keys type text.
