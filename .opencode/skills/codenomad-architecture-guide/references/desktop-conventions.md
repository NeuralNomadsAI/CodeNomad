# Desktop Conventions

## Shared Model

Tauri is the Solid UI desktop host. Identity is data profile plus config identity (never the installed version or update feed; see `dev-docs/DESKTOP_DATA_PROFILES.md`): each scope has one native singleton process and one CodeNomad backend, with multiple UUID-backed windows. A second launch opens another window by default; Advanced settings can restore MRU focus, while `--new-window` always requests another window.

OpenCode sessions and messages stay in the shared global daemon. Tabs, drafts, views, restore membership, and native bounds are per-window. Client-state V3 is a per-window envelope over the V2 SHA-256 content-addressed partition graph: prepare immutable partitions, fence migration and writes on current ownership and renderer authority, atomically publish the root, then remove only partitions unreferenced by every window.

Iframe browser fallbacks are sandboxed without `allow-same-origin`; their element comments use a source-checked message bridge. SideCar iframes add `allow-same-origin` by design (trusted extensions running with the application's origin and access) so their cookie-authenticated `/sidecars/*` requests work. Never extend that flag to browser previews. SideCar proxies filter CodeNomad session/device cookies and upstream overwrites over HTTP and WebSocket. Windows Tauri browser previews use native guest webviews sharing one preview profile kept separate from the app, with no application capabilities (`dev-docs/BROWSER_AUTOMATION.md`). Tauri grants target primary webview labels, never parent-window wildcards, and native window counting must include windows containing multiple webviews.

## Current Host Paths

| Concern | Tauri |
|---|---|
| Entry and host wiring | `packages/tauri-app/src-tauri/src/main.rs` |
| Backend process | `packages/tauri-app/src-tauri/src/cli_manager.rs` |
| Launch and singleton behavior | `packages/tauri-app/src-tauri/src/launch.rs`, `identity.rs`, `local_windows.rs` |
| Data profile and transition | `packages/tauri-app/src-tauri/src/data_profile.rs`, `profile_transition.rs` |
| Deleting other data profiles | `packages/tauri-app/src-tauri/src/data_profile_cleanup.rs` |
| Native commands | command handlers registered in `packages/tauri-app/src-tauri/src/main.rs` |
| Renderer bridge | Tauri invoke/plugins through `packages/ui/src/lib/native/tauri/functions.ts` |
| Client state | `packages/tauri-app/src-tauri/src/client_state.rs` and `client_state/` |
| Shutdown | `packages/tauri-app/src-tauri/src/shutdown.rs` |
| Workspace open | `packages/tauri-app/src-tauri/src/workspace_open.rs` |
| Automation instrumentation (`dev-docs/BROWSER_AUTOMATION.md`) | `packages/tauri-app/src-tauri/src/developer_mode.rs` |

The desktop process manager starts and supervise the CodeNomad backend; it never owns or stops the shared OpenCode daemon.

A process keeps the numeric ID of a parent that exited, and Windows reuses that ID, so an unrelated process (an application an agent launched through a launcher that exited) can name a backend descendant as its parent. Every descendant walk admits a child only when it started no earlier than the process now holding its parent ID: `processTreeRows` (`packages/server/src/process-tree.ts`), which `process-stop.ts` applies to Windows, Linux (`/proc` boot clock ticks) and macOS (`ps` `lstart` seconds) rows. Code that must stop a Windows tree it spawned without these hosts (the server's foreign OpenCode version probe, desktop fixtures, tests) uses `stopWindowsProcessTree`, which also refuses a root ID reused after the spawn. Tauri needs no walk: Job Object membership on Windows and process groups elsewhere are inherited at creation.

The backend delegates only the official `service start` command through its private stdout/stdin native-parent bridge (`opencode.service.start`). Tauri executes the starter outside backend containment, so the shared daemon cannot inherit its kill-on-close Job Object. Status, password retrieval and authenticated health remain in the server lifecycle adapter. Standalone servers execute the same official CLI directly. Never expose the starter as renderer IPC or attach its daemon descendants to backend cleanup.

## Native Abstractions

- Shared dispatch and dialogs: `packages/ui/src/lib/native/native-functions.ts`
- Shared types: `packages/ui/src/lib/native/types.ts`
- Tauri adapter: `packages/ui/src/lib/native/tauri/functions.ts`
- Desktop file drop: `packages/ui/src/lib/native/desktop-file-drop.ts`
- Client state: `packages/ui/src/lib/native/client-state.ts`
- Remote Control lifecycle: `packages/server/src/remote-control/manager.ts`
- Runtime detection: `packages/ui/src/lib/runtime-env.ts`

Use these abstractions instead of importing host APIs into feature components.

## Checklist

- [ ] Tauri Rust/plugin behavior updated and tested
- [ ] Shared UI native abstraction remains host-agnostic
- [ ] Multi-window, restore, navigation, and shutdown invariants preserved
