# Window frame

Compared with the Rust application and `docs/screenshots/newSession.png`, which is older.

- The menu of a project tab has no "Keep" line: temporary projects cannot be opened yet.
- A tab dropped away from its strip goes to the window under the pointer on Windows only; elsewhere it always opens a new one. Nothing shows under the pointer on the way.
- Shortcuts are checked on Windows only.
- A saved server (not the window's own) that restarts leaves its tabs on workspaces it no longer has, until they are opened again: `Survey` of `app/link` only knows the window's own server. Unblocked by giving it the server's name.
