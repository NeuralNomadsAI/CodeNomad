# Settings: Remote Access, Servers, SideCars

- Every write names the attached server, which refuses it if another one answers there; the application does not re-attach by itself after such a change.
- The saved-server picker is on Remote Access, Chat and SideCars only; General, Voice and Missions stay on this server. A saved server's pairing requests show on its page, without a notification, and its events are not followed.
- Startup state (restore, clear) and data profiles on General are left out: the application opens no state store and reads no restore preference yet, and listing and deleting profiles are not ported. Needs the shell to open `platform.storage.Store`.
- Opening a saved server or a SideCar in a tab is left out (`sidecar_host.rs`). Needs the shell's connect and SideCar tabs.
- "Last seen" is relative and the link's expiry is in UTC: `std` formats no local time.
- The Web and mobile settings shell (`settings/web*`) is not ported: this application is the desktop.
