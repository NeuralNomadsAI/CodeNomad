# Desktop platform layer: what is missing

- Automation channel (`platform/automation`): the application answers no `developer.*` request. `inspect` needs a way to read the window's accessibility tree back, which `ui` does not give (only `Scene.a11y_count`); `screenshot` (`Window.screenshot`) and `act` by position (posted host events) can be built without it.
- Updater hand-over: stopping the server and relaunching into a new version waits for the update notice to install at all (`launcher.md`).
- Pairing state: no record of paired servers.
- Custom menu bar, native macOS menu and developer tools entries. The application draws its own caption on Windows only.
- Read budget: visible reads do not overtake background ones (`reads.rs`).
- Collation: nothing sorts file names by the system's language (`collation.rs`, ICU).
- A project whose folder a replaced local server refuses to reopen keeps its old workspace, without a notice.
- Data profiles: no manager (list, delete, relaunch), no detection across `dev`/`dev-v2` data, no Tauri import, no standalone or remote state folders.
- `cn.host.window` (place, raise, taskbar badge) does nothing outside Windows. The badge counts unseen conversations, not unread notifications.
- Only the main window's place is kept, not the set of windows and tabs (`window_restore.rs`), nor the zoom.
- iOS, Android and Web code is not ported: pairing and QR scan, device files and names, push, Web storage and notifications, mobile install.
