# launcher

- Saved servers (list, add, open through the relay) are not on the start screen: no relay in `cn.client` yet.
- Pairing links, QR scanning and device approval: no exchange or TLS pin in `cn.client`. Only an address and a password connect.
- SideCars, the `+` popover and recent tabs of other devices are not ported.
- Temporary projects: the tab strip has no close, so their keep/discard dialog has nowhere to go; creating one is left out.
- Closing a tab does not release its workspace record (the frame's `CloseTab`).
- "Open" badges and "Open elsewhere": the launcher cannot see the tabs. Unblocked by their paths in `Cx`.
- Popups and `OpenProject` of the areas without a tab go to the first window: `Fx` does not say which window asked.
- `shell/workspace_open` (reveal or open in an editor), the release link and the project links: no shared way to open a URL or a path. A release link is copied instead.
- Updating the application from the notice (download, install) is not wired to `cn.host`/`cn.updater`.
- `ui` has no password field: the text is drawn transparent under bullets, so copying from it copies the password. Unblocked by a secure `FieldSpec`.
- No native folder picker: every host browses through the server's listing.
- The folder browser has no arrow-key selection, the start screen no logo.
- A clone is given 5 minutes (`cn.client.workspaces_clone.TIMEOUT_MS`), Rune 30.
