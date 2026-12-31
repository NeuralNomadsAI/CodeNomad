# app/agent gaps

- Window-wide y/a/n/d, Escape, digits and Enter: the dock's keys act only while one of its controls has the keyboard, because `ui` cannot tell a view which field has focus and `View.key` would fire while the composer is typed in.
- Requests of other sessions are read for the project's directory only, not for its worktrees.
- Server events for permissions and forms are not decoded by the app yet, so the queues are read on connect and on a session change.
- A patch is approved after its last page was shown; copying the whole patch does not count.
- Form `date-time` values typed without a time zone are refused instead of being completed with the local one; a `pattern` the engine cannot compile is left to the server.
- Drafts live with the project tab: they are not carried over a reauthentication.
- Not ported: the request of a mission question opened from Missions, subagent badges, permission receipts, notifications.
