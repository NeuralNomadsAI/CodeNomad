# Profile environment at send time

The Rust backend applies `server.environmentVariables` before a conversation's next prompt, custom command or session shell request. Under [`opencode_proxy`](../packages/server-rs/src/opencode_proxy/), `mutation/pre_send.rs` verifies session and checkout ownership and sends a complete `PUT /api/session/{sessionID}/environment` with `{ variables }`. `dispatch.rs` rechecks authority before forwarding the input on the same connection. A failed snapshot or native write refuses the input with `session_environment_failed`; logs carry a fixed diagnostic and omit values and request bodies.

The client treats `session_environment_failed` with `X-CodeNomad-Before-Dispatch: 1` as a definite rejection. Rune restores the draft when the composer can accept it without overwriting newer edits (`crates/codenomad-client/src/backend/prompt.rs`, `packages/rune-app/src/composer/actions/reconcile.rs`).

The [ordinary session guard](../packages/server-rs/src/opencode_wire/mod.rs) recognizes a schedule carrier by any of four signals: an ID starting `ses_cn_schedule_`, the presence of `metadata["codenomad.schedule-carrier"]`, model provider ID `codenomad-missions-local` or the title `Mission schedule carrier`. Both `mutation/recheck.rs` and `mutation/finalize.rs` apply `is_carrier_session` to the freshly read record. Ordinary input and writes reject the reserved metadata keys `schedule`, `automation` and `codenomad.schedule-carrier`. The workspace mutation gate excludes `POST /api/experimental/session/import` entirely.

Family moves check every member before moving that family; temporary discard checks all affected sessions before deletion. Worktree evacuation checks and moves one family at a time. If a later family contains a carrier, evacuation aborts and attempts to roll back earlier moves after rechecking checkout and session ownership (`packages/server-rs/src/worktrees/linked/placement.rs`, `packages/server-rs/src/worktrees/linked/remove.rs`, `packages/server-rs/src/temporary_workspaces/handlers.rs`).

## Two conversations after a settings change

Set `CN_MIGRATION_TEST` to `first` in an isolated profile. Send a shell request
through CodeNomad in conversations A and B, then change the override to
`changed`. Both conversations use the same OpenCode process. What will a new
shell see?

Follow the [two-session fixture](../scripts/test-session-environment-native.mjs).
It uses direct `client.session.shell` calls to observe an existing session
environment and proxied calls to apply a new one.

| Action | Observation |
|---|---|
| Create A and B and read A's session record before the first proxied send. | Both direct probes report the variable absent. |
| Send through the proxy in A and B. | Each shell reports `first`. |
| Change the setting and read A's session record. | A direct probe in A still reports `first`. |
| Send through the proxy in A only. | A reports `changed`. A direct probe in B still reports `first`. |
| Send through the proxy in B, then clear the override and send in A. | B reports `changed`. A reports the variable absent. The daemon PID stays the same. |

If B appears stale, check which route started its shell and which session ID
received the last environment PUT. The [pre-send handler](../packages/server-rs/src/opencode_proxy/mutation/pre_send.rs)
applies the environment for prompts, custom commands and session shells.
Prompts and custom commands then enter the [memory synchronization](AGENT_MEMORY.md#session-instruction-synchronization)
and account selection path. A shell skips that step.

## Fresh profile reads at admission

`packages/server-rs/src/opencode/session_environment.rs` opens the resolved configuration file anew for each send. The path can name a custom `.yaml` or `.yml` file (`packages/server-rs/src/settings/document.rs`). The reader rejects a document containing the top-level `preferences` key before looking for the server owner. A genuinely absent file or an accepted document with no server owner or environment map supplies empty overrides; the process environment supplies the base. Clearing an override restores its inherited value, when present. On Windows, the reader matches names using ASCII case folding.

The per-send filter omits names beginning with `CNRS_` and exactly these other names, using ASCII case-insensitive checks for both inherited variables and overrides: `OPENCODE_PASSWORD`, `OPENCODE_SERVER_PASSWORD`, `CODENOMAD_SERVER_PASSWORD`, `CODENOMAD_AUTOMATION_BRIDGE_TOKEN`, `CODENOMAD_BOOTSTRAP_TOKEN`, `OPENCODE_DB`, `XDG_STATE_HOME` and `OPENCODE_CONFIG_CONTENT`. Other valid names, including `OPENCODE_CONFIG_DIR`, pass through in production snapshots.

[Isolated native fixtures](NATIVE_FIXTURES.md#rust-server-fixtures) use a restricted inherited environment. They skip profile overrides outside the fixture allowlist or named in `server.secureEnvVars` (`packages/server-rs/src/opencode/session_environment.rs`, `packages/server-rs/src/bench/fixture_env.rs`).

[Admission](../packages/server-rs/src/opencode_proxy/admission/location.rs) can start the
blocking profile read while other checks run. `PendingSnapshot::finish` uses
a two-second deadline measured from `start_snapshot`. A blocking read can
outlive the wait. If the wait times out, the send fails and the late result
cannot authorize it. The reader enforces a 1 MiB file limit and a separate
YAML expansion budget. Invalid UTF-8, duplicate keys, invalid shapes or
environment entries, unreadable files and nonregular files fail closed.
Values must be strings.

[`read_snapshot`](../packages/server-rs/src/opencode/session_environment.rs)
can reuse parsed settings after reading the bytes. Its 32-entry cache keys
on the content digest and whether an isolated fixture is active. The server
rebuilds the variable map for each send. Compare two identical sends with a
same-length file edit in the [proxy tests](../packages/server-rs/src/opencode_proxy/shell_proxy_tests/prompt_dispatch_tests.rs):
the identical send skips YAML parsing but still writes the environment.
Never use an older cache entry to recover from a failed file read.

## Scope

When OpenCode launches a local Shell, it looks up the current snapshot by session ID; a Shell without a session ID or without a stored snapshot uses OpenCode's process environment ([OpenCode 2.4.2 `shell.ts`](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/core/src/shell.ts#L966-L973)). A queued prompt therefore uses the environment current at shell launch; a later send to the same session can replace it before that launch. Running processes retain their environment. Other clients can replace the snapshot between CodeNomad's separate environment and input requests. CodeNomad updates a child conversation when it sends to that child. Providers, MCP/LSP and independent terminals continue to use their execution process's environment.

CodeNomad passes allowed daemon-start overrides to `opencode service start` (`packages/server-rs/src/opencode/launch.rs`, `packages/server-rs/src/opencode/daemon.rs`). OpenCode overlays values saved by `opencode service set env` on that inherited environment when spawning the daemon, keeping inherited `XDG_STATE_HOME` rather than applying a saved value ([OpenCode 2.4.5 service config](https://github.com/anomalyco/opencode/blob/v2.4.5/packages/cli/src/services/service-config.ts#L135-L156), [process spawn](https://github.com/anomalyco/opencode/blob/v2.4.5/packages/client/src/service-contender.ts#L19-L29)).

The Mission plugin delivers instructions directly through OpenCode's `ctx.session.prompt` in [`runtime-instruction.ts`](../packages/opencode-plugins/src/missions-v3/runtime-instruction.ts). Distinguish that native call from a workspace proxy send when diagnosing the environment seen by a scheduled task. See [Missions](MISSIONS.md).

## Validation

Server regressions live in `packages/server-rs/src/opencode/session_environment.rs` and `packages/server-rs/src/opencode_proxy/shell_proxy_tests/`. Use isolated files, sessions and processes for environment qualification.

`bun scripts/test-session-environment-native.mjs <isolated-cli>` runs the
two-session case above and checks inherited `PATH` and the temporary directory.
On Windows it also checks Git Bash when available beside the fixture Git.
See [workspace and session fixtures](NATIVE_FIXTURES.md#workspace-and-session-fixtures).

## Agent conventions

- Keep the environment write server-side, after ownership admission and before dispatch. Reads and settings edits leave native sessions untouched. Keep snapshot and write failures fail-closed and redact values.
