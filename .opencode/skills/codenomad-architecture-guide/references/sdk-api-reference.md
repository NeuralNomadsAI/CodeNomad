# Native OpenCode V2 Client Reference

Rune uses typed requests in `crates/codenomad-client`, and `codenomad-rs` uses authenticated HTTP. For each native call, consult the existing caller, wire route, upstream API schema and installed official declarations; use `packages/server-rs/src/opencode/allowlist.txt` to see the reviewed proxy surface. The JavaScript packages pinned by `packages/opencode-plugins/package.json` serve the bundled integrations.

## Used Native APIs

| Area | Wire contract | Implementation |
|---|---|---|
| Discovery | Host CLI status/start/password; authenticated `/api/info`, then `/api/status`, then `/api/health`, advancing on 404 only | `packages/server-rs/src/opencode/daemon.rs` |
| Location | `GET /api/location` validates the workspace directory and supplies native project metadata | `packages/server-rs/src/workspaces.rs`, `crates/codenomad-client/src/catalog/inventory.rs` |
| Events | `/api/event` | `packages/server-rs/src/events/bridge/mod.rs` |
| Session and input | `/api/session` and its `prompt`, `command`, `shell`, `interrupt`, `inbox` and related routes | `crates/codenomad-client/src/backend.rs`, `agent_api/`, `packages/server-rs/src/opencode/proxy/` |
| Session environment | Native `PUT /api/session/{id}/environment` with the admitted complete variable snapshot | `packages/server-rs/src/opencode/session_environment.rs` and `packages/server-rs/src/opencode/proxy/mutation.rs` |
| Instructions | `GET /api/experimental/session/{id}/instructions/entries`; `PUT`/`DELETE /api/experimental/session/{id}/instructions/entries/{key}` | `crates/codenomad-client/src/session_instructions.rs` |
| Permissions and Forms | `POST /api/session/{id}/permission/{request}/reply`, `POST /api/session/{id}/form/{form}/reply`, `DELETE /api/session/{id}/form/{form}` | `crates/codenomad-client/src/agent_api/`, `packages/server-rs/src/opencode/controls.rs` |

For workspace pending-request recovery with known directories, Rune tries the CodeNomad broker (`GET /api/workspaces/{id}/pending-requests`) first. Fall back to scoped native reads only when the broker is unsupported; a broker failure leaves recovery incomplete (`crates/codenomad-client/src/agent_api/{pending_scan,forms}.rs`). Native pending Forms come from session reads or scoped `GET /api/form`; the transcript's question tool output stays independent. Global Form settlement uses `global` as session ID and an encoded `x-opencode-directory` when locating a directory-owned global Form. Preserve native cursor continuation and response envelopes; session-list, active-session and pending-request adapters have dedicated validation.

Use the native payload fields: permission `decision`, command `name`, interruption `resume`, fork `before` and inbox update `delivery`. Classify declared failures by the native tag and data, and unexpected responses by status; message text is for display.

## Routing

CodeNomad APIs use `/api/*`. The native API uses `/workspaces/:id/instance/api/*`; the server validates session placement and directory-only public selectors. Keep native internal workspace IDs out of public selectors.
