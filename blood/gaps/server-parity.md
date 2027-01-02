# The Blood server against the Rust one

Every route Rust declares was asked of both servers in throwaway profiles, and `/api/meta` compared. Calls that reach outside the profile were checked in the code.

## Routes and capabilities Blood does not have

- `GET|POST api/desktop/update`, `POST api/server/update`, and the capabilities `desktop-update` and `server-self-update` (not ported by decision, gaps/server-core.md).
- `GET api/remote-servers/ssh-hosts` (SSH is not ported, gaps/previews.md).
- `/api/opencode-plugin/automation` (gaps/automation.md).

## Differences in answers

- A missing file, workspace or unknown backend is refused in another order: the status differs, never that of a successful call.
- With authentication skipped, `GET api/push/status` answers; Rust refuses it.

The comparison shows 503 for the reads of Missions: only one server may run the Missions of an OpenCode, and there the Rust one does. Alone, Blood answers them.

## Resources

At rest for 60 s, signed in, repository open, no window: Rust 62 ms CPU, 64 MB working set, 10 MB private, 9 threads; Blood 250 ms CPU, 19 MB working set, 63 MB private, 31 threads.
