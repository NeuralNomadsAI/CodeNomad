# Questions and permissions

Native questions, Forms and permission requests are answered in the interruption dock immediately above the composer, not inside pending transcript tool cards.

## Find the request and check its source {#request-dock}

1. Select a conversation with **Needs Input** / **Needs Permission**, or click the project request badge to open the dock in place.
2. Read the request kind, conversation title and provenance before expanding or answering.
3. When several requests are pending, use **Previous request** / **Next request**. Use **View conversation** only if you want to navigate to its source.

| Provenance | Meaning and behavior |
| --- | --- |
| Open conversation | Its request can expand normally |
| Subagent, with **From …** parent | Recursive descendant of the open conversation is local context; parent provenance remains visible |
| Other conversation | Starts as a compact preview; explicitly expand to answer without leaving the current conversation |
| Project request / Service request | A Form may have no owning conversation; no invented conversation link is shown |

**Collapse requests** hides the body; it does not deny, cancel or answer anything. An expanded editor temporarily reduces the composer to its minimum height without changing its saved size or draft. Its content scrolls independently of the fixed reply actions.

## Answer questions and Forms {#answer-questions-forms}

1. Expand the intended request and complete its fields or select the offered choices.
2. When a choice field allows custom answers, an extra field appears for your own answer. On a single-choice native question, it expands across multiple lines and keeps line breaks and commas as typed. On a multiple-choice field, separate custom values with commas. Answer every required question.
3. Choose **Submit**; use **Cancel** for a question or Form only when you intend that native cancellation.

Agents' native questions also appear in **Direct**, in the thread of their conversation: fill in the same fields there and choose **Submit**. Answering or cancelling in one place closes the question in both. A question asked while the CodeNomad server was stopped appears only in the dock.

Outside text fields in an expanded native question, `1`–`9` picks an option: it submits a sole single-choice question immediately, toggles multiple-choice options, or focuses the custom field on the next number. `Shift+Enter` selects or toggles without submitting, and `Enter` advances or submits once every question is answered. Inside a single-choice question's custom field, `Enter` and `Shift+Enter` insert a new line, and `Ctrl+Enter` / `Cmd+Enter` submits from any field. Keyboard submission is ignored for 800 ms after a question arrives, is replaced, or is reopened, unless you interact in the dock earlier. Pointer controls, permissions and other Forms stay unchanged.

Native question prompts render simple read-only Markdown (emphasis, lists, quotes, inline code, and plain code blocks) up to 10,000 characters, keeping text selectable for plain-text copy without interactive links, checkboxes, or external media. Prompts with links, images, tables, raw HTML, diagrams, or longer text display as full plain text; other Forms stay plain text.

Partial answers and rejection drafts survive queue refreshes and conversation navigation within the running client. They are not a submitted decision or a guarantee of recovery after client data is cleared.

Some Forms provide **Open external form** for a browser flow. Follow the request's instructions and return to its status rather than treating an opened page as a successful answer. Arbitrary provider/auth Forms are not necessarily conversation artifacts.

Completed native question tools show the question, selected answer, option descriptions and verbatim custom text in history. **Other choices** keeps the unselected alternatives available. These completed results are distinct from the live dock.

## Approve or deny a permission {#permission-decisions}

1. Read the requested operation, resources and any **Requested diff**. Check which conversation will receive the decision.
2. Optionally enter feedback explaining a denial or a safer alternative.
3. Choose **Allow Once** or **Deny**. **Always Allow** is shown when the request allows a saved approval.

| Choice | Native effect | Safety boundary |
| --- | --- | --- |
| Allow Once | Approves this permission request | Not blanket approval of unrelated future operations |
| Always Allow | Sends the native persistent-approval choice for matching requests in its applicable session context | Not a CodeNomad-wide or OS-wide trust switch; review the resource/pattern being authorized |
| Deny | Rejects the request, with optional feedback | Does not undo work performed before this request |

Permission approval can release tool execution immediately. Diff/read bounds and source identity checks may prevent approval when the requested content cannot be validated. Refresh and review the actual request before approving.

If another client settles a request, it may disappear here. After a timeout or failed reply, wait for the dock to refresh the pending request before deciding whether to answer again.

### Inspect protected automation and publication details {#protected-permission-details}

Protected requests for unattended scheduled automations and artifact publications show only their summary (operation, resources, and any **Always Allow scope**) until you ask to inspect them. Expand the dock and choose **Load details** (or **Retry** after a load failure) to fetch the full review details on demand. Collapsing the dock, switching requests, refreshing, going offline, or denying clears the loaded details.

- **Unattended automations** show the **Unattended scheduled run** indicator, **Automation** name, **Trigger** schedule (`at`, `every`, or `cron`, with its timezone when set), and either the exact **Shell command** or the exact **Code** together with all declared **Tools**. Long commands or code split into pages (**Previous page** / **Next page**) with their own **Copy command** / **Copy code** action, separate from any **Requested diff**. Use `Tab` to focus the command, code, long tools list, or diff, then use the arrow keys or `Page Up`/`Page Down` to scroll the displayed page.
- **Artifact publications** show **Visibility** (**Local**, **Private**, or **Public**), **Title**, **Provider**, and **Destination**.

Once the details are loaded, **Allow Once** and **Always Allow** become available. If the command, code or diff has several pages, go to its last page or copy its full text first. When details are unavailable, you can only **Deny**, with optional feedback.

## Read permission receipts {#permission-receipts}

1. Look for **Permission decisions** beside the associated transcript content, even when native tool cards are hidden.
2. For decisions without a source message, open **Session permission decisions**.
3. Keep choosing **Load more decisions** while the button is shown, even if a page adds no receipts. Use **Retry** after a read failure.

Receipts record known requests and resources, the confirmed decision, and any available reason and origin. **Decision in CodeNomad** and **Automatic decision** identify replies attributed to those sources. **Native decision** records a permission reply observed in OpenCode.

Receipts are read-only CodeNomad annotations, not native messages or permission-rule editors. They are excluded from native full-history search, message copy and export. They cannot reconstruct decisions missed while CodeNomad was offline, and a successful tool result is not substituted for a missing receipt. Session deletion removes its receipts.

## Conversation permission mode {#conversation-mode}

Select a conversation, open **Status → Permissions**, and click a mode. The collapsed section shows the last known mode.

- **Autonomous** — Follows OpenCode’s permission rules.
- **Supervised** — Asks before agent edits and shell commands. For those actions, global, project and conversation deny rules still apply, and allow rules become requests. Matching **Always Allow** approvals saved by OpenCode still apply.

Both modes use OpenCode’s session rules, including in its terminal UI when connected to the same service and conversation. Switching to **Autonomous** removes only the rules added for supervision. OpenCode’s configuration files stay unchanged. CodeNomad does not auto-approve requests in either mode.

In **Supervised** mode, reads, access outside the project and MCP tools keep their own rules. Open requests keep the rules they were created with.

In a subagent, **Permissions** shows and changes the root conversation’s mode. Existing subagents keep their rules when the mode changes; when a subagent starts another, the new one copies its immediate parent’s rules.

A fork gets a copy of its source’s rules and has its own mode. If CodeNomad can’t verify which rules to remove, the fork keeps them and you can still send messages.

If the mode is unconfirmed, choose **Reload permissions**. To set the starting mode, see [Autonomous permissions for new conversations](settings.md#new-conversation-permissions).

## View saved Always Allow rules {#saved-rules}

Open **Status → Permissions** and expand **Always Allow rules** to inspect the project’s saved **Always Allow** approvals in read-only mode. This view works for any open project, even when no conversation is selected.

- The list loads only when you expand **Always Allow rules**. Folding it cancels an in-flight read. Use **Reload saved rules** (or **Retry** after an error) to refresh.
- When a conversation is placed in a linked worktree, CodeNomad reads saved rules for that exact worktree rather than falling back to the main checkout.
- **No saved rules for this project.** appears only after a confirmed empty response. Refused access, authentication failures, missing server support, closed projects, oversized lists and read errors show distinct states and clear any previously shown rules.

## Recover missing or stale requests {#request-recovery}

1. Check the connection indicator and reconnect to the same backend/project.
2. Let recovery reconcile pending native requests; known requests and drafts are retained if coverage is incomplete.

Transient recovery failures retry in the background without creating notifications. If the bundled OpenCode plugin cannot list waiting requests, one notice per backend appears in the browser tab until recovery succeeds.

An incomplete response is not an authoritative empty queue, and a missing-plugin notice is not permission to repeat a prompt, answer or approval. Configuration reload can cancel native Forms/permissions; do not use it as a routine request-refresh button. See [Troubleshooting](troubleshooting.md) and [OpenCode setup](opencode.md).
