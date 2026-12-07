---
name: codenomad-architecture-guide
description: |
  Architecture and native OpenCode V2 navigation guide for CodeNomad. Use for cross-package changes, OpenCode client calls, server routes, events, workspaces, Git, permissions, UI, or desktop integration.
---

# CodeNomad Architecture Guide

## Start Here

- Area rules: before changing an area, read its document from the Area conventions index in `AGENTS.md`.
- UI: read the code style and UI rules in `dev-docs/RUNE.md`; visible text comes from the catalogues.
- Server: read `references/server-conventions.md` and `references/feature-traces.md`.
- OpenCode: read the three `sdk-*.md` references before changing client calls or service lifecycle.
- Desktop (native Rune app): read `dev-docs/RUNE.md`.
- Desktop automation and browser previews: read `dev-docs/BROWSER_AUTOMATION.md`.

## Native OpenCode V2 Baseline

- Runtime requirements live in `opencode/runtime-support.ts`; consumed contracts and qualification live in `dev-docs/OPENCODE_COMPATIBILITY.md`. Each blocking requirement needs demonstrated API/behavior evidence. Shared-daemon restart is explicit and uses the native-parent launch bridge; see `dev-docs/OPENCODE_RUNTIME_SETUP.md`.

- The TypeScript server pins the official `@opencode/client`; native plugins pin `@opencode/plugin` for authoring and use `packages/server/scripts/native-plugin-build.mjs` to keep Effect/public SDK modules external. The daemon supplies their runtime instances. The canonical server-info client is `server.info()`, adapted to the authenticated discovered route. Review official V2 docs, installed declarations, generated wire paths and native integration tests when upgrading. Never infer a minimum from a dependency pin. Keep qualification evidence in PR/CI logs.
- Do not use `@opencode-ai/sdk`, `@opencode-ai/sdk/v2/client`, or `createOpencodeClient()`; follow installed `@opencode/client` declarations.
- Never add general plugin extension points. The narrow native integrations are the bundled `codenomad.automation` plugin, project-local native session coordination (`codenomad.missions`) and the bundled session-pruning RPC; see `dev-docs/BROWSER_AUTOMATION.md`, `dev-docs/MISSIONS.md` and `dev-docs/SESSION_PRUNING_RPC.md`. All automation tools follow backend presence, sharing the authenticated native transport and execution-time session/window fences.
- The server uses the selected host or WSL CLI's official `service status`, `service start`, and `service get password` lifecycle to connect to one externally owned global OpenCode daemon. It owns no private port/database/registration/PID and never stops the daemon on backend shutdown. WSL requires Windows localhost forwarding and uses no cross-namespace PID operations.
- Rune reaches OpenCode through the CodeNomad proxy with `crates/codenomad-client`.
- OpenCode owns session APIs, native Forms, session Shell (`client.session.shell`), session instructions (`client.session.instructions.entry`), location-scoped shells, and interactive PTYs. Forms list through `client.form.list({ location })` and settle through `client.session.form.reply/cancel`; global Forms use the encoded directory header. The Status panel joins native background-job shell IDs to the Location's `client.shell.list` records through the owned background-shells route, refreshing on Shell events, tool completion and reconnect while visible. Output/removal use the ownership-checking Shell proxy; a tool shell is authorized by its originating session. Interactive `client.pty.*` terminals remain separate.
- CodeNomad owns logical project records, directory authorization, Git status/diff/stage/unstage/commit, session permission block ownership, and `/api/events`. Closing a project tab deletes that occurrence's backend record; native sessions continue. CodeNomad never evicts native Locations. Whole-window close, quit and reload preserve restoration behavior.
- OpenCode owns the global daemon's standard state and database. Configured environment variables are passed to `service start` for a missing daemon; an existing daemon is unchanged. Before each session prompt/command/shell send, the authorized proxy also applies the profile's complete execution-host environment via `session.environment`. `OPENCODE_DB`/`XDG_STATE_HOME` ownership settings are ignored. See `dev-docs/SESSION_ENVIRONMENT.md` for scope and limitations.
- Native desktop identity is data profile plus config identity (`dev-docs/DESKTOP_DATA_PROFILES.md`): one singleton process/backend per scope and multiple UUID windows. A second launch opens another window by default; Advanced settings can restore MRU focus, while `--new-window` always requests another window. Each scope isolates native state; OpenCode sessions/messages are shared while tabs/drafts/views are per-window.
- Iframe preview fallbacks are sandboxed without same-origin access; native browser guests share one preview profile kept separate from the application renderer and get no application capabilities (frame policy in `dev-docs/architecture.md`).

## Package Map

External right-panel addons are Rune panel scripts (`packages/rune-app/src/panel_scripts/`,
served by `packages/server-rs/src/extensions/scripts.rs` under `/api/panel-scripts`) and HTML panel extensions (`/api/panel-extensions`, served by `packages/server-rs` and the
TypeScript server's `packages/server/src/panel-extensions/`), two package formats; see `dev-docs/PANEL_EXTENSIONS.md`. They are sandboxed packages with their own consent and loading path. Never run
author code with application authority, expose generic RPC or grant native commands.

- `packages/server/`: Fastify control API, shared OpenCode service, locations, auth, filesystem, Git, permissions, speech.
- `packages/rune-app/`: native Rune app (desktop, web and Android) on the Rust server `packages/server-rs/`.
- `crates/codenomad-client/`: typed CodeNomad and OpenCode API client shared by native and WebAssembly builds.

## Integration Paths

- Shared service: `packages/server/src/workspaces/opencode-service.ts`
- Location ownership: `packages/server/src/workspaces/manager.ts`
- OpenCode proxy: `packages/server/src/server/http-server.ts`
- CodeNomad and OpenCode API client, events: `crates/codenomad-client/`
- Git mutations: `packages/server/src/workspaces/git-mutations.ts`
- Conversation permissions: `packages/server/src/permissions/`, `packages/server/src/server/routes/session-permission-mode.ts`
- Desktop host: `packages/rune-app/src/platform/`
- Desktop automation: `packages/server/src/opencode/automation-plugin.ts`, `packages/server/src/opencode/automation/desktop-plugin.ts`, `packages/server/src/server/routes/automation-plugin.ts`, `packages/server/src/developer-cdp.ts`, `packages/server/src/automation/page/`

## Rules

- Inspect installed declarations under `node_modules/@opencode/client/dist/promise/`; generated names are the source of truth.
- Public locations are directory-only `LocationPublicRef`; `location.get().project` owns project metadata. Never send the internal/event `LocationRef.workspaceID` as a request selector. Validate directory ownership at the server boundary.
- Send CodeNomad operations through `/api/*`; send OpenCode operations through `/workspaces/:id/instance/api/*`.
- Consume the multiplexed CodeNomad SSE stream at `/api/events`; do not create one OpenCode process or event stream per workspace. Native events are volatile, so reconnect must reconcile authoritative state.
- Treat the instance proxy allowlist as an integration boundary. Upstream routes are exposed only after review.
- Keep Git mutations and permission mode ownership in CodeNomad; OpenCode owns permission evaluation and settlement.
- Check `packages/server/src/api-types.ts` and `crates/codenomad-client` consumers together when changing CodeNomad events or responses.

## Anti-Patterns

| Avoid | Use |
|---|---|
| Per-worktree clients/processes | Root proxy client plus native location/directory inputs |
| General server plugin or background-process extension points | Native OpenCode APIs; narrow reviewed automation/browser-preview, Missions and session-pruning integrations |
| Hardcoded UI strings | `strings::t` and every locale's catalogue |

## References

- `references/architecture-overview.md`
- `references/server-conventions.md`
- `references/sdk-api-reference.md`
- `references/sdk-integration-patterns.md`
- `references/sdk-critical-behaviors.md`
- `references/feature-traces.md`
