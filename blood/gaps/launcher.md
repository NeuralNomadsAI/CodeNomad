# launcher

- Settings stays about the window's own server. A saved server that signs this window out stays offline until
  it is picked again. SSH profiles have not been tried, nor "forget"
  after a server changed identity.
- A QR code is scanned on Android and iOS only, as in Rust; those hosts do not have it.
- On a server paired by certificate pin, a SideCar's page shows the web view's certificate warning: its
  content has no pinned relay (`client-bridges.md`). Saved servers' SideCars are not listed.
- On hold, to be decided: the `+` popover (right click or Alt+Down) lists the recent tabs and the temporary
  button only: no open projects, "Open" badges, list of SideCars or long press.
- Recent tabs of other devices: those of the window's server only. A paired device's own history does not
  record folders opened on a saved server.
- The Rust application's own files (`windows-v1.json`, `state.json`, `paired-device.json`) are not imported:
  its open tabs and its pairing are not found here. Recent folders and saved servers come from the server.
- "Open" badges and "Open elsewhere": the launcher cannot see the tabs. Unblocked by their paths in `Cx`.
- Popups and `OpenProject` of the areas without a tab go to the first window: `Fx` does not say which window asked.
- On hold, to be decided: opening a checkout (file manager, terminal, editors) has never been run, as it opens
  windows. Only the palette asks for it; the title bar's menu and the worktrees' "Open in file manager" are not ported.
- Updating the application from the notice (download, install) is not wired to `cn.host`/`cn.updater`.
- `ui` has no password field: `cn.theme.password_field` draws bullets and blocks copy and cut, but screen readers read the value. Unblocked by a secure `FieldSpec`.
- No native folder picker: every host browses through the server's listing.
