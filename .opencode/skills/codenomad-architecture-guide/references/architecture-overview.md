# Architecture Overview

## Runtime Shape

Rune (`packages/rune-app`) uses `crates/codenomad-client` to call the Rust server. `packages/server-rs/src/main.rs` registers CodeNomad's `/api/*` and the guarded native proxy, which talks to one externally owned OpenCode service. `packages/server-rs/src/events/bridge/` maps the daemon stream into the multiplexed client `/api/events` feed.

`packages/server-rs/src/workspaces.rs` validates the native location before creating a logical project occurrence. Closing a tab detaches it immediately and makes a best-effort background request to delete its server record. Native conversations continue. Desktop profile identity and process coordination are in `packages/rune-app/src/platform/{data_profiles/,launch.rs}`. Each profile/config scope owns its managed backend, and each window has its own restored projects, drafts and layout.

## Boundaries

| Owner | Responsibilities |
|---|---|
| OpenCode | Sessions, messages, permission evaluation and settlement, Forms, Shell, instructions and PTYs |
| Rust server | Logical workspaces, worktree authorization, Git, proxy, settings, permission block ownership, auth, speech, events and automation bridge |
| Rune | App state, rendering and user interaction; platform adapters for windows, files, notifications and previews |
| Bundled OpenCode plugins | Session pruning and history contracts, Missions, memory and automation |

Native background Shells are independent of session Shell and interactive PTY. Use native Forms as the sole pending question queue. Application-host preview paths use an opaque sandbox. A saved-server SideCar on a per-token `*.preview.localhost` host retains its isolated origin with `allow-same-origin`. Native Web Previews and SideCars use separate webview stores, each scoped to the data profile and normalized config identity (`crates/codenomad-desktop-webview/src/storage.rs`). Local SideCars are trusted tools. See `dev-docs/architecture.md` for the preview and SideCar boundaries.

## Persistence

`packages/server-rs/src/settings/document.rs` resolves `config.yaml`, `state.yaml` and `instances/`; `settings/migrate.rs` reads `config.json` for migration. OpenCode owns its own service database and state. The Rust backend discovers the daemon and starts it when missing with the admitted startup environment (`packages/server-rs/src/opencode/mod.rs`), in both desktop-managed and standalone launches. Session input additionally synchronizes the profile environment through the native proxy.
