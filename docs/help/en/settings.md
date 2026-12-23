# Settings and layout

The desktop **Settings** window uses the selected project's server for project settings, providers and statistics. **Memory** and **Tidy up** use that server on local and direct connections and are unavailable through the saved-server relay. An unavailable server keeps project controls inactive. Device settings and SideCars stay local. Images and Web search settings follow the project's server, including that server's global defaults.

## Open settings and identify the scope {#open-settings}

1. Use the **Open settings** gear in the tab bar. Click the gear again to close the window. The desktop app opens a native window, including from saved remote projects. Browser and mobile apps show settings inside the main view.
2. Select a section. **Manage Providers** in the model selector and the gear in notification history open their sections directly. The gear in the Missions panel opens **Settings**; select **Missions** there.
3. Check the setting's scope and any **Save** action before leaving.

Most choices apply immediately, including Mission preferences, which save each change as you make it. Voice providers, voice names, custom palette colors and Config Files keep an explicit **Save**. Click, press Enter or tap the **i** beside a setting's title for a short explanation, and again to close it. When the setting has its own help section, the **i** opens that section in your interface language, in the system browser or a separate browser tab. **Settings → Info** also holds the **Support CodeNomad** card: **Sponsor or contribute** opens the [Support CodeNomad](sponsor.md) page.

| State | What it controls |
| --- | --- |
| CodeNomad configuration | Shared UI preferences and **Server setting** controls, including voice providers and Voice choices, SideCars, Remote Control and Environment Variables. |
| Voice engines | The [desktop dictation engine](voice.md#desktop-dictation) applies across projects on this device. The [conversation engine](voice.md#conversation) is selected for the desktop profile or the browser profile and connected server. |
| Window/project-tab layout | CodeNomad view state: open panels, selected tabs, reader state and restorable drafts and layout. |
| Global/Project OpenCode settings | Native plugin/configuration changes at their displayed scope. Project controls require an active project/Location. |
| Desktop data profile | Native windows, restore state and browser storage, independently of the configuration file and shared OpenCode service. See [Desktop windows and data](desktop.md). |

The selected right-panel tab and Files mode are saved separately for each project tab. Your latest explicit choices supply defaults for new tabs; panel sizes, tab order, customization and appearance remain shared layout/preferences.

**Stats** defaults to **Entire service** (all projects, independent clones and subsessions on the connected OpenCode service) with **Tools** set to **None** for the last 7, 30, 90 or 365 days. Use **Scope** to filter to the **Current project** (the opened workspace's OpenCode project; workspaces in the shared global scope report an error instead of falling back to the service), **Tools** to show **Summary** totals or per-tool **Detail** (including median duration), and **Previous period**, **Next period** and **Latest** to step through contiguous non-overlapping windows with their exact effective dates (**Next period** stays aligned to the initial window until you choose **Latest**). It needs an open project and shows OpenCode's recorded tokens and cost, not provider invoices or subscription allowances; previous saved totals can appear only while refreshing the default service view. Large model or tool tables paginate in 25-row pages across all returned items using **First**, **Previous**, **Next** and **Last**, and windows that exceed server size limits ask for a shorter period or fewer tool details. Plan quotas belong to the **Usage** Status section.

## Language and appearance {#language-appearance}

1. In **General**, select **Language**: English, Spanish, French, Russian, Japanese, Simplified Chinese, Hebrew, German, Nepali or Turkish.
2. In **Color scheme**, choose **Mode**: **Auto**, **Dark** or **Light**. Auto follows the operating system.
3. Beside **Mode**, choose **Contrast**: **Auto** (the default) follows the system's contrast preference; **On** increases contrast with any palette; **Off** uses normal contrast.
4. Choose a palette for the displayed appearance. Light and dark selections are saved independently; Auto uses the matching one.
5. For custom colors, use the swatches and **Save**; **Reset** restores a built-in palette's colors. Use **New** to name a separate palette and **Delete** to remove one you created.
6. In **Fonts**, optionally enter comma-separated font names for **Interface font** and **Monospace font**, then choose **Save** (or press Enter). Use **Reset** to return to the default fonts.

Contrast applies and saves immediately, independently of **Save** for colors. It adapts rendering while preserving your selected palette, editable colors and conversation draft. The **i** shows the current contrast state in Auto.

The UI updates without restarting a conversation. Hebrew uses right-to-left layout; code and technical values remain readable in their own direction. Language selection changes interface text, not the language of existing messages or agent instructions. Native desktop menus switch to the interface language once a CodeNomad window has loaded. In the web app, the interface follows the browser's language until a language is selected in Settings, which works before signing in and keeps the choice on the device until a connected server's settings take over; adding `?locale=<code>` to the web address overrides it.

If colors become hard to read, set **Contrast → On**. You can also select a built-in palette or reset the edited one. Switching palettes can ask you to discard unsaved color edits; your conversation draft is preserved.

## Keep the computer awake {#keep-computer-awake}

In the local desktop app, **Settings → General → Keep the computer awake while CodeNomad is running** is off by default. Turn it on to prevent system sleep on Windows, macOS, and Linux for as long as the local desktop server runs, even with all windows closed or after starting at login, until you quit the server completely. With it off, active agent sessions, running Missions, and a background shell in the displayed conversation still prevent system sleep; once work finishes, the system sleeps normally. The screen can turn off in either case.

## Autonomous permissions for new conversations {#new-conversation-permissions}

In **Settings → General**, **Autonomous permissions for new conversations** is on by default so new top-level conversations you create in CodeNomad start in **Autonomous** mode. Turn it off to start new conversations in **Supervised** mode. This leaves existing conversations unchanged. To change one, open [Status → Permissions](permissions.md#conversation-mode) in that conversation.

## Persistent agent memory {#agent-memory}

Review and edit memory on a local or direct connection. Paired browsers and installed PWAs using Remote Control or direct HTTPS require `ui.settings.multiBackend: true` in the host's `config.yaml`.

In **Settings → General**, find **Memory**. Memory is off by default. Enable it to let the agent keep useful facts and preferences across conversations. The switch applies to the connected CodeNomad configuration; disabling it retains saved entries and their history. While it is off, agents cannot use the memory tool. Changes take effect within a few seconds without restarting. On the next prompt, CodeNomad attempts to remove memory instructions already attached to the conversation. If cleanup fails, those instructions can remain attached.

- **About you**: up to 60 entries shared across projects using this configuration.
- **Project**: up to 200 entries. This interface uses the project selected in the desktop **Settings** window, or the main window's active project in embedded **Settings**. The server identifies the repository by its normalized Git remote address, falling back to its local repository path; worktrees share this memory. Open a project to select this scope.

1. Select a scope, unfold its entry count (for example **7/200**) and select an entry. **New** and **Modified** mark changes since this browser or desktop view last showed that scope's entries; the folded count line repeats them, and they stay visible during the current visit.
2. Edit **Title**, **Type** (**Fact**, **Preference** or **Reference**) and **Text**, then **Save**. Titles allow 60 characters and text 2,000. **Cancel** restores the selected entry's saved content. If another writer changed it, use **Reload** and review before saving again.
3. To remove an entry, open its action menu and confirm **Forget**. It leaves active memory; local Git retains its history, including the old text. Treat forgetting as removal from agent use, not secure erasure.
4. If memory is full, merge or forget entries before retrying. Matching titles or strongly overlapping text replace an existing entry while Git keeps its previous text.

**Needs review** marks suspected instructions that could bypass safeguards or expose credentials. Such entries remain editable here, count toward the limit and are excluded from agent titles and reads. Checks run on every read; correct the content and save, or **Forget** it.

**Tidy up** asks for confirmation, then opens a new conversation in the project shown in **Settings** to verify and merge the selected scope. It preserves unverifiable entries and external references and reports its changes. It requires an open project and enabled, readable, writable memory with at least one unflagged entry.

Memory is agent-maintained. An agent already keeping memory elsewhere, such as `.claude/…/MEMORY.md`, records a **Reference** to it; external memory files stay under their own management. Storage is local-only, without remote synchronization. See [Desktop windows and data](desktop.md) for configuration and profile boundaries.

## Panels and Status sections {#panels-status}

**Status** comes first by default; a saved tab order takes precedence. It stays available. In **Customize right panel**, its chevron folds or unfolds the list of section checkboxes without hiding the sections themselves.

Drag a docked panel's inner edge to resize it.

1. Use **Left panel** and **Right panel** at the outer header corners, or their **View** menu items, to show or hide each panel.
2. Open **Customize right panel** in the right panel. Use checkboxes to choose built-in tabs and Status sections; at least one Status section remains visible. Drag across these checkboxes with a pointer to toggle several at once.
3. Drag right-panel tabs to reorder them. Use **Reset** to restore built-in layout choices.

Reorder any Status section by dragging its grip or with Up/Down keys. Visibility and order persist across reloads.

Status includes token information, Permissions, provider Usage, background shells, MCP and Plugins. While the conversation has a [goal](conversations.md#goal), a goal line above these sections shows it; that line is not a section and cannot be hidden or moved. Hiding a section does not disable its service or revoke permissions. Narrow layouts close panels that no longer fit instead of squeezing the conversation; a panel opened there floats over it, and opening one floating panel closes the other.

Built-in layout belongs to the window. The [Missions checkbox](missions.md#activation) also changes Global plugin activation and is skipped when dragging across checkboxes. Extension checkboxes activate code across all projects using the configuration. **Reset** does not change extension consent. See [Panel extensions](extensions.md).

## Transcript detail and composer size {#transcript-composer}

1. Open **Chat** to choose transcript detail defaults. Presets are **Nothing**, **Minimal**, **Balanced** and **Everything**; individual changes produce **Custom**.
2. Set each row's **Default state** (**Hidden**, **Collapsed** or **Expanded**), or use the conversation's **Message content** popup, which shares these choices. For **Tool groups**, **Disabled** gives each call its own card; **Collapsed** and **Expanded** set how groups open.
3. In **General**, check **Show the message timeline**, **Put the first/latest message arrows under the timeline**, **Split tool-call diffs** and **Queue sent prompts** (queue prompts sent while a session works instead of steering it) as needed.
4. Resize the composer using its resize control; long drafts scroll inside the field.

The timeline has one marker for each reply, thinking block, tool, compaction and system context shown in the conversation, in the same order. Its markers follow **Message content**: hiding a tool type, thinking or system messages there also hides their markers, except a tool with a pending permission, and **Nothing** hides every tool marker. Visibility and expansion settings only change presentation. They do not remove stored tools/reasoning or compact the model context. See [History and cleanup](history.md) for destructive operations.

Manual composer sizing uses the conversation height without the on-screen keyboard: minimum 8% with a 44 px floor, maximum 60%. Narrow width and long text do not raise those limits. When the keyboard opens, the field can shrink temporarily to leave room for controls and messages, without changing the saved height proportion. An expanded permission/question temporarily minimizes the composer without changing its saved height or draft. Collapse or settle the request to resume resizing.

## Notifications and badges {#notifications}

For a project tab on another CodeNomad server, notifications include the server name. **View conversation** opens that exact project and conversation; detaching the server clears its notices.

Compaction of technical Mission sessions is silent.

1. Open **Notifications**. For each kind of notification, check where it appears: **On screen** (a temporary bubble), **History** (kept in the notification history of the bell in the tab bar) and **System** (an operating-system notification). Drag across a row or column of boxes to set several at once.
2. Checking a **System** box asks for permission if needed. Under **System notifications**, **Request permission** asks again while permission is missing.
3. Enable **Notify when the app is focused** to keep system notifications while this window is focused. Otherwise they appear whenever it is not, even if it stays open on screen.

By default, **A session needs your answer** and **A session finished** go to System only, so passing session states do not pile up in History; they concern main sessions, not subagents, and a session you stop yourself is not announced. Errors always appear on screen and in History, whatever the table says, and short progress messages stay on screen only.

Browser/OS permission belongs to the device and application origin; a saved preference cannot override a denial. If blocked, enable notifications in browser or operating-system settings, then return here. Unsupported environments, including the Android app, keep the **System** column and **Notify when the app is focused** disabled (in-app notifications and history still work).

The bell/history unread count, which only counts notifications routed to History, drives the browser favicon dot and native application badge. Viewing a conversation marks its notifications as read. Under **App icon**, **Show conversation status** makes the icon count conversations waiting for an answer or finished and not yet viewed instead; on Windows, the taskbar button also shows an amber bar while one waits and a moving bar while one works.

If your system supports notification actions, clicking a notification opens the conversation if it’s still open. Whether the window comes to the front depends on your desktop environment.

In a supported HTTPS browser or installed web app (add CodeNomad to the Home Screen first on iOS), **Push notifications** lets you enable background Web Push alerts for **Direct messages**, **Needs input** and **Session completed**. Push alerts show generic labels without message text or session IDs; after authentication, opening one shows the Direct thread or the conversation it is about, and unpairing or revoking the device unsubscribes it automatically.

## Advanced options {#advanced}

Click or tap the **i** beside an unavailable switch to learn why it is disabled. Config Files reports JSON/JSONC syntax errors by line and still lets you save.

Config Files requires a connection to a running OpenCode service. If a save reports a conflict or a possible partial write, CodeNomad keeps your draft. Copy any edits you want to keep before reloading the file. Older servers can save without checking for changes on disk. A newer client cannot confirm a save if an older server’s reply is lost: the older server does not return the resolved path or content hash.

1. Open **Advanced**.
2. Check or clear only the options you need; each change saves through CodeNomad preferences. To change the session execution environment, expand the folded **Environment Variables** group at the end.

| Option | Effect and caution |
| --- | --- |
| Auto-cleanup blank sessions | Creating a session cleans up blank sessions in the current project. Tabs on other servers keep their visit history. Leave off to retain blank sessions. |
| Keep subagent idle markers | Retains unseen idle markers until viewed rather than hiding them after five seconds. |
| Focus existing window on second launch | Native desktop only; changes second-launch window behavior, not tab creation. |
| Provider credit balance | Shows supplemental balances in Usage; it does not buy credits or switch accounts. |
| Hide whitespace-only changes | Omits whitespace/line-ending-only unstaged files from Changes and its bulk actions; staged files stay visible. See [Files](files.md). |
| Respect .gitignore files | Off by default. When enabled, hides gitignored files and folders from the Files panel (Workspace) and `@` file search; `.ignore` rules (including `!` negations) always apply to `@` search. See [Files](files.md). |
| Hold long assistant replies | Stops automatic following when a streaming reply grows beyond the viewport. |
| Environment Variables | Applied server-side before each prompt or session command; reads do not update already-running execution. See [OpenCode setup](opencode.md). |

For keyboard configuration use [Keyboard shortcuts](shortcuts.md); **Voice** groups [Dictation, Playback and Conversation](voice.md). Startup restore and desktop data profiles are covered in [Desktop windows and data](desktop.md).
