# Window frame

Compared with the Rust application and `docs/screenshots/newSession.png`, which is older.

- The menu of a project tab has no "Keep" line: temporary projects cannot be opened yet.
- The bar of the tabs has no menu on a right click of the `+`.
- Tabs: no reordering from the keyboard, and a tab is dropped by its place among the others only, not into another window.
- The Remote Access button is missing from the title bar and its menu.
- The conversation header keeps its palette button at every width; the Rust one folds search, transcript filters, preview and rename into a menu.
- Shortcuts are checked on Windows only.
- A saved server (not the window's own) that restarts leaves its tabs on workspaces it no longer has, until they are opened again: `Survey` of `app/link` only knows the window's own server. Unblocked by giving it the server's name.
