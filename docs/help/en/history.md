# History, search and cleanup

Find anything said earlier, jump to it, and clean up what you do not need. Hiding content, compacting and deleting are [three different things](#operation-reference).

Reading history and cleaning up need CodeNomad to run on the same system as OpenCode. If OpenCode runs in WSL or on another computer, run CodeNomad there too.

## Search past messages {#full-history-search}

1. Open **Search chat history** at the top of the conversation, or press Ctrl+F (Cmd+F on macOS).
2. Choose **Entire session** for this conversation or **Entire workspace** for the project.
3. Type at least three characters, then select a result.

Turn on **Include tools and thinking** to search them too. A result in another conversation opens a preview: choose **Open in session** to go there.

### Details and limits {#search-details}

- **Entire session** finds the exact phrase, newest first. **Next results** shows older ones.
- **Entire workspace** ranks up to 40 results from the project and its worktrees, using up to six words. It looks at the newest 16,384 messages of each folder; **Search further back** looks at older ones.
- If you see **Start fresh search**, the search is out of date: choose it.

## Jump around a long conversation {#timeline-navigation}

The **Message timeline** shows the whole conversation. Hover a marker for an excerpt and click it to go there. The arrows go to the first and latest message.

- Tool markers follow **Message content**: a hidden tool has none, unless it waits for a permission.
- Subagent markers use a muted robot icon. Hovering a subagent marker (loaded or earlier in the conversation) previews its prompt and available final result; loaded tool markers preview call details and output.
- Use the timeline icon on the right of each thinking, system or tool row in **Message content** to show or hide its markers on the timeline. It is disabled while that row is hidden or the timeline is turned off in Settings, keeping your selection.
- User messages, assistant replies, compaction and requests waiting for input always stay on the timeline.
- A collapsed group of tools has one marker when any member is enabled; named presets keep every marker enabled, and changing one switches to **Custom**, which saves and restores your choices.
- The timeline is hidden when the conversation is too narrow.
- To move the arrows under the timeline, use **Put the first/latest message arrows under the timeline** in **Settings → General**.

## Hide, compact or delete {#operation-reference}

| To | Use | What happens |
| --- | --- | --- |
| Read less | **Message content** | Hides or collapses. Nothing is deleted. |
| Free up context | [**Compact Session**](#compact-session) | Summarizes for the model. Old messages stay readable. |
| Remove technical output of one reply | **More actions → Remove tools and reasoning from this response** | Deleted for good. The final text stays. |
| Clean a whole conversation | [**Remove Session Tools and Reasoning**](#technical-cleanup) | Deleted for good. |
| Remove a conversation | [**Delete session**](#delete-scrub) | Deleted for good. |

**Message content** applies to all conversations. Pick **Nothing**, **Minimal**, **Balanced** or **Everything**, then adjust each row. **Tool groups** collects tool calls together. A very long message or output is cut on screen: **Show all** or **Show {count} more** reveals it.

## Check how full the context is {#context-usage}

Click the context gauge at the top of the conversation to open **Context usage**. **Refresh** reads it again.

- **Window**: the size of the last prompt and the model's limit.
- **Estimated breakdown**: what fills the context, approximately.
- **Cache & compaction**: what was read from cache.
- **Recent steps**: how the size changed.

If your OpenCode does not provide these figures, the window says so.

## Compact a conversation {#compact-session}

Open the command palette and run **Compact Session**, or type `/compact`. The agent continues from a summary. Earlier messages stay searchable. If **Compact failed** appears, read why before trying again.

## Remove tools and reasoning {#technical-cleanup}

This makes a heavy conversation smaller by deleting data for good. There is no undo.

1. Run **Remove Session Tools and Reasoning** from the command palette.
2. Keep **Reasoning** and **Tools** checked, or uncheck one.
3. Choose **Remove**.

**All messages before the most recent 64 MB** is off by default. Turning it on also deletes older exchanges, your prompts included. Check the message count before you confirm.

Final replies stay. Unfinished, changed or very large messages (over 16 MB) are skipped. What OpenCode needs to keep its summary stays, so more than 64 MB can remain. If a later step fails, what was already deleted stays deleted.

## Delete and clean up conversations {#delete-scrub}

**Delete session** removes a conversation and its subsessions after you confirm. There is no undo. To only take it off the list, [archive it](conversations.md#archive).

To remove empty conversations, run **Scrub Sessions** from the command palette. It removes only empty, inactive ones without subsessions, and keeps favorites. CodeNomad also does this when you create a conversation; you can turn it off in [Settings](settings.md#advanced).

If a conversation with unsent text is cleaned up, find the text and files in the message field of a new conversation.

Deleting conversations does not undo commits or file changes. To go back, see [undo](conversations.md#fork-errors).
