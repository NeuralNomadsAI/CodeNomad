# Settings and layout

Find a setting, what it does and where it is explained.

## Open and find a setting {#open-settings}

1. Choose the **Open settings** gear in the tab bar. Click it again to close.
2. Pick a section. To jump to any section except **General** from anywhere, open the Command Palette (`Ctrl+Shift+P`, or `Cmd+Shift+P` on macOS) and type its name.

Most changes apply at once. Custom colors, fonts, voice providers and **Config Files** have their own **Save**. The **i** beside a setting explains it.

| Section | What you set there | More |
| --- | --- | --- |
| **General** | Language, look, startup, conversation switches, memory | [Language](#language-appearance), [memory](#agent-memory) |
| **Chat** | Telegram, Discord and Slack | [Chat apps](direct.md#chat-apps) |
| **Keyboard shortcuts** | Your own key bindings | [Shortcuts](shortcuts.md#customize) |
| **Notifications** | What notifies you, and where | [Notifications](#notifications) |
| **Voice** | Dictation, playback and voice conversation | [Voice](voice.md#configure) |
| **Remote Access** | Access from your other devices | [Remote Control](remote-control.md#start-and-pair), [direct access](remote-access.md#enable-direct-access) |
| **Servers** | Other CodeNomad servers you saved | [Saved servers](remote-access.md#saved-servers) |
| **OpenCode** | Which OpenCode runs, its updates and logs, launch at startup | [OpenCode](opencode.md) |
| **Providers** | Accounts, models, web search and images | [Providers](providers.md#connect) |
| **Missions** | Defaults for new Missions, subagent depth | [Missions](missions.md#agents-models) |
| **Stats** | Tokens and cost recorded by OpenCode | [Scope](#settings-scope) |
| **SideCars** | Your own web tools, opened in a tab | [SideCars](browser-sidecars.md#register-sidecar) |
| **Config Files** | OpenCode's global configuration files | [Config files](opencode.md#configuration-files) |
| **Advanced** | Less common switches and environment variables | [Advanced](#advanced) |
| **Info** | Version, updates, diagnostics, server restart and support | [Updates](updates.md), [report a bug](support.md#report-a-bug) |

### Details and limits {#settings-scope}

- Some sections and switches appear only where your server and device support them.
- From a project on a saved server, Settings opens on that server. Where there is a **Server** selector, you can choose another. Your device's choices, such as language, look, shortcuts and notifications, stay the same whatever the server.
- **Stats** starts with everything on the connected OpenCode over the last 7 days. It is not your provider's bill or your plan's quota.

## Language and appearance {#language-appearance}

In **General**:

- **Language**: English, Spanish, French, Russian, Japanese, Simplified Chinese, Hebrew, German, Nepali, Turkish or Brazilian Portuguese. This changes only the interface. Messages and agent replies keep their language. If you choose Português (Brasil), help opens in English.
- **Color scheme**: on **Auto**, **Mode** follows your system. **Contrast** does too by default; choose **On** if colors are hard to read. Light and dark keep their own palette.
- Custom colors and **Fonts** (comma-separated names) need **Save**. **Reset** restores them.

The web app follows the browser's language until you choose one. Adding `?locale=fr` to its address overrides it.

## Keep the computer awake {#keep-computer-awake}

**General → Keep the computer awake while CodeNomad is running** is in the desktop app and off by default.

- On: the computer does not sleep while its CodeNomad server runs, even with every window closed.
- Off: it stays awake only while a conversation, Mission or background shell is working.

The screen can still turn off.

## Permissions of new conversations {#new-conversation-permissions}

**General → Autonomous permissions for new conversations** is on by default. New conversations then follow OpenCode's permission rules, which may let an agent edit files and run commands without asking. Turn it off to start them **Supervised**. Existing conversations keep their mode: [change it there](permissions.md#conversation-mode).

## Persistent agent memory {#agent-memory}

Memory lets agents keep useful facts and preferences from one conversation to the next. It is off by default.

1. In **General**, turn on **Memory**.
2. Choose **About you** (every project) or **Project** (the selected project and its worktrees), then open the entry count to list the entries.
3. Select an entry, change **Title**, **Type** or **Text**, and choose **Save**. To drop it, choose **Forget** in its menu.

**Tidy up** asks for confirmation, then opens a new conversation that checks the entries and merges duplicates.

- **Forget** stops agents from using an entry, but the local Git history keeps its text.
- A new entry with a matching title or very similar text replaces the older one. Git keeps the previous text.
- Turning memory off keeps the entries. Memory instructions already given to a conversation can remain if their removal fails.
- **Needs review** marks an entry that could bypass safeguards or expose credentials. Agents do not see it until you correct or forget it.

### Details and limits {#agent-memory-details}

- Up to 60 entries about you and 200 per project, with titles up to 60 characters and text up to 2,000. When it is full, merge or forget entries.
- **New** and **Modified** show what changed since your last visit.
- Memory stays on the CodeNomad server and is not synchronized. Without Git there, it is read-only.
- In a project opened through a saved server, it is that server's memory.

## Panels and Status sections {#panels-status}

Show or hide the side panels with **Left panel** and **Right panel** at the corners of the header, and drag a panel's inner edge to resize it. In a narrow window, a panel opens over the conversation.

**Customize right panel** chooses the tabs and the sections of **Status**. Drag tabs to reorder them (on a touch screen, hold the tab first when they don't all fit), drag a section by its grip to move it, and use **Reset** to restore the built-in layout. New project tabs open on the first visible tab (**Status** by default).

- Hiding a section does not turn off its service or withdraw permissions.
- The **Missions** checkbox also [turns Missions off](missions.md#activation), and an extension checkbox [runs its code](extensions.md#activate-scope) for every project.

## Transcript detail and composer size {#transcript-composer}

**Message content**, in a conversation, chooses [how much detail you see](history.md#operation-reference). Hiding never deletes anything or frees context. To make the message field taller, drag its resize control.

In **General**:

| Switch | Default | Effect when on |
| --- | --- | --- |
| **Show the message timeline** | On | Shows the [timeline](history.md#timeline-navigation). |
| **Put the first/latest message arrows under the timeline** | Off | Moves the two arrows. |
| **Split tool-call diffs** | On | Shows changes side by side instead of in one column. |
| **Automatically expand subsessions** | On | Opens a branch of the list when its subsessions start working or need you. |
| **Queue sent prompts** | Off | A message sent while the agent works [waits its turn](conversations.md#follow-ups) instead of steering it. |

## Notifications and badges {#notifications}

In **Notifications**, choose for each kind of event where it appears: **On screen** (a temporary bubble), **History** (the bell in the tab bar) and **System** (your operating system). Errors always appear on screen and in History.

| By default | Appears |
| --- | --- |
| **A session needs your answer**, **A session finished**, **Direct messages** | System |
| **Updates** | On screen, History and System |
| **Git and files**, **Projects and tabs**, **OpenCode and plugin messages** | On screen and History |
| The others | On screen |

- The first two events concern main conversations, not subagents. A conversation you stop yourself is not announced.
- System notifications need your permission; **Request permission** asks again. They appear when CodeNomad is not focused, or always with **Notify when the app is focused**.
- The Android and iOS apps show system notifications while connected; tapping a Direct alert opens that thread on its server. While the app is suspended, only [**Push notifications**](#notification-details) in a browser or home screen web app arrive.

### Phone alerts and app icon {#notification-details}

- **Push notifications** sends alerts for **Direct messages**, **Needs input** and **Session completed** to a compatible browser or installed web app over HTTPS; on iOS, add CodeNomad to the Home Screen first. The alerts carry no message text. Unpairing or revoking the device stops them.
- The app icon counts unread History entries. With **Show conversation status**, it counts conversations waiting for you or finished and not yet seen; on Windows, the taskbar also shows an amber bar while one waits and a moving bar while one works.

## Advanced options {#advanced}

| Option | Default | Effect |
| --- | --- | --- |
| **Auto-cleanup blank sessions** | On | Creating a conversation [deletes the empty ones](history.md#delete-scrub) of the project. |
| **Keep subagent idle markers** | On | Keeps an unseen marker until you look, instead of five seconds. |
| **Focus existing window on second launch** | Off | Desktop app only. |
| **Provider credit balance** | Off | Adds credit balances to **Usage**. |
| **Hide whitespace-only changes** | On | Unstaged files with only [whitespace changes](files.md#whitespace-line-endings) leave **Changes**, and its bulk actions skip them. |
| **Respect .gitignore files** | Off | Hides ignored files from the Files panel and `@` file search. |
| **Hold long assistant replies** | On | Stops following a reply that grows taller than the view. |
| **Use system regional settings** | Off | Keeps the interface in the selected language while dates, times, numbers and system voice follow your system or browser settings. |
| **Environment Variables** | Empty | [Applied](opencode.md#session-environment) before each prompt or command you send. |

Restoring the previous state and desktop data profiles are in [Desktop windows and data](desktop.md#preferences-startup).
