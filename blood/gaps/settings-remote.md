# Settings: Remote Access, Servers, SideCars

- Every write names the attached server, which refuses it if another one answers there; the application does not re-attach by itself after such a change.
- The saved-server picker is on Remote Access, Chat and SideCars only; General, Voice and Missions stay on this server. A saved server's pairing requests show on its page, without a notification, and its events are not followed.
- Signing in to a saved server (Servers page, picker) takes a password or a pasted pairing link; asking that server for device approval from there is left out.
- Data profiles on General show no size. Deleting one removes this application's folder only, not the web data it shares with the other CodeNomad applications, so the confirmation omits Rust's note (it says web data is deleted).
- A saved server does not open in a tab: the shell keeps one server. A SideCar opens in the current project's preview, so it needs a project, and a saved server's SideCars offer no Open.
- "Last seen" is relative and the link's expiry is in UTC: `std` formats no local time.
- The Web and mobile settings shell (`settings/web*`) is not ported: this application is the desktop.
- The HTTPS port field says that empty means 9898. A Blood server then uses 9798: the texts are those of the Rust application, and the server does not say its default. `/api/meta` would have to.
