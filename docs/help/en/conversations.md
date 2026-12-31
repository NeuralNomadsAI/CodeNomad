# Conversations

A conversation is where you ask an agent for something and follow its work. It belongs to one folder and keeps its own agent, model and draft. The app also calls it a session.

## Start or reopen a conversation {#navigate-conversations}

- To start one, choose **New session**. It begins with your default agent and permissions.
- To reopen one, select it under **Sessions**. If the list is long, use **Search sessions…**. When you switch back, you return to where you were reading.

When a Mission or another device starts a conversation in this folder, it appears in the list automatically. A missing conversation may belong to another folder or worktree, or be [archived](#archive).

With **Restore previous state** on, the desktop and mobile apps reopen the conversation at your saved reading position. If the message is gone, you return to the latest messages.

## Write and attach {#drafts-attachments}

Write in the message field and press Enter to send. Use Shift+Enter for a new line. Your draft stays with its conversation when you switch.

- **Files and images from this device**: paste them, drop them on the message field (also in a browser), or choose **More actions → Attach file…**. Up to 10 files and 20 MiB in total.
- **Files of the project**: type `@` and part of the name. Add `#10-25` to attach only those lines.
- **An agent or a skill**: type `@` and its name.
- **Part of a message**: select the text, right-click, then choose **Add as quote** or **Add as code**.

Check the attachments above your text before sending. If a file is refused, a notice says why and the others stay.

### Details about drafts and files {#draft-details}

- Drafts stay on this device. With **Restore previous state** on, their files and images also come back after you restart the app or reload the browser tab.
- `@` also finds the images, audio and video already attached to the draft and inserts a marker such as `[Image #1]`, so you can say which one you mean.
- After `@file#10-25`, **Tab** completes the name only and **Shift+Enter** inserts the path without the text. A file can be read up to 5 MiB.
- Click **Enlarge image** to zoom in on an image. The arrow keys show the next one and **Esc** closes it.
- **More actions → Clear prompt text** empties the draft.

## Change the agent, model or thinking {#agent-model-thinking}

Use the selectors below the message field, even in a folder with no conversations yet. You can change them at any time: before your first message they apply to the new conversation, and inside a conversation they apply from your next message while keeping its history.

- **Agent**: how it works. Plan and Build, for example, are agents.
- **Model**: only the models you kept visible in [Providers](providers.md#models) appear.
- **Thinking**: how long the model reasons, when it offers a choice. New subagents use the same level unless they have their own model.

## Send while the agent works {#follow-ups}

You do not have to wait. A message sent during the work shows as **Steering**: the agent takes it into account as it goes.

To have it handled after the current work instead, choose **More actions → Queue message**, or press Alt+Enter (Cmd+Shift+Return on macOS). To make this the default, turn on **Queue sent prompts** in **Settings → General**; the same shortcut then steers.

While a message waits, you can copy, edit or remove it, or change it from one to the other.

To stop the agent, press Esc twice or choose **Stop session**. What it already did stays done. If a message still shows as **Steering**, the agent then moves on to it.

## Undo, redo or fork {#fork-errors}

- **Undo** goes back to before one of your messages. Choose **Undo changes up to here (deletes messages)** on that message, or type `/undo` for the last one. Its text returns to the message field so you can change it.
- **Redo** restores what you undid, until you send a new message: choose **Redo Last Message** or type `/redo`. It also puts the files back as they were before the undo, so later edits to them are lost.
- **Fork** starts a new conversation from a point you choose and leaves the original alone. Choose **Fork after this message**.

**Undo also restores files.** Every file that changed while the agent worked after that message, whoever changed it, returns to its earlier state. Anything you or another conversation changed in it since is lost too. To go back without touching any file, use a fork.

This needs a Git repository. In a folder without Git, files stay as they are. So do files that Git ignores and new files over 2 MiB.

A fork copies the conversation, not the files: both conversations work in the same folder. To separate their files, use a [worktree](projects.md#select-create-worktree).

## When a reply fails or stops {#failed-reply}

- **Retrying**, with a countdown: OpenCode is trying again on its own. Wait, or stop the session.
- **Send failed**: your text is still in the message field. Read the error, then send again.
- **Reconnecting**: CodeNomad is catching up. Nothing is sent twice.
- **Keep as draft**: CodeNomad could not confirm that your message arrived. Choose it to check. You can send again once CodeNomad has confirmed that OpenCode never received it.

An agent that failed may already have changed files. Look at [Files](files.md) before you ask again.

## Use commands {#commands-shell}

Type `/` to see the available commands:

- `/compact`: summarize the conversation to free up context. Earlier messages stay readable.
- `/undo` and `/redo`: go back, then forward again.
- `/btw`: [ask a question on the side](#side-question).
- `/goal` and `/automation`: [keep going until a result](#goal), or [run later](#automations), when your OpenCode offers them.
- Your own [custom commands](integrations.md).

### Run a shell command yourself {#shell-mode}

Type `!` in the empty message field, then your command. It runs at once in the conversation's folder, and its output joins the conversation. Press Esc to leave without running anything.

### Ask on the side with /btw {#side-question}

Send `/btw` and your question while the agent works. The answer opens in its own window and does not become part of the conversation. The model answers from the conversation but cannot use tools or change files. Copy what you want to keep: the window is cleared when you go to another conversation.

## Keep working toward a goal {#goal}

Send `/goal` and the result you want, for example `/goal Make every test pass`. The agent continues, turn after turn, until OpenCode judges that the goal is met.

**Status** shows the goal, its progress and buttons to pause, resume or clear it. OpenCode also pauses it when you stop the session, when a run fails or no longer makes progress, when it reaches its maximum number of rounds, or when OpenCode restarts. Resume it to continue.

For longer work shared between several agents, use a [Mission](missions.md).

## Run something later or repeatedly {#automations}

Ask the agent, or use `/automation`, for example to check a build every hour. The result arrives in this conversation.

**Status** lists the conversation's automations. From there you can run one now, pause it, change it or delete it. Those that run a command or wait for an event are changed through the agent.

An automation belongs to one conversation. For repeated work that needs a plan and several agents, use a [scheduled Mission](missions.md#daily-schedules).

## See what runs in the background {#background-jobs}

Open **Status** in the right panel:

- **Background Jobs**: subagents, images and videos in progress for this conversation. Select one for its details, or choose **Stop**.
- **Background Shells**: commands still running in this folder, such as a development server. Click one to read its output. **Stop and remove** ends the command.

To free an agent that is waiting for a long command, press Ctrl+B (Cmd+B on macOS): the command continues in the background.

## Open the files an agent mentions {#open-files-from-replies}

Click a file in a reply to read it in CodeNomad. Files outside the project are read-only. The desktop app uses your system for local folders and files it cannot display.

[Opening outside CodeNomad](browser-sidecars.md#links) uses the original local file. For a remote file, only the external action makes a copy: in **Downloads/CodeNomad** on desktop, through the share sheet on a phone, or, in a browser, with **Download a copy** from the link's menu. Editing the copy leaves the original unchanged.

## Organize your conversations {#organize}

### Read the list {#session-list}

An agent can hand part of its work to a subagent, which gets its own conversation below the first one. Click the chevron to show or hide these subsessions.

- Conversations marked **Working**, and those being compacted, are busy.
- A conversation that needs your answer comes first in the list.
- **Idle** means the agent finished since you last looked. Opening the conversation clears the badge.
- **Interrupted** means the work stopped before its end. Click the badge to clear it.

To clear many badges, drag across them with the mouse, or right-click a chevron and choose **Mark as read**.

You can filter by worktree or by **Main sessions** and **Subsessions**, and sort by **Activity**, **Created**, **Name** or **Worktree**. The chosen sort stays active after you close the filter bar. In search results, drag across the checkboxes to select several conversations. **Back** and **Forward** return to those you visited.

Subsessions open in the list when they start working. To keep them closed, turn off **Automatically expand subsessions** in **Settings → General**.

### Favorites {#favorites}

Hover over a conversation and choose the star. Favorites come first in the list, and cleanup keeps them.

### Archive {#archive}

Choose **Archive session** to remove a conversation from the list without deleting anything. To find it again, open **Search sessions…**, choose **Archived sessions**, then **Restore session**.

### Export {#export-conversation}

Open the command palette and choose **Export conversation (JSON)**. **Partially redact sensitive data** is on: it hides much, not everything, so read the file before you share it. A reply still being written is left out.

### Import {#import-conversation}

Choose **Import a conversation…** in the command palette, then the exported file. It opens in the current project with your own permissions, agent and model. Files are limited to 32 MiB both ways.

## What messages show {#message-display}

Replies show formatted text, code, diffs, images and mathematics. Reasoning and tools show how long they took. To see more or less detail, use **Message content**: it hides, it never deletes. Its **Everything** preset adds the tokens and cost of each reply.

Select a thinking or tool row to expand it; grouped thinking rows show total duration and step count. On desktop, hovering or focusing a tool row replaces its status and duration with its action buttons (a running tool keeps its background action visible). On touchscreens, narrow screens, or when a panel floats, tap **⋯** at the end of the row for actions while keeping status and duration visible. On compact screens, completed and running tool rows show only their icon and duration; error and pending rows keep their label.

### Diagrams {#mermaid}

Agents can draw diagrams with Mermaid. Choose **Show source** to read the text behind one. Diagrams are drawn on your device. Very large ones, and the architecture, kanban and packet types, show their source only.
