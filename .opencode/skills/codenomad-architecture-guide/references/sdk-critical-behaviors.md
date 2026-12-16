# Native OpenCode V2 Critical Behaviors

## Contract

- The Rust server authenticates and validates the loopback daemon before proxying. Discovery probes `/api/info`, `/api/status`, `/api/health` at the same endpoint with the same credentials, under one deadline and a 64 KiB response bound, advancing only on 404 (`packages/server-rs/src/opencode/daemon.rs`). Authentication, transport and malformed replies end the probe.
- Native capability recognition for unfamiliar version labels uses authenticated `/openapi.json` (`opencode/admission.rs`). See `dev-docs/OPENCODE_COMPATIBILITY.md` for consumed contracts.
- Proxy authorization and HTTP dispatch must use the same live daemon connection. Recheck connection, workspace and physical checkout ownership at dispatch, including after waits and body preparation (`opencode/proxy/{admission,dispatch,mutation}.rs`). A late stream can retire only its own connection. Never retry a write through another contract or replay an unconfirmed mutation.
- Session placement verifies `session.location.directory` and the owned workspace or linked checkout. Worktree deletion fences the same physical identity across proxy, file and Git writes (`worktrees/{ownership,fence}`).
- Inbox list rows carry their timestamp at `time.created`. The native `session.inbox.enqueued` event carries it at top-level `created`; `crates/codenomad-client/src/inbox.rs` falls back to the event item's `time.created` if needed.

## Shared Lifecycle

- The backend keeps one connection and upstream event stream for the shared service. Tab close and backend shutdown leave OpenCode running. Only explicit service actions use the host CLI's stop path.
- Apply the admitted profile environment when starting a missing daemon; a running daemon retains its startup environment. Await a complete, fresh `session.environment` snapshot before dispatching prompt, command or Shell; failure blocks the send. Keep `OPENCODE_DB` and `XDG_STATE_HOME` out of both environments.
- Treat native SSE disconnect or overflow as invalidation. Reconcile affected authoritative reads rather than replaying writes or assuming event replay.

## Ownership Matrix

| Concern | Owner |
|---|---|
| Session inputs, messages, instructions, Forms, permissions, Shell and PTY | OpenCode |
| Logical workspace, path authorization, Git mutations and permission block ownership | CodeNomad server |
| Browser/client SSE multiplexing | CodeNomad server `/api/events` |
| Background Shell display | Rune Status over the owned shell inventory and output routes |
