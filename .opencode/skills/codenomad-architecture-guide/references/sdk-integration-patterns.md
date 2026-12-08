# Native OpenCode V2 Integration Patterns

## Shared Service

Use the shared `Native` connection in `packages/server-rs/src/opencode/mod.rs`. Keep connection acquisition and capability admission separate from functional requests. The server runs the host CLI's lifecycle; native plugins share the runtime's Effect and plugin API. See `sdk-api-reference.md` and `dev-docs/SESSION_ENVIRONMENT.md`.

## Locations And Directories

Workspaces enter ready state only after folder and native Location validation (`packages/server-rs/src/workspaces.rs`). Public selectors are directory-based; reject a client-supplied workspace ID rather than dropping it. Use the project's scoped `crates/codenomad-client` backend with explicit native Location input where needed. Session-scoped calls revalidate the session's placement and live checkout at the server boundary.

## Session Shell, Background Shells, And PTYs

- Session Shell's `/api/session/{id}/shell` route sends a command into its conversation. Classic voice uses the experimental session instructions entries; Gemini Live and OpenAI Realtime use CodeNomad’s `/api/speech/conversation/live` WebSocket.
- `packages/server-rs/src/opencode/proxy/shells.rs` joins running `/api/experimental/job?kind=shell&status=running` results to native Shells by Location and authorizes output and removal by the originating session, or `cwd` for direct API shells.
- `packages/rune-app/src/shell/status_background_shells/` refreshes Status when it is visible and expanded on shell lifecycle, tool completion and reconnect. Interactive PTY uses the separate native `pty` API.

## Event Flow

`packages/server-rs/src/events/bridge/mod.rs` opens `/api/event` and passes the response body to the SSE decoder in `events/upstream.rs`. The bridge routes `instance.event` by verified ownership, and `events/mod.rs` multiplexes CodeNomad events. Reconnect in `crates/codenomad-client/src/stream.rs` or `stream_browser.rs` triggers authoritative recovery in the active consumers.

## CodeNomad Policy Boundaries

Git reads and writes stay in `packages/server-rs/src/git/`. Conversation permission mode and its owned rule record stay in `packages/server-rs/src/sessions/permission_mode/`; native `session.permissions` invalidates display state.
