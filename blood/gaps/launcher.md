# launcher

- Saved servers are not on the start screen. `cn.client.settings.servers` has the list and the relay, but a tab of one
  belongs to another server than the one `link` listens to: the frame needs an event stream per server.
- Pairing by QR code and device approval are not ported; a pasted link is. Pairing has not been tried against a real
  server.
- SideCars, the `+` popover and recent tabs of other devices are not ported.
- Temporary projects: the tab strip has no close, so their keep/discard dialog has nowhere to go; creating one is left out.
- Closing a tab does not release its workspace record (the frame's `CloseTab`).
- "Open" badges and "Open elsewhere": the launcher cannot see the tabs. Unblocked by their paths in `Cx`.
- Popups and `OpenProject` of the areas without a tab go to the first window: `Fx` does not say which window asked.
- Opening a checkout (file manager, terminal, editors) has never been run: it opens windows. Only the palette asks for it;
  the title bar's menu and the worktrees' "Open in file manager" are not ported.
- The "Instance disconnected" dialog also closes on Escape or a click outside, leaving the tab; Rune keeps it until "Close Tab".
- The GitHub star count of the start screen is not ported.
- Updating the application from the notice (download, install) is not wired to `cn.host`/`cn.updater`.
- `ui` has no password field: `cn.theme.password_field` draws bullets and blocks copy and cut, but screen readers read the value. Unblocked by a secure `FieldSpec`.
- No native folder picker: every host browses through the server's listing.
- The start screen has no logo.
- A clone is given 5 minutes (`cn.client.workspaces_clone.TIMEOUT_MS`), Rune 30.
