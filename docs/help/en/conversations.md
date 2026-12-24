# Conversations

Messages render Markdown, Unicode LaTeX math, code, diffs and supported tool-result images. Inline (`$...$`, `\(...\)`) and display (`$$...$$`, `\[...\]`) LaTeX math render as readable Unicode typography while leaving currency amounts, shell variables and code untouched. Multi-file patches show per-file changes up to the display limit; copying the tool output includes all files. **Message content** changes visibility without deleting stored parts; [History](history.md#operation-reference) distinguishes display controls from cleanup.

Reasoning and tool headers show how long each step took, counting live while it runs; durations under one second are not shown. When **Tokens** is shown in **Message content** (the **Everything** preset shows it), each agent message ends with one token and cost line after its final text. That line adds up the message and the messages holding the tools and reasoning that its **Remove tools and reasoning from this response** action covers, within the loaded transcript; expand it for reasoning and cache counts.

## Mermaid diagrams {#mermaid}

Wide flowcharts can switch to a top-down layout to fit the available width.

Fenced `mermaid` and `mmd` blocks render as native diagrams as complete lines arrive. If a line cannot be drawn, the last valid diagram can stay visible until the block closes. Use **Show source** / **Show diagram** in the code header; Copy keeps the source text. Architecture, kanban and packet diagrams show their source. Rendering is local and network-disabled, with a 50,000-character and 500-edge limit.

## Find and navigate conversations {#navigate-conversations}

1. Select a row under **Sessions**, or use **New session** to start a parent conversation.
2. Click a parent's chevron to expand or collapse its subsessions while keeping their badges intact. Expanded or collapsed, the chevron shows its descendants' most urgent state: needing input, working, compacting or idle; its accessible label counts them. Right-click it and choose **Mark as read** to clear the **Idle** and **Interrupted** badges of the conversation and all its subsessions at once.
3. Use **Search sessions…**, **Main sessions** / **Subsessions**, the worktree filter and **Activity**, **Name** or **Worktree** sorting to narrow the list. In search results, drag across the rows' checkboxes to select or clear several conversations at once.
4. Use the sidebar's **Back** and **Forward** to revisit conversations you displayed.

Click an **Idle** or **Interrupted** badge (**Clear**) to acknowledge it without opening the conversation, or press Enter/Space while it is focused. With a mouse or pen, press a badge and drag across others to clear several; touch drags keep scrolling. Working and pending input/permission indicators stay visible. Viewing clears **Idle**; **Interrupted** requires an explicit clear gesture. Acknowledgements are saved with this window's session state; a new interruption shows the badge again.

Normal browsing is hierarchical; search/filter results are flat entries with each conversation's own identity and worktree. In **Settings → General**, **Automatically expand subsessions** is enabled by default. Visible branches in the selected conversation open when subsessions start working, compacting or awaiting input. Disable the option to keep activity from opening branches; manual expansion and explicit navigation remain available. Open branches, including automatically opened ones, are saved for restoration.

Back/Forward is a per-project-tab, per-window visit history, not list order. The palette's **Previous Session** / **Next Session** instead cycle the visible list.

## Keep conversations in favorites {#favorites}

Hover over or focus a session row to reveal its actions. On touch, the actions are visible without hovering. Use the star button or, when space is tight, open **More actions** (⋯) and choose **Add to favorites** or **Remove from favorites**.

In the tree, requests needing your input come first. Favorites move ahead of other sessions at the same level under the same parent. Each branch keeps its expanded or collapsed state. In search, **Activity** prioritizes matching favorites, including subsessions when shown. **Name** and **Worktree** use their own order.

In session search, choose **Favorites only**. **Show … hidden matches** enables both session types without changing the search, worktree or other filters. **Reset** restores the default filters and sort.

Windows on the same CodeNomad backend share favorites for the same opened folder. Session cleanup keeps favorites and their ancestors; you can still delete them explicitly.

## Export a conversation {#export-conversation}

Open the conversation, then choose **Export conversation (JSON)** in the **Command Palette**. **Partially redact sensitive data** starts checked. IDs, subpaths and permissions may remain visible. Review the file before sharing it. If you clear this option, the file can include private messages, commands and secrets.

Choose **Export**, then select a destination or, on the web, choose **Download JSON**. The file contains the messages OpenCode has finished recording, including those outside the visible history. In-progress replies, shell commands and compactions are omitted. Exports over 32 MiB are refused.

## Import a conversation {#import-conversation}

Choose **Import a conversation…** in the **Command Palette**, then an exported JSON file. The conversation opens in the current project with your own settings for new conversations: the permissions, agent and model saved in the file are ignored. A conversation you already have is left unchanged. Files over 32 MiB are refused.

## Archive and restore {#archive}

Choose **Archive session** in a session row's actions to keep its history while removing its idle branch from normal browsing. The selected conversation and conversations with running work or pending questions remain reachable. Archiving does not stop work, delete messages or change subsessions' own archive flags.

Open **Search sessions…** and choose **Archived sessions** or **All sessions** to find archived conversations. Rows show **Archived** and offer **Restore session**. Enable **Subsessions** to find children independently, including children beneath an archived parent. **Unarchived sessions** filters by each conversation's own flag. Restore an archived ancestor to bring its idle branch back into normal browsing.

## Choose Agent, Model and Thinking {#agent-model-thinking}

1. Use the composer footer's agent and model selectors before sending.
2. If the model exposes variants, select its **Thinking** effort; **Default** leaves the native default in use. The level belongs to the conversation across tabs. New subagents inherit it unless they have their own model.
3. Send the next prompt and check the response's agent/model metadata when diagnosing a result.

A new conversation starts with the agent OpenCode resolves as its default, which a plugin can set, unless you choose another. Subagent profiles are marked with a **subagent** badge in the agent selector and the `@` picker. The selectors' tooltips show their shortcuts.

These are execution choices for subsequent sends, not edits to earlier responses. Reading an old timeline passage does not replace the composer's current choices with historical metadata. Model visibility, favorites and provider connections are managed in [Providers](providers.md).

## Drafts and attachments {#drafts-attachments}

Select message text and right-click the selection. On a phone, the actions appear automatically. **Add as quote** and **Add as code** insert the text at the draft cursor or replace the selected part of the draft. **Copy** puts just the selected text on the clipboard.

With startup restoration enabled, the desktop app restores files and pasted images in saved drafts, within the attachment limits.

Hover over an image attachment to preview it, or use **Enlarge image** on an image attachment or tool image to open it at a larger size.
Use **+** and **−** to zoom, and select the percentage to fit the image to the window. At fit scale, use **←** and **→** to move between images in the same response or attachment group. **Esc** resets the zoom first, then closes the preview.

1. Compose in the selected conversation. Switching conversations retains its draft rather than sending it.
2. Choose **Attach file…** in the composer's **More actions** menu, or drop or paste, for files from this device; or type `@` to select project files, agents or skills.
3. Review the attachment chips and remove anything not intended for the next send.

| Input | Source and effect |
| --- | --- |
| Device attachment | Picker, drop or clipboard reads bytes from the device running the UI; this is not a server path. Type `@` to reference image, audio or video attachments already in the current draft under **Attachments**, inserting a marker such as `[Image #1]` without duplicating the attachment |
| Project `@` reference | Resolves in the conversation's project/Location on the backend, including its worktree. Appending `#7` or `#10-25` and selecting the result attaches a UTF-8 text snapshot of those lines (up to 5 MiB read, counted in the attachment budget); **Tab** completes without reading and **Shift+Enter** keeps the path only |
| Agent mention | Attaches the selected agent reference rather than changing past messages |
| Skill | Searches the Location's skills by name/description and attaches a removable skill selection |

Device files must be readable and fit the attachment budget: at most 20 MiB each, 10 files and 20 MiB total. A rejected file is not attached; review the notice instead of assuming the whole selection succeeded.

A thread in **Direct** takes files too, within the same limits: paste or drop them in its reply field, or use **Attach file…**. When a message with files fails, its **Retry** button shows only while the app still holds them. A sent image appears in its message; select it to enlarge it. After a restart or on another device, this needs the thread's project open; otherwise only the file name shows.

Choosing a skill removes the `@query` token and adds a chip. Sending clears that composer selection, not the instructions already stored by OpenCode with the sent message. Historical messages retain skill labels.

Sending a message returns the conversation to the end, even if you had scrolled up. On desktop, sending moves keyboard focus to the conversation, so arrows, paging and Space scroll it; typing a character returns to the composer with that character. **Clear prompt text** in **More actions** (default **Ctrl/Cmd+K**) clears the composer's draft.

Drafts are client-side working state, not shared native messages. Startup restoration can retain supported composer state, but do not treat an unsent draft or attachment as a backup or assume it appears on another device. Save important text before clearing startup data or closing a client whose restore policy is disabled; see [Desktop](desktop.md).

## Open files from replies {#open-files-from-replies}

1. Agent replies link project files with relative and absolute paths.
2. A path written as plain text or inside inline code becomes a link too when the conversation's worktree is known to contain the file — file names in any writing system included; missing paths stay plain text. In the desktop app, for a project on this computer, folders become links too.
3. A plain click opens the linked file in the file preview, read from the conversation’s worktree.
4. In the desktop app, for a project on this computer, the file preview keeps the text files and images it can show. Folders, other files (videos, PDFs…), paths outside the worktree and `file:` links open with your system, as Ctrl/Cmd-click and middle-click always do; an error appears if they cannot be opened.
5. Elsewhere, modified clicks (Ctrl/Cmd-click, Shift-click, middle-click) and links outside the session's worktree keep normal link behavior.

## Commands and Shell mode {#commands-shell}

1. Type `/` and select a custom command, then supply its arguments. To use an existing draft as the arguments, type `/` at the start and choose the command. The text after the cursor stays in place.
2. For a direct shell command, type `!` at the start of an empty composer — or while reading the conversation with an empty composer — to focus it and enter **Shell mode**.
3. Send the command. The command and its output appear in the conversation like an agent shell call. To leave Shell mode without running it, use Escape, or Backspace in an empty field.

Only known slash-command names take the custom-command route; unknown `/text` is an ordinary prompt. File/image attachments are not sent through that command route and remain available for a later prompt; pasted text used in arguments is resolved into the arguments.

Shell mode runs a native session shell request, not a request for the model to suggest a command. It can change files and start processes on the execution host. Profile environment settings apply before the next prompt, custom command or shell request; they do not restart an existing service. See [Integrations](integrations.md) and [OpenCode setup](opencode.md).

## Steer, Queue and edit follow-ups {#follow-ups}

1. In **Settings → General**, turn on **Queue sent prompts** to queue follow-ups sent while the session is busy; leave it off (the default) to steer the running task.
2. While the session is busy, send a follow-up using that behavior. For the other behavior, choose **Queue message** or **Steer now** in the composer's **More actions** menu, or use the alternate-send shortcut (default **Alt+Enter** on Windows and Linux, **Cmd+Shift+Return** on macOS; see [Shortcuts](shortcuts.md)).
3. In the prompt queue, use **Copy**, **Steer now**, **Move to queue**, **Edit queued prompt** or **Remove queued prompt** while the entry is still pending. A prompt CodeNomad has not yet handed to OpenCode offers the same actions except editing.

| Delivery | Effect |
| --- | --- |
| Steer | Native steering input for the ongoing execution |
| Queue | Native queued follow-up, held for subsequent processing |

At rest, an ordinary send uses the normal immediate route regardless of that switch, and the **More actions** alternative is unavailable. Editing restores a pending prompt and its removable attachments into the composer; **Cancel editing** leaves the edit flow. A prompt already consumed by OpenCode is no longer an editable pending entry. Removing an entry does not undo work already performed.

If a prompt stays unconfirmed after the send attempt ends, choose **Keep as draft**. CodeNomad checks once: if the session is idle and OpenCode reports the exact message ID missing, you can send the draft again. If the session is still running, the message is found, or the check fails, CodeNomad shows why sending remains blocked. Nothing is sent automatically. The original message may still arrive or may have run; check the conversation and prompt queue before sending again.

## Ask a side question with /btw {#side-question}

1. Send `/btw your question` in an existing conversation, or `/btw` to open the side-question window.
2. Read the answer, use **Copy answer**, or choose **Cancel question** while it is pending.
3. Close the window when finished.

This is one separate model request using the session context. It does not run a tool loop, take actions or append its question/answer to the conversation. File/image attachments stay in the composer; pasted text used in the question is included as text.

The side-question window floats as a non-modal overlay over the conversation without shifting the composer; press **Escape** to close it, and send `/btw` again to reopen the last answer without another model request. Closing cancels a pending side request without interrupting the main session. Leaving the active conversation clears this ephemeral window; copy anything you need first.

## Keep working toward a goal with /goal {#goal}

1. Send `/goal` followed by an objective, for example `/goal Make every test pass`. The session keeps working, turn after turn, until OpenCode's goal reviewer decides the objective is met.
2. While the conversation has a goal, **Status** shows it on one line above **Tokens**: its state (**Active**, **Paused** or **Complete**), the objective and the rounds used out of the allowed maximum. Hover or focus the objective to read it whole, with the reason for the last change, such as why the goal paused or was met.
3. Use **Pause goal** or **Resume goal** on that line, or send `/goal pause` or `/goal resume`. Use **Clear goal** or `/goal clear` to remove the goal.

A goal belongs to its conversation: subsessions and forks start without one. OpenCode also pauses a goal itself when you stop the session, when a run fails, when it stops making progress, at its round limit or when the service restarts; resume it to continue. Pausing or clearing does not undo work already done. Without a goal, or with an OpenCode service that has no goal support, the line does not appear.

## Track session automations with /automation {#automations}

1. Create or manage scheduled or event-driven automations in a conversation with `/automation` (or through the agent's automation tools).
2. While the conversation has automations, **Status** lists them above **Tokens** (below **Goal** when one is set): each row shows its state (**Active**, **Paused** or **Done**), name, next run or schedule, and run count. Completed automations stay folded under **Done (N)** until expanded.
3. Hover or focus a row to read its trigger, schedule and last output, or click it to open its details window. Use **Run now** (for active timed automations when supported by OpenCode), **Pause automation**, **Resume automation**, or **Delete automation** on a row to control it directly. While a run is in progress, the row shows **Running** and hides **Run now**.
4. **Edit automation** changes the name, schedule, prompt and expiry of a timed prompt automation, keeping its history. Write times like `2027-01-31T09:00` or `in 8 hours`, and empty **Expires** to remove the expiry. Shell, code and event-triggered automations are changed through the agent. If the automation changed meanwhile, nothing is saved.

Only automations belonging to the active conversation are shown. Deleting an automation cannot be undone and does not revert work already performed. Without automations, or with an OpenCode service that does not expose the automation API, the block does not appear.

## Follow session background jobs {#background-jobs}

1. Open **Status** in the right panel while a conversation is active and expand **Background Jobs**, separate from worktree **Background Shells**.
2. Each row shows a non-shell background task (**Subagent**, **Image**, **Video** or **Code Mode**) with its state (**Running**, **Completed**, **Failed** or **Cancelled**), title, real progress bar when reported, phase or status message and remaining estimate while running. Hover, focus, press `Enter` or `Space`, or tap a row to read its full bounded details.
3. When more than 32 jobs are listed, use **Previous page** and **Next page** to browse every entry. Collapse **Background Jobs**, hide it or reorder it from **Customize right panel**.

A running row has a **Stop** button that stops that job without a confirmation; the row then shows the state OpenCode reports. The button is absent when OpenCode cannot cancel jobs. The section starts collapsed, loads only after you expand it for the active conversation, collapses again when you switch conversations, refreshes on job update events while expanded, shows **No background jobs.** when none are present and shows **Retry** if a temporary read fails. If an OpenCode service does not expose the jobs route, the section stays hidden.

## Fork, undo and recover a failed run {#fork-errors}

Undo removes the chosen message and everything after it, and puts its text back in the composer, replacing the draft. It stops a running reply first. In a Git repository, files go back too: those the removed replies changed return to their earlier state, and lose what you or another conversation in the same folder changed in them since. Files that Git ignores and new files over 2 MiB stay as they are, as do all files in a folder without Git. Until you send a new message or compact the conversation, **Redo Last Message**, above the conversation, restores the messages and the files, replacing any later change to those files. To go back without touching any file, use **Fork after this message** on the last reply you want to keep. Undo and technical cleanup require server support.

1. Choose **Fork after this message** to start a separate conversation from that point. The copy appears at the top level of the session list. The original stays intact. A long conversation takes a while to copy: the button shows it running and you can keep working. The copy opens when ready if you are still on the original; otherwise it appears in the session list.
2. For undo, review **Undo changes up to here (deletes messages)** carefully. The palette offers **Undo Last Message** at the latest turn when there is an undoable user message, and **Redo Last Message** when there is a staged undo.
3. If execution fails, inspect the response error and any **Send failed** details before sending again.

Forking copies conversation context through the selected point; it does not create a Git worktree or isolate files. Use a fork when you want an alternative discussion without rewriting the original path.

A **Retrying** status with a countdown means OpenCode is retrying a provider error on its own; wait for it or stop the session rather than sending again. A failed run may already have executed tools: inspect [Files](files.md), pending [requests](permissions.md) and native activity before retrying. **Stop session** interrupts execution, not a rollback of file or external-service changes.

**Reconnecting** can mean CodeNomad is restoring the event stream or refreshing conversation history. In an already-loaded conversation, you can send ordinary messages while the transcript catches up after reconnection, unless an older-page request was in flight at disconnect. Actions that use the transcript, such as `/undo`, wait for the refresh. A rejected send keeps the draft and shows an error. If a prompt stays unconfirmed, [check it with **Keep as draft**](#follow-ups). An unconfirmed slash command waits for its receipt. Reconnecting never resends either automatically.

Autosave may drop the oldest unconfirmed prompt or command receipts for closed conversations. A dropped receipt no longer blocks sending after a restart.
