# app/agent gaps

- The requested diff has no colours for added and removed lines, unlike a tool card's.
- `ui` reports no repeat for typed characters: the key which last answered answers again only after 1.1 s without it, where Rune takes a second press at once.
- The dock's keys step aside while `ui` sees a field focused. A composer drawn as anything else has to take its own keys, Ctrl+Enter included.
- The app does not emit server events yet, so the queues are read on connect, on a session change and after a reply.
- A patch is approved after its last page was shown; copying the whole patch does not count.
- A `pattern` outside the constructs both engines read alike, or on non-ASCII text, is left to the server; an invalid one is not detected here.
- Long option descriptions are shown whole, without the step-by-step reveal. A free text is a single line.
- Drafts live with the project tab: they are not carried over a reauthentication.
- Not ported: the request of a mission question opened from Missions, subagent badges, permission receipts, notifications.
- A summarised patch is read again after every list read, which goes back to its first page.
