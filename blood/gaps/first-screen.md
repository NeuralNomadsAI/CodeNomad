# What the first screen needs from `blood/server`

Windows, isolated home: the application's requests recorded against `codenomad-rs` with one project open, then sent to `blood/server`. In the order it blocks:

1. **No Windows start works.** `host/cli.blood` uses `std.path.is_abs`, `normalize` and `parent`, which know `/` only. An absolute `CLI_CONFIG` (what the application passes) becomes `<cwd>/<path>`: the settings are unreadable, and `runtime.json`, `server.lock` and `tls` land in the working directory, so the application never finds the server. Use the `_in(std.path.host_flavor(), …)` forms, and look at the other such calls in `blood/server` and `blood/host`. Reproduced with `CLI_CONFIG=<drive>:\…\config.yaml`.
2. `GET /api/events?clientId&connectionId&userFiles` (SSE): 501. The window stays on "Connecting...".
3. `POST /api/workspaces`: 405. No project can be opened.
4. `/workspaces/:id/instance/api/…` (OpenCode proxy): 501. Read at once: `agent`, `location`, `model`, `model/default`, `session` (with cursors), `session/active`.
5. `POST /api/client-connections/pong`: 501.
6. `GET /api/direct/threads`: 501.
7. `GET /api/workspaces/:id/pending-requests?directories=`: 501.
8. `GET /api/workspaces/:id/missions/v3/summaries`: 501.

Answered: `POST /api/auth/token`, `GET /api/auth/status`, `/api/meta`, `/api/storage/config/ui`, `/api/storage/state/ui`, `/api/workspaces`. Declared but not exercised without a project: `/api/workspaces/:id/worktrees`, `/api/storage/instances/:id`.
