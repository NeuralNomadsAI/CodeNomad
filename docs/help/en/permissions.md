# Questions and permissions

An agent stops when it needs your answer: a question, a form to fill in or a permission to approve. The request appears just above the message field.

## Find a request {#request-dock}

1. Select a conversation marked **Needs Input** or **Needs Permission**, or click the pending requests of the project.
2. Read what is asked, and which conversation asks.
3. Answer it. With several requests, use **Previous request** and **Next request**.

A request from another conversation starts closed: expand it to answer without leaving yours, or choose **View conversation** to go there. **Collapse requests** only hides it: nothing is answered or refused.

## Answer a question or a form {#answer-questions-forms}

1. Fill in the fields or pick a choice. Some choices let you type your own answer.
2. Choose **Submit**. **Cancel** tells the agent you will not answer.

Questions also appear in **Direct**, and in Telegram, Discord or Slack when [connected](direct.md#chat-apps). Answering in one place closes it everywhere. A question asked while the CodeNomad server was disconnected stays in CodeNomad only. Some forms have **Open external form**, which continues in your browser.

### Keyboard shortcuts and details {#question-keys}

- Outside a text field, `1` to `9` picks an option. For a single question with one choice, this submits it.
- `Shift+Enter` selects without submitting. `Enter` moves on or submits once everything is answered.
- In your own answer, `Enter` adds a line and `Ctrl+Enter` (`Cmd+Enter` on macOS) submits.
- Just after a question appears, the keys that submit wait a moment, so that you do not answer by accident.
- With multiple choices, separate your own values with commas.

## Approve or deny a permission {#permission-decisions}

You cannot approve a permission from a Direct thread or a chat app.

1. Read the command or action, and the **Requested diff** for a file change.
2. Choose **Allow Once** or **Deny**. With **Deny**, you can write what to do instead.

| Choice | What it does |
| --- | --- |
| **Allow Once** | Approves this request only. |
| **Always Allow** | Also approves matching requests later, as OpenCode saves them. Shown only when possible. Read what it covers. |
| **Deny** | Refuses this request. It does not undo what was already done. |

When the request has the focus, `y` allows once, `Shift+A` always allows, and `n` or `Esc` denies.

A long diff has several pages: read to the last one, or copy it all, before you can approve. If a reply fails, wait for the request to refresh before answering again.

### Scheduled tasks and publications {#protected-permission-details}

Some requests show only a summary: those of a scheduled task that runs unattended, and those that publish an artifact. Choose **Load details**, then check:

- for a scheduled task, its schedule and the exact command or code with its tools;
- for a publication, its **Visibility** (**Local**, **Private** or **Public**), title, provider and destination.

You can approve after the details load, and after reaching the last page of a long command. If they are unavailable, you can only **Deny**.

## Review past decisions {#permission-receipts}

Look for **Permission decisions** next to the reply concerned, or **Session permission decisions** for the others. Choose **Load more decisions** while it is shown.

When you return to a conversation, CodeNomad keeps your place as decisions load. If you scroll, it keeps your new position.

These records are only for reading. Search, copy and export leave them out, and deleting the conversation removes them. Decisions made while CodeNomad was not running may be missing.

## Decide how much to ask {#conversation-mode}

Open **Status → Permissions** and choose a mode for the conversation:

- **Autonomous**: follows OpenCode's permission rules.
- **Supervised**: also asks before the agent edits files or runs shell commands.

Supervised is not a sandbox. Reading files, access outside the project and MCP tools keep their own rules, deny rules still apply, and saved **Always Allow** approvals still count.

The mode applies in OpenCode's terminal too. Your OpenCode configuration files do not change.

- Subagents share the mode of their main conversation. Those already running keep their rules.
- A fork has its own mode.
- If the mode is not confirmed, choose **Reload permissions**.

To set the mode of new conversations, see [Settings](settings.md#new-conversation-permissions).

## See your Always Allow rules {#saved-rules}

In **Status → Permissions**, open **Always Allow rules** to read what you have approved for the project. The list cannot be edited there. **Reload saved rules** reads it again. It works without an open conversation, and follows the worktree of the one you have.

## When a request is missing {#request-recovery}

1. Check that CodeNomad is connected to the same server and project.
2. Wait: CodeNomad asks OpenCode for pending requests again on its own.
3. If **Some waiting questions may be missing** appears, restart CodeNomad.

Requests live in OpenCode: restarting or reloading it can cancel them. See [Troubleshooting](troubleshooting.md).
