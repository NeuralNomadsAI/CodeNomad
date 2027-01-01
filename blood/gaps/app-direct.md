# app/direct

- A thread opens at its first message: `ui.View.scroll` can neither start at its end nor be given an offset. Drawing the messages through `cn.richtext.Doc` (`follow`) once an area can lay text out would fix it.
- Message text is plain and not selectable: `cn.richtext` has no Markdown parser yet.
- The reply field holds one line and takes no files; sent images show as their names. Needs the composer's attachments and multi-line input.
- No system alerts and no alert taps: `cn.host` has no notification interface for the app yet.
- A sign-in that expired is not reported to the application: `Act` has no request for it.
- "Open the conversation" finds an open project by its folder or one above it; a worktree elsewhere needs the server's ownership.
- Question forms with `when` or external fields are answered in the conversation.
- Drafts follow the server's address: `cn.client` does not expose the server's identity, so another server at the same address would be offered them.
- The `/api/direct/*` requests live in `app/direct/model.blood`: `cn.client` has no `direct` module.
- A talk holds one of the shared workers while it lasts: the bus has no thread of its own to give.
- A talk listens through the server only, shows no sound level, and Escape leaves the thread instead of dropping the words first.
