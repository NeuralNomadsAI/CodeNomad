# Settings: Remote Access, Servers, SideCars

- Every write names the attached server, which refuses it if another one answers there; the application does not re-attach by itself after such a change.
- The saved-server picker is on Remote Access, Chat and SideCars only; General, Voice and Missions stay on this server. A saved server's pairing requests show on its page, without a notification, and its events are not followed.
- Signing in to a saved server (Servers page, picker) takes a password or a pasted pairing link; asking that server for device approval from there is left out.
- Data profiles on General show no creation date (`std.sys.Stat` has no birth time), and their size covers this application's folders only.
- A saved server does not open in a tab: the shell keeps one server. A SideCar opens in the current project's preview, so it needs a project, and a saved server's SideCars offer no Open.
- Servers: the section stays listed where the server offers no saved servers (`multiBackend` off): the navigation owns the list (`settings/settings.blood` `listed`).
- Servers: the SSH aliases are a plain list, without the filtering of Rust's combobox: `theme` has none.
- The Web and mobile settings shell (`settings/web*`) is not ported: this application is the desktop.
- The HTTPS port field says that empty means 9898. A Blood server then uses 9798: the texts are those of the Rust application, and the server does not say its default. `/api/meta` would have to.
- Servers: after Settings removes a saved server, a new start screen still lists it under its first name until a server is added there.
- Servers: after this computer's server restarts, a saved server's tab can stay on "Connecting…".
