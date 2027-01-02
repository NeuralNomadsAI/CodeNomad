# The Blood server against the Rust one

`node blood/tools/inventory.mjs` lists the routes, events and agent tools of both from their sources, and what only one side has (`--rust <checkout>` reads the Rust sources of another branch).

## Missing in Blood, by use

Against the Rust server of `dev` at 202e600617: 282 routes, 20 events, 17 agent tools.

1. Updating the application: `GET|POST api/desktop/update` and the capability `desktop-update` (not ported by decision, gaps/server-core.md).
2. Updating a server: `GET|POST api/server/update` and `server-self-update` (same decision).
3. Previews of a saved server: `POST|DELETE api/backends/:id/preview-capabilities[/:capability]` (gaps/previews.md).
4. Outbound HTTP through a proxy: Rust follows `HTTPS_PROXY` and the system proxy; `http.Client` of Blood goes direct, so behind a mandatory proxy the panel catalog, the integration catalog and the update checks do not answer.

Every event and agent tool is there, and the agent tools written as plain JSON are identical. The other routes the script names are answered without being declared: `/remote-pair` (web/web.blood) and the refusals of unknown integration paths.

## Asked to both

`blood/tools/replay.ps1` asks both servers the same requests and prints what differs (usage in the file; differences which are normal or decided are written once in `replay.mjs`).

Where Rust is at fault, not copied:

- `defaultDirectory` of the worktrees mixes `\` and `/` on Windows.
- With OpenCode stopped, `worktrees` and `git-status` do not answer in 30 s, and `pending-requests` says 501 "not implemented".

Kept as Blood has it:

- With OpenCode stopped, `subagent-depth`, a Direct delivery, a favorite (503, not 502) and opening a workspace say why.
- A refused `remote-servers/probe` is `no-store`.
- `directoryIdentity` of the file list is written another way; a client only compares it with what the same server gave.
## Differences in answers

- A missing file, workspace or unknown backend is refused in another order: the status differs, never that of a successful call.
- With authentication skipped, `GET api/push/status` answers; Rust refuses it.

The comparison shows 503 for the reads of Missions: only one server may run the Missions of an OpenCode, and there the Rust one does. Alone, Blood answers them.

## Resources

Times, memory and endurance on a project of 19,197 sessions are in `MEASURES.md`, under "Server".

At rest for 60 s, signed in, repository open, no window: Rust 62 ms CPU, 64 MB working set, 10 MB private, 9 threads; Blood 250 ms CPU, 19 MB working set, 63 MB private, 31 threads.
