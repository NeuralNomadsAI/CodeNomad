# History, search and cleanup

Stored history, what the transcript currently displays and the model's compacted context are separate. Choose navigation or filtering before deleting anything.

Reading history and cleanup require CodeNomad to run on the same system as OpenCode. If OpenCode runs in WSL or on another computer, run CodeNomad there too.

## Search full history {#full-history-search}

1. Open **Search chat history** in the conversation header, or use its configured shortcut (default **Ctrl/Cmd+F**).
2. Select **Entire session** or **Entire workspace** and enter a search term.
3. Enable **Include tools and thinking** if you need technical content as well as readable text.
4. Select an excerpt. In **Entire session**, results appear newest first. Use **Next results** to see older matches.

**Entire session** matches a literal phrase case-insensitively across stored history. **Entire workspace** ranks the opened project's authorized directory tree and worktrees using up to six query terms, showing at most 40 best results in one list. Each conversation's best hit comes first, with titles and current worktree labels kept in rank order. Query terms are highlighted in excerpts and in the destination transcript after **Open in session**. Searchable content is readable text plus the optional tools and thinking content.

Conversation pages show **This page: … results · … messages scanned** as batches arrive. Workspace search shows **Best results: …** and compact notices for partial scans or excluded directories. When ranked search is unavailable in the runtime, use **Entire session**. Skipped messages are reported; run a fresh search to include new messages.

Project scans start with up to 16,384 newest stored messages per location. **Search further back** replaces the list with the next older window's best results. The note names the examined range, from the most recent messages to later message ordinals, newest first within each project location. Results are ranked only within that window. Changing query, scope or **Include tools and thinking**, closing search or leaving the session resets the window. New messages are included by starting a fresh search.

If a search window expires or its history changes, **Start fresh search** restarts from the newest messages with the same query and options.

## Open results and use the timeline {#timeline-navigation}

1. Choose a current-session search result to jump to its surrounding passage.
2. Choose a result from another session to open a separate preview of that message; use **Open in session** to go to that conversation at the hit.
3. In **Message timeline**, hover or focus a marker for an excerpt, then select it to navigate: its block moves to the top and the marker stays highlighted until you scroll, after which the highlight follows the block at the top of the conversation. Use the first/latest message arrows to return to the ends of stored history. They float over the conversation; with **Put the first/latest message arrows under the timeline** enabled in **General**, they sit instead in the corner under the timeline, to the right of **Send message**, with the arrow for the end you are at dimmed.

The timeline represents full session structure even when the transcript holds only a bounded passage. Jumps load the destination rather than fetching every intervening message. Other-session search previews do not load that session's entire transcript or select it; only **Open in session** switches conversations.

Tool markers follow **Message content**: a tool type hidden there has no marker (none with **Nothing**), except a tool waiting for a permission. A step that only ran tools shows just its tool markers, without an empty agent marker.

The timeline is hidden when the conversation is too narrow (below 420 CSS pixels); use search and transcript controls there. Its saved visibility preference is not erased by that responsive change.

A collapsed tool group has one timeline marker with the first tool’s icon. Expand the group to see each tool’s own icon.

## Choose the right history operation {#operation-reference}

Search opens a collapsed result. If the result is hidden, show its type or tool inputs in **Message content**, then select it again. A hidden result in another session leaves you in the current conversation.

| Operation | Where | Scope and consequence |
| --- | --- | --- |
| Display filtering | **Message content** | Shared transcript display preferences; hides/collapses content without deleting it |
| Compaction | Palette **Compact Session** | Native summary/context compaction for the selected session, not technical-output deletion |
| One-response cleanup | Message **More actions → Remove tools and reasoning from this response** | Permanently removes eligible completed technical parts; preserves final text |
| Session technical cleanup | Palette **Remove Session Tools and Reasoning** | Remove reasoning, tools or older messages |
| Delete session | Session row **Delete session**, or selected-session delete | Recursively deletes the native conversation and its descendant subsessions/history after confirmation; no undo |
| Scrub Sessions | Command palette | Broader session deletion, not a display or context-size setting |

**Message content** applies across conversations. Choose a preset (**Nothing**, **Minimal**, **Balanced** or **Everything**) at its top, then adjust individual rows; the **Message content** preset menu then shows **Custom**. Choosing another preset keeps those rows: choose **Custom** again to return to them. Hiding tools does not disable tools, change permissions or remove stored output. To keep rendering responsive, very large messages show **Show … more** at an omitted gap, and very long text or tool output stops at a **… more characters hidden** line with **Show all**, or **Show … more** when much remains, which may take several steps. Revealing either is display-only and does not recover deleted content. Drag across its eye or chevron buttons to set several rows at once: the first button you drag out of toggles, and every button you cross in the same column takes its new state. The conversation updates when you release the button.

In **Tool groups**, turn off the eye to show each call on its own, or use the chevron to open groups by default. Each tool type still has its own visibility setting. **Everything** opens groups by default; the other presets keep them collapsed.

## Inspect context usage {#context-usage}

1. Select an active conversation, then select the context gauge in the conversation header to open **Context usage**.
2. Use **Refresh** to read a new snapshot on demand, or **Cancel** to stop an in-flight read. Press **Escape** or select **Close context usage** to dismiss the dialog and return focus to the gauge.

CodeNomad fetches context usage only when you open or refresh **Context usage**; it runs no background reads while the dialog is closed.

- **Window** shows the **Measured last prompt** from the most recent model turn, output and reasoning tokens, and any compaction threshold or reserve. When the model does not report a context limit, **Context limit** displays **Unknown**.
- **Estimated breakdown** groups approximate token shares by category and displays **Estimated total**. Measured prompt tokens and estimated category totals are calculated differently and may differ.
- **Cache & compaction** summarizes prompt cache reads, writes, uncached input, misses, and compaction status.
- **Recent steps** plots bounded prompt size and signed per-step token deltas, including negative drops after compaction or trimming.

No prompt text, file paths, or tool bodies are loaded by this view. When the connected OpenCode runtime or server does not provide context usage, **Context usage** reports that the capability is unsupported separately from an empty session.

## Compact a session {#compact-session}

1. Select the intended conversation.
2. Run **Compact Session** from the command palette.
3. Wait for the native compaction result or inspect **Compact failed** before deciding whether to retry.

Compaction changes the context OpenCode uses to continue the session. Earlier stored messages remain accessible to full-history search and technical cleanup.

## Remove tools and reasoning {#technical-cleanup}

Cleanup keeps active instruction updates and any earlier exchanges OpenCode needs to reconstruct a retained summary. The retained history can therefore exceed 64 MB.

1. Choose the one-response action, or run **Remove Session Tools and Reasoning** for the selected session.
2. For session cleanup, **Reasoning** and **Tools** are selected by default. You can clear either or both.
3. **All messages before the most recent 64 MB** is off by default. If selected, cleanup first deletes older exchanges, including your prompts and replies. The most recent 64 MB of stored messages and parts are measured before cleanup. The exchange crossing the cutoff stays together. Check the message count, then confirm **Remove**.

In the remaining history, including before compaction, only the selected completed parts are removed. Final text stays. Incomplete or changed messages and messages over 16 MB as read by OpenCode (including attachments) are skipped or refused.

Deletion cannot be undone. If a later batch fails, earlier deletions still apply.

## Delete and scrub sessions {#delete-scrub}

Deleting a parent session also deletes its descendant subsessions and their history. Inspect the conversation family before confirming. Mission specialist cleanup is different: it keeps sessions that have children.

1. Prefer a specific row's **Delete session** when you know exactly which conversation should go.
2. For broader maintenance, run **Scrub Sessions** and read the **Deep Clean Sessions** confirmation.

Automatic cleanup and **Scrub Sessions** remove only verified empty, inactive sessions without children. Favorites and their ancestors are kept across folders.

Deleting a session closes its web preview. Previews on other servers stay open, even when two sessions share an ID.

If a conversation disappears during cleanup, look for its unsent text and attachments in the project’s new-conversation composer. This also works when you reopen the project.

Deletion removes conversations, not Git commits or a rollback of filesystem/external effects. If cleanup only partly succeeds, already deleted sessions stay deleted. Review the remaining list and errors before retrying. See [Conversations](conversations.md) for forks/undo and [Projects](projects.md) for deleting temporary folders or worktrees.
