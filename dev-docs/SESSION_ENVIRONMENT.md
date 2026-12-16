# Profile environment at send time

The Rust backend applies `server.environmentVariables` before a conversation's next prompt, custom command or session shell request. `packages/server-rs/src/opencode/proxy/mutation.rs` validates ownership and worktree admission, sends a complete `PUT /api/session/{sessionID}/environment` with `{ variables }`, then rechecks its authority before forwarding the input on the same connection. A failed snapshot or native write refuses the input with `session_environment_failed`; logs carry a fixed diagnostic and omit values and request bodies.

The client treats `session_environment_failed` with `X-CodeNomad-Before-Dispatch: 1` as a definite rejection. Rune restores the draft when the composer can accept it without overwriting newer edits (`crates/codenomad-client/src/backend.rs`, `packages/rune-app/src/composer/actions/reconcile.rs`).

The ordinary session mutation guard (`packages/server-rs/src/opencode/proxy/guards.rs`) classifies a session as a carrier if any one of these matches: an ID starting `ses_cn_schedule_`, the presence of `metadata["codenomad.schedule-carrier"]`, model provider ID `codenomad-missions-local` or the title `Mission schedule carrier`, applying the full predicate to both the initial and freshly read records. The workspace proxy's subsequent fresh-read rechecks (`packages/server-rs/src/opencode/proxy/mutation.rs`) rerun only the `metadata["codenomad.schedule-carrier"]` check. Family moves check every member before moving that family; temporary discard checks all affected sessions before deletion. Worktree evacuation checks and moves one family at a time. If a later family contains a carrier, evacuation aborts and attempts to roll back earlier moves after rechecking checkout and session ownership (`packages/server-rs/src/worktrees/linked/placement.rs`, `packages/server-rs/src/worktrees/linked/remove.rs`, `packages/server-rs/src/temporary_workspaces/handlers.rs`). Ordinary input and writes reject the reserved metadata keys `schedule`, `automation` and `codenomad.schedule-carrier`. The workspace mutation gate excludes `POST /api/experimental/session/import` entirely.

## Fresh profile reads at admission

`packages/server-rs/src/opencode/session_environment.rs` opens the resolved configuration file anew for each send. The path can name a custom `.yaml` or `.yml` file (`packages/server-rs/src/settings/document.rs`). The reader rejects a document containing the top-level `preferences` key before looking for the server owner. A genuinely absent file or an accepted document with no server owner or environment map supplies empty overrides; the process environment supplies the base. Clearing an override restores its inherited value, when present. On Windows, the reader matches names using ASCII case folding.

The per-send filter omits names beginning with `CNRS_` and exactly these other names, using ASCII case-insensitive checks for both inherited variables and overrides: `OPENCODE_PASSWORD`, `OPENCODE_SERVER_PASSWORD`, `CODENOMAD_SERVER_PASSWORD`, `CODENOMAD_AUTOMATION_BRIDGE_TOKEN`, `CODENOMAD_BOOTSTRAP_TOKEN`, `OPENCODE_DB`, `XDG_STATE_HOME` and `OPENCODE_CONFIG_CONTENT`. Other valid names, including `OPENCODE_CONFIG_DIR`, pass through in production snapshots.

[Isolated native fixtures](NATIVE_FIXTURES.md#rust-server-fixtures) use a restricted inherited environment. They skip profile overrides outside the fixture allowlist or named in `server.secureEnvVars` (`packages/server-rs/src/opencode/session_environment.rs`, `packages/server-rs/src/bench/fixture_env.rs`).

The two-second admission deadline covers waiting for the single reader permit and its result. A blocking read that has started can outlive the deadline and hold the permit until it finishes; the timed-out send is refused and its late result is discarded. The reader enforces a 1 MiB file limit and a separate YAML expansion budget. Invalid UTF-8, duplicate keys, invalid shapes or environment entries, unreadable files and nonregular files fail closed. Values must be strings. Never fall back to cached settings, a different file or another profile.

## Scope

When OpenCode launches a local Shell, it looks up the current snapshot by session ID; a Shell without a session ID or without a stored snapshot uses OpenCode's process environment ([OpenCode 2.4.2 `shell.ts`](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/core/src/shell.ts#L966-L973)). A queued prompt therefore uses the environment current at shell launch; a later send to the same session can replace it before that launch. Running processes retain their environment. Other clients can replace the snapshot between CodeNomad's separate environment and input requests. CodeNomad updates a child conversation when it sends to that child. Providers, MCP/LSP and independent terminals continue to use their execution process's environment.

CodeNomad passes allowed daemon-start overrides to `opencode service start` (`packages/server-rs/src/opencode/launch.rs`, `packages/server-rs/src/opencode/daemon.rs`). OpenCode overlays values saved by `opencode service set env` on that inherited environment when spawning the daemon, keeping inherited `XDG_STATE_HOME` rather than applying a saved value ([OpenCode 2.4.5 service config](https://github.com/anomalyco/opencode/blob/v2.4.5/packages/cli/src/services/service-config.ts#L135-L156), [process spawn](https://github.com/anomalyco/opencode/blob/v2.4.5/packages/client/src/service-contender.ts#L19-L29)).

Bundled Missions inputs through the authenticated bridge have their own authority checks and environment write (`packages/server-rs/src/missions/bridge.rs`, `sync_environment`). That path reads the server owner, excludes the authenticated daemon password value, and refuses WSL rather than applying a host snapshot to a different execution host. See [Missions](MISSIONS.md).

## Validation

Server regressions live in `packages/server-rs/src/opencode/session_environment.rs` and `packages/server-rs/src/opencode/proxy/shell_proxy_tests/`. Use isolated files, sessions and processes for environment qualification.

`npm run test:native:session-environment -- <isolated-cli>` drives native shells in two sessions and checks inherited values, next-send overrides and removal, and an unchanged daemon PID. On Windows it also checks Git Bash when available beside the fixture Git. See [workspace and session fixtures](NATIVE_FIXTURES.md#workspace-and-session-fixtures).

## Agent conventions

- Keep the environment write server-side, after ownership admission and before dispatch. Reads and settings edits leave native sessions untouched. Keep snapshot and write failures fail-closed and redact values.
