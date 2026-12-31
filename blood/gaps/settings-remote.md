# Settings: Remote Access, Servers, SideCars

- Changing the server password is left out: `ui` 0.0.28 has no masked text field, and only the user name shows. Needs one in `ui`.
- Writes are not bracketed by the server identity check: `cn.client` has no attestation. A reconnection only drops the answers in flight. Needs attestation in `cn.client`.
- The pages are about the window's server only: no saved-server picker (Rust `tab_server.rs`), so neither a saved server's pairing requests.
- Startup state (restore, clear) and data profiles on General are left out: the application opens no state store and reads no restore preference yet, and listing and deleting profiles are not ported. Needs the shell to open `platform.storage.Store`.
- A waiting pairing request shows on the page only, without the notification outside Settings. Needs the shell to watch `remoteControl.deviceRequestsChanged`.
- Opening a saved server or a SideCar in a tab is left out (`sidecar_host.rs`). Needs the shell's connect and SideCar tabs.
- "Last seen" is relative and the link's expiry is in UTC: `std` formats no local time.
- The Web and mobile settings shell (`settings/web*`) is not ported: this application is the desktop.
