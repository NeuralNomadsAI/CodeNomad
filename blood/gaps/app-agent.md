# app/agent gaps

- The requested diff has no colours for added and removed lines, unlike a tool card's.
- `ui` reports no repeat for typed characters: the key which last answered answers again only after 1.1 s without it, where Rune takes a second press at once.
- The dock's keys step aside while `ui` sees a field focused, or the composer's editor. Another editor drawn without `ui`'s fields has to be added in `App.anchor`. Rune also holds them for the composer's buttons.
- Missions has no link to a waiting question yet. It is to send `.Agent { msg: .Reveal { key } }` after opening the conversation.
- The dock reads the queues itself although `app/state` reads them too: those reads drop the mark of the permission review protocol.
- A `pattern` outside the constructs both engines read alike, or on non-ASCII text, is left to the server; an invalid one is not detected here.
- Long option descriptions are shown whole, without the step-by-step reveal. A free text is a single line.
- A summarised patch is read again after every list read, which goes back to its first page.
