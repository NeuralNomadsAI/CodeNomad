# app/agent gaps

- Window-wide y/a/n/d, Escape, digits and Enter: the dock's keys act only while one of its controls has the keyboard, because `ui` cannot tell a view which field has focus and `View.key` would fire while the composer is typed in.
- The app does not emit server events yet, so the queues are read on connect, on a session change and after a reply.
- A patch is approved after its last page was shown; copying the whole patch does not count.
- A `pattern` outside the constructs both engines read alike, or on non-ASCII text, is left to the server; an invalid one is not detected here.
- Long option descriptions are shown whole, without the step-by-step reveal. A free text is a single line.
- Drafts live with the project tab: they are not carried over a reauthentication.
- Not ported: the request of a mission question opened from Missions, subagent badges, permission receipts, notifications.
- A summarised patch is read again after every list read, which goes back to its first page.
