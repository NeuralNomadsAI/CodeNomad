---
name: codenomad-architecture-guide
description: |
  Architecture and native OpenCode V2 navigation guide for CodeNomad. Use for cross-package changes, OpenCode client calls, server routes, events, workspaces, Git, permissions, UI, or desktop integration.
---

# CodeNomad Architecture Guide

Read the relevant area conventions in `AGENTS.md` before changing code. Start with `dev-docs/architecture.md` for ownership, `dev-docs/RUNE.md` for client conventions, and `packages/server-rs/README.md` for server entry points.

## Package Map

| Area | Source |
|---|---|
| Client, platform adapters, generated UI and shared controls | `packages/rune-app/src/`, `crates/rune-theme-codenomad/` |
| Native and WebAssembly HTTP, SSE and WebSocket API client | `crates/codenomad-client/src/` |
| Route assembly, auth and CodeNomad APIs | `packages/server-rs/src/main.rs`, `auth/` and each domain |
| Native service acquisition and proxy | `packages/server-rs/src/opencode/`, including `allowlist.txt` |
| Bundled OpenCode plugins and page automation | `packages/opencode-plugins/src/` |
| Desktop automation and browser previews | `packages/server-rs/src/{automation/,native_browser/,previews/}`, `packages/rune-app/src/{platform/automation/,preview/}`; see `dev-docs/BROWSER_AUTOMATION.md` |
| Right-panel scripts | `packages/server-rs/src/extensions/scripts.rs`, `packages/rune-app/src/panel_scripts/`, `crates/codenomad-panel-script/`; see `dev-docs/PANEL_EXTENSIONS.md` |

## Native OpenCode V2 Baseline

- The Rust server uses the host CLI to discover or start one externally owned daemon, authenticates the loopback connection and qualifies its API (`packages/server-rs/src/opencode/{daemon,admission,update}.rs`). The CLI is managed independently of JavaScript plugin dependencies. Use demonstrated consumed API evidence for any new version restriction.
- Provision the bundled pruning, automation, Missions and memory integrations through `packages/server-rs/src/extensions/`. The build in `packages/opencode-plugins/scripts/native-plugin-build.mjs` leaves `effect` and `@opencode/plugin` external so native plugins share the daemon's runtime.
- OpenCode owns native sessions, messages, Forms, Shell, instructions and PTYs. CodeNomad owns workspace occurrences, directory authorization, Git mutations, permission mode ownership and the multiplexed `/api/events`.
- Send native calls through the reviewed `/workspaces/:id/instance/api/*` proxy. Public location selectors carry a directory only. Reconcile authoritative state after a stream gap, and retain the same checked owner and connection through write dispatch.

## References

- [Architecture overview](references/architecture-overview.md)
- [Server conventions](references/server-conventions.md)
- [Native API reference](references/sdk-api-reference.md)
- [Critical behaviors](references/sdk-critical-behaviors.md)
- [Integration patterns](references/sdk-integration-patterns.md)
- [Feature traces](references/feature-traces.md)
