# Desktop platform layer: what is missing

- Automation (`app/automate.blood`): the application answers `inspect`, `screenshot` and `act` click, type, press and scroll, for the windows of the server it is connected to (the Blood server does not ask yet, `automation.md`). Not served: `restart`, `select`, `hover`, `drag`, right clicks, diagnostics, and the windows of a saved server's tabs. The editors the application draws itself read as groups, not text fields (`richtext`), so `type` clicks them first.
- Updater hand-over: stopping the server and relaunching into a new version waits for the update notice to install at all (`launcher.md`).
- Pairing state: no record of paired servers.
- Menus are in the caption the application draws, on Windows only: no macOS menu bar (`ui` has no menu-bar API) nor Linux menus. No Edit menu (`ui` can't send an edit to the focused field: anomalyco/blood#14833), zoom, reload, help or developer tools entries.
- A project whose folder a replaced local server refuses to reopen keeps its old workspace, without a notice.
- Data profiles: no detection across `dev`/`dev-v2` data, no Tauri import, no standalone or remote state folders.
- `cn.host.window` (place, raise, taskbar badge) does nothing outside Windows. The badge counts unseen conversations, not unread notifications.
- Only the main window's place is kept, not the set of windows and tabs (`window_restore.rs`), nor the zoom.
- iOS, Android and Web code is not ported: pairing and QR scan, device files and names, push, Web storage and notifications, mobile install.
