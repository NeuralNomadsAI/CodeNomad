# Feature Traces

Server paths below are relative to `packages/server-rs/src/`; client paths are relative to `crates/codenomad-client/src/`.

## Workspace And Location

1. Rune opens a folder through `/api/workspaces`; `workspaces.rs` verifies the physical directory and native placement before publishing the occurrence.
2. `opencode/{mod,daemon}.rs` acquires the shared authenticated daemon through the host CLI. `events/bridge/` publishes workspace-native status into `/api/events`.
3. Tab close detaches the view immediately and requests best-effort background deletion of the owned record; native sessions keep running. `packages/rune-app/src/workspace/persistence.rs` restores tabs from saved state. On browser departure, `packages/rune-app/src/platform/storage/web.rs` can save the snapshot and send keepalive deletions for old records.

## Prompt, Shell, Instructions, And PTYs

1. The scoped client (`backend.rs`, `agent_api/`) prefixes native calls with `/workspaces/:id/instance`.
2. `opencode/proxy/` validates the request and its conversation Location. Prompt, command and Shell sends synchronize the profile's environment before dispatch.
3. Classic voice uses the native session instructions entry API. Gemini Live and OpenAI Realtime use CodeNomad’s `/api/speech/conversation/live` WebSocket. Session Shell uses `/api/session/{id}/shell`; interactive PTY has separate routes.
4. Status background Shells uses `opencode/proxy/shells.rs` to join running jobs to Location-scoped shell records. Output and removal recheck ownership and preserve native output cursors.

## Conversation Permissions

1. The event bridge sends native permission events to owned occurrences.
2. Rune recovers pending requests and submits decisions through `agent_api/`. The server validates exact pending identities in `opencode/controls.rs` and records permission receipts in `sessions/receipts.rs`.
3. `session.permissions` invalidates the displayed mode; `sessions/permission_mode/` checks the current rules against CodeNomad's owned block.

## Git Changes

`git/mod.rs` registers `git-status`, `git-diff`, `git-stage`, `git-unstage`, `git-discard`, and commit routes under `/api/workspaces/:id/worktrees/:slug/`. The server resolves the owned checkout and validates paths and mutations.

## Events

`events/{upstream.rs,bridge/,hub.rs}` receives and routes native events; `/api/events` combines them with CodeNomad’s `workspace.filesChanged`, `storage.configChanged` and `storage.stateChanged` invalidations. `stream.rs` and `stream_browser.rs` receive them. Recover authoritative state after disconnect; use native `session.execution.*` for execution state and `filesystem.changed` and `config.updated` for invalidation.
