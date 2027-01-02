# OpenCode runtime setup and admission

| Guide | Contents |
| --- | --- |
| [OPENCODE_SETUP_RECOVERY.md](OPENCODE_SETUP_RECOVERY.md) | Setup surfaces, version probe expiry, selecting/removing a local executable, installation/updates, older installations, shared service actions, Config Files directory, and global log snapshots |

## Admission

The backend authenticates the running service before admitting its API. `packages/server-rs/src/opencode/daemon.rs` uses the selected host CLI's `service status`, `service get password` and `/api/info`. It requires a loopback HTTP(S) origin and normalizes `0.0.0.0` to `127.0.0.1`. Credentialed discovery bypasses proxies and refuses redirects. A stopped status can fall back to bounded, read-only registration/configuration discovery before any start. An authenticated registration must match the reported PID; a refused connection can establish a stale registration, whereas authentication or transport uncertainty blocks a start.

On HTTP 404 the authenticated metadata read falls back from `/api/info` to `/api/status`, then to `/api/health`. A valid reply supplies the endpoint's version and PID. `packages/server-rs/src/opencode/mod.rs` compares URL, password, version and PID: when discovery finds a replacement, it retires the captured connection and qualifies the new endpoint even at the same URL. OpenCode owns its service files and database.

`packages/server-rs/src/opencode/admission.rs` rejects numeric release versions below **2.6.7** with or without build metadata (for example `2.6.6+build`) and numbered `0.0.0-beta-*` builds before schema recognition (`426`, `opencode_update_required`). The exact minimum uses the known contract. Remaining labels go through authenticated, read-only recognition of `/openapi.json`: session, permission, Form and inbox shapes; the session environment PUT; and assistant and compaction replay fields. Recognition also records optional configuration-reload and on-demand automation capabilities. See [qualification policy](OPENCODE_COMPATIBILITY.md#qualification-policy) for the required behaviours.

## Opening a workspace

Opening a folder in Rune ([`open_path`](../packages/rune-app/src/launcher/projects.rs)) sends `POST /api/workspaces` to [`workspaces::create`](../packages/server-rs/src/workspaces.rs), which calls [`Native::acquire`](../packages/server-rs/src/opencode/acquire.rs) with a 30-second [`daemon::TIMEOUT`](../packages/server-rs/src/opencode/daemon.rs) before checking `/api/location`.

### Acquire, verify and reuse

1. **Fresh reuse.** When `endpoint` was confirmed within [`RECHECK`](../packages/server-rs/src/opencode/mod.rs) (30 s), `Native::acquire` returns the shared `Arc<Endpoint>` directly, skipping CLI and HTTP probes.
2. **Stale recheck.** Past 30 s, `Native::acquire` returns the live endpoint immediately and starts or joins one detached `AcquireFlight` in the background. A failed or empty recheck keeps that endpoint active. A different daemon retires the old handle and qualifies the replacement.
3. **Cold start or invalidation.** With no validated endpoint, callers await one shared [`run_acquire`](../packages/server-rs/src/opencode/acquire.rs) flight within their deadline; cancelling one waiter leaves siblings intact. `run_acquire` calls [`Lifecycle::discover`](../packages/server-rs/src/opencode/daemon.rs). On `Ok(None)`, it validates the startup environment, re-runs `discover` once, revives a failed OpenCode login unit on Linux — a standalone server only, when the unit's executable is the one acquisition would run and its pinned environment covers what the lazy spawn would set, at most once per process and within a bounded share of the deadline, re-checking the flight before the lazy spawn — adopts the daemon systemd started when one appears, and otherwise invokes `Lifecycle::start_with_env`, checking `generation` before spawn and attachment.
4. **Admission and transport reuse.** Every discovered or started daemon passes [`admission::inspect`](../packages/server-rs/src/opencode/admission.rs) before attachment and HTTP pool selection (`30 s` idle for `>= 2.6.4`, `2 s` otherwise in [`connection.rs`](../packages/server-rs/src/opencode/connection.rs)). Under [`handle_transport_error`](../packages/server-rs/src/opencode/connection.rs), a fresh connect error invalidates immediately. A reused-socket reset keeps the endpoint active and runs one pool-free [`verify_endpoint_live`](../packages/server-rs/src/opencode/daemon.rs) probe, retiring it on `(version, pid)` mismatch, failure or non-2xx reply.

### Unavailable versus incompatible

[`admission::Refusal`](../packages/server-rs/src/opencode/admission.rs) separates three outcomes:

- **Incompatible (`Refusal::Unsupported`):** A below-minimum release or failing `/openapi.json` schema returns HTTP `426` (`opencode_update_required`, `reason`) from [`workspaces::create`](../packages/server-rs/src/workspaces.rs) and the [workspace proxy](../packages/server-rs/src/opencode_proxy/request.rs). [`update::status`](../packages/server-rs/src/opencode/update.rs) reports `serviceState: "incompatible"` (or `"restart_required"` with a newer binary).
- **Missing (`Refusal::Missing`):** Without an OpenCode CLI to run, workspace
  creation returns the same `426` with `reason: "missing"`; the proxy returns
  HTTP `502`.
- **Unavailable (`Refusal::Failed`):** Another acquisition failure, such as a
  failed start or unreachable daemon, returns HTTP `400` on workspace creation
  and HTTP `502` on the proxy.

The launcher shows the first two on the refused folder, with the way to
Settings, and opens it again once OpenCode is installed or restarted
([`opencode_update.rs`](../packages/rune-app/src/launcher/opencode_update.rs)).

The [status route](../packages/server-rs/src/opencode/update.rs) only discovers
an existing service. It probes the CLI first. A missing executable yields
`state: "missing"` and an invalid one yields `state: "error"`; both skip
service discovery. With a valid CLI, finding no running service gives
`serviceState: "stopped"`. A discovery error or `Refusal::Failed` during
inspection gives `serviceState: "error"` and `serviceError: "service_check_failed"`.

Compare a [background recheck and a socket reset](../packages/server-rs/src/opencode/daemon_tests.rs)
with a [binary change during discovery](../packages/server-rs/src/opencode/service_regression_tests.rs).
In the last case, the new selection must get its own result even if the
previous discovery fails late.

## Start OpenCode at login

Settings → OpenCode → **Launch at startup** owns one OS artifact per account and configuration folder. `GET /api/opencode/login-start` reports `on`, `off` or `unavailable`; `POST` takes `{ enabled }` and requires authentication to be enabled and the caller's principal to be live. The remote catalog admits that POST for paired server devices (`packages/server-rs/src/auth/mod.rs`, `packages/server-rs/src/auth/remote.rs`). `packages/server-rs/src/opencode/login_start.rs` serializes reads and writes. Updating the artifact leaves a running daemon in place.

The server that receives the request decides what starts at login:

- **Desktop server** (`--desktop-daemon`): the entry starts `codenomad-rs` with `--start-opencode-on-boot`, which then starts OpenCode from a host executable; a selected WSL executable is refused. At startup, the server refreshes an existing entry only when it targets this same binary, a target file that no longer exists, or (on Linux) one of CodeNomad's per-user AppImage copies (`CodeNomad/server/versions/<key>/codenomad-rs` or `CodeNomad/bin/codenomad-rs`) when the server is an AppImage, such a copy, or installed under `/usr` or `/opt`. It skips the refresh on Linux when another process holds the staging lock; an entry pointing to another existing installation or an unreadable target is left untouched, while an explicit change in Settings still takes over from any copy. The default configuration folder's server also replaces an OpenCode entry that CodeNomad owns. On Linux, an AppImage (an executable inside a canonical non-root `APPDIR` or under `/tmp/.mount_` / `/tmp/appimage_extracted_`) stages its complete server payload (`codenomad-rs`, `public/` and `plugins/`) atomically into a versioned private directory under `<XDG_DATA_HOME or ~/.local/share>/CodeNomad/server/versions/` (resolving symlinks on the data root and its `CodeNomad`, `server` and `versions` container folders to canonical paths). Operations that touch staged versions run to completion under one cross-process lock across staging, unit update and cleanup (falling back to the in-process mutex without deleting old versions if the filesystem does not support file locking, skipping contended background refreshes/migrations, and keeping lock/cleanup best-effort when disabling or switching to a package install), verify the full staged tree on reuse, and remove only real unused version/temp directories and any unused `CodeNomad/bin/codenomad-rs` file when neither any configuration folder's server unit nor a running server uses them.
- **Standalone server**: the entry starts the selected OpenCode command with `serve --service` and is refreshed after executable selection or a successful update.

| System | Desktop server entry | OpenCode entry |
| --- | --- | --- |
| Windows (`login_start_windows.rs`) | `CodeNomad-Server-Login` task, launcher in `%LOCALAPPDATA%\CodeNomadServerLogin` | `CodeNomad-OpenCode-Login` task, launcher in `%LOCALAPPDATA%\CodeNomadOpenCodeLogin` |
| macOS (`login_start_posix.rs`) | `org.codenomad.server-login.plist` in `~/Library/LaunchAgents` | `org.codenomad.opencode-login.plist` in the same folder |
| Linux (`login_start_posix.rs`) | `codenomad-server-login.service` in `~/.config/systemd/user` | `codenomad-opencode-login.service` in the same folder |

A desktop server belongs to its configuration folder, and so does its entry (`login_start_folder.rs`): Settings show and change the entry of the server they talk to, so profiles on the same configuration see the same state. The default folder uses these names. Another folder (`CLI_CONFIG`) appends the first 16 hex digits of the SHA-256 of its canonical path, case-folded on Windows: task `CodeNomad-Server-Login-<hash>` with launcher `server-login-launcher-<hash>.exe`, agent `org.codenomad.server-login.<hash>`, unit `codenomad-server-login-<hash>.service`. The entry hands the started server `CLI_CONFIG` when it is needed, and the writer's `CODENOMAD_UPDATE_CHANNEL` and `CODENOMAD_PROFILE_CONFIG_IDENTITY`, which select its Desktop Voice choices (launcher `--env`, `Environment=`, `EnvironmentVariables`); never add a secret to them. They stay out of the OpenCode daemon's environment, WSL included. Deleting a profile runs `codenomad-rs --remove-login-entry <folder>` for its server data folder; the Windows uninstaller removes the server tasks that start a program in its install folder, with their launchers; another installation's entry, or a task that cannot be read, is left alone. A setup or uninstaller that has to terminate a server first ends the server login launcher that is its parent.

- **Windows**: the current user's least-privilege task runs a hidden launcher, compiled and embedded by the server build (`packages/server-rs/build.rs`). The launcher supervises the desktop server: it restarts it after a failure with a growing delay, stops after five quick crashes and ends when the server exits cleanly. A native OpenCode selection, including a wrapper, must resolve to an absolute, existing `.exe`; an unresolved `.cmd` or `.ps1` returns HTTP 422 `login-start-unsupported-binary`. The OpenCode task records the command and arguments, or `wsl.exe --distribution … --exec …` for an explicit WSL binary. The task's exact description marks ownership.
- **macOS**: the agent specifies `RunAtLoad` and `KeepAlive` for crashes. Changes take effect at login.
- **Linux**: the unit is enabled for `default.target` with `Restart=on-abnormal`, `RestartPreventExitStatus=SIGKILL`, `StartLimitIntervalSec=120s` and `StartLimitBurst=5`, so a repeatedly failing entry stops retrying after five failures within two minutes and waits in systemd's `failed` state. The user manager must be available; WSL is excluded. Enable and disable leave the current process untouched. Installing or removing an entry clears a remembered failure; at desktop boot the background login-start refresh clears the server unit's failure state under its lock without starting anything, and the acquisition before a lazy spawn revives a failed OpenCode entry — a standalone server only, when the unit's single `ExecStart=` line names the executable acquisition would run, when the unit's `Environment=` covers what the profile sets beyond the session and its pinned variables agree with what acquisition would set (a unit with an environment line in any other form, such as `EnvironmentFile=`, an unquoted assignment or a lone `%` in a pinned value, is never revived), serialized with the login-start routes and declined while they hold their lock, at most once per process and within a bounded share of the deadline (the lazy spawn keeps time to start a daemon of its own), abandoned before anything starts when the acquisition is superseded or the binary switched — and adopts the daemon systemd started. A unit left `activating` by a pending auto-restart settles before that decision.

Besides that context, the POSIX artifact carries only the backend's `PATH`. Profile environment overrides (`server.environmentVariables`) stay out of the login-start artifacts on both Windows and POSIX. Keep the executable's selected stable path and preserve foreign artifacts.

### Checking Launch at startup after a disconnect

The switch starts at `off`. Turn it on and reconnect while the POST is
pending. In the [reconnect fixture](../packages/rune-app/src/settings/opencode/login_start/tests.rs),
the late response says `on`, but the client still shows `off`.
[`poll_target`](../packages/rune-app/src/settings/opencode/login_start.rs)
waits for the write to finish, then sends a fresh GET. Its `on` response
confirms the change. The client sends the POST only once.

Check which request failed before retrying:

- **POST returned 200.** The [client](../crates/codenomad-client/src/settings/opencode_actions.rs)
  checks that the returned state matches the requested value. After an
  uncertain write and a failed readback, the switch stays disabled until
  a successful read.
- **POST returned 422.** In the same fixture, the connection drops during
  the read after `login-start-unsupported-binary`. The card keeps the
  refusal and clears its busy state. Reconnecting reads `off` and clears
  the error.
- **A saved server returned 401.** In the [Buildbox fixture](../packages/rune-app/src/settings/opencode/remote_recovery_tests/post_admission_auth.rs),
  `login-start-human-required` leaves the server connected and the error
  on the card. With `auth`, the server becomes unauthorized. **Try again**
  obtains a new [relay proof](REMOTE_RELAY.md#saved-profile-relay)
  before refreshing status.

## Validation and release gates

- Server admission/lifecycle and installation: `packages/server-rs/src/opencode/daemon_tests.rs`, `service_tests.rs`, `install/tests.rs`, and the tests in the login-start and logs modules.
- [Native runtime fixtures](NATIVE_FIXTURES.md#opencode-runtime) cover installation, legacy replacement, live upgrade, explicit reload and relay lifecycle. Explicit reload in an isolated fixture uses its attested OpenCode connection. [Native login-start fixtures](NATIVE_FIXTURES.md#login-start) cover Windows, WSL and systemd.
- Rune controls: `packages/rune-app/src/settings/preferences/tests/opencode.rs` and `packages/rune-app/src/settings/opencode/remote_tests.rs`.

## Agent conventions

- Keep the required, recommended and unverified versions distinct. Each refusal needs an actual consumed contract; inspect authenticated daemon identity and capability before granting authority.
- Keep install, start/reconnect, restart and reload distinct. Confirm legacy replacement explicitly, and reconcile uncertain mutations from fresh status. Never replay a session input from setup or settings maintenance.
