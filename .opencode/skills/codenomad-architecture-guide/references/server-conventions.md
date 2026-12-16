# Server Conventions

## Axum API

- Define routes in their owning Rust domain and compose them in `packages/server-rs/src/main.rs`. Use the shared application state and error helpers in `packages/server-rs/src/app.rs`.
- Keep CodeNomad controls under `/api/*`. The `/workspaces/:id/instance/api/*` prefix belongs to the reviewed OpenCode proxy.
- Check the Rust response or event producer and its `crates/codenomad-client` consumers together. `packages/server-rs/src/meta.rs` declares the optional route families.

## OpenCode Service

- Reuse `packages/server-rs/src/opencode/mod.rs` and one native stream. Never start or stop OpenCode per workspace. Keep explicit host service operations and backend shutdown separate.
- `packages/server-rs/src/extensions/` provisions the bundled native integrations. Keep discovery and presence checks, transport access and execution-time owner validation at their respective boundaries.
- `packages/server-rs/src/opencode/{launch,session_environment}.rs` handles the profile's startup and per-send execution environment. OpenCode owns its persistent service state.

## Trust Boundaries

- Validate public directory selectors, resolve worktree slugs on the server, and verify native session placement. Keep proxy allowlisting, request admission and dispatch fences together in `packages/server-rs/src/opencode/proxy/`.
- Validate Git inputs and checkout ownership in `packages/server-rs/src/git/`. Keep permission block ownership in server state (`packages/server-rs/src/sessions/permission_mode/`).

## Configuration

`packages/server-rs/src/settings/document.rs` resolves the selected configuration directory, reads and writes `config.yaml` and `state.yaml`, and claims stable server identity. `settings/mod.rs` owns the documents and mutations, including owner-scoped patches; `settings/migrate.rs` handles JSON migration.
