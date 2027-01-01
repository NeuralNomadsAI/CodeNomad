# Window frame

Compared with the Rust application and `docs/screenshots/newSession.png`, which is older.

- The right panel's tabs keep their order; Rust lets the user drag them and keeps the order.
- The menu of a project tab has no "Keep" line: temporary projects cannot be opened yet.
- The bar of the tabs has no menu on a right click of the `+`.
- Tabs: no reordering from the keyboard, and a tab is dropped by its place among the others only, not into another window.
- The Remote Access button is missing from the title bar and its menu.
- The conversation header keeps its palette button at every width; the Rust one folds search, transcript filters, preview and rename into a menu.
- Shortcuts are checked on Windows only.
- A server restarted under an open window (its event stream only reconnects, `app/link`) leaves the project tab on a workspace the server no longer has, until the window restarts.
