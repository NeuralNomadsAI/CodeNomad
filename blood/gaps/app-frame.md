# Window frame

Compared with the Rust application and `docs/screenshots/newSession.png`, which is older.

- The menu of a project tab has no "Keep" line: temporary projects cannot be opened yet.
- A tab dropped away from its strip goes to the window under the pointer on Windows only; elsewhere it always opens a new one. Nothing shows under the pointer on the way.
- Shortcuts are checked on Windows only.
- A saved server (not the window's own) that restarts leaves its tabs on workspaces it no longer has, until they are opened again: `Survey` of `app/link` only knows the window's own server. Unblocked by giving it the server's name.
- When the server answers too late (30 s, seen with 212 checkouts on a loaded machine), the conversation list and the Git panel show `Error.Timeout`, and Git waits for Refresh. The workers write the text (`e.message() ?? "$e"`, in `state/reads.blood` and `git/*.blood`) and have no translations. Unblocked by sending the `cn.client.Error` itself and showing it with `link.why`, which says "Server unreachable."
