# Settings: Remote Access, Servers, SideCars

- Every write names the attached server, which refuses it if another one answers there; the application does not re-attach by itself after such a change.
- The saved-server picker is on Remote Access, Chat and SideCars only; General, Voice and Missions stay on this server. A saved server's pairing requests show on its page, without a notification, and its events are not followed.
- A saved server that wants a password shows as unavailable in the picker: nothing in this application signs in to one yet (it comes with opening a saved server).
- Data profiles on General are chosen and created only: deleting one, restarting into it and its size are left out (nothing tells whether another window uses a profile).
- A saved server does not open in a tab: the shell keeps one server. A SideCar opens in the current project's preview, so it needs a project, and a saved server's SideCars offer no Open.
- "Last seen" is relative and the link's expiry is in UTC: `std` formats no local time.
- The Web and mobile settings shell (`settings/web*`) is not ported: this application is the desktop.
