# OpenCode runtime setup and admission

## Admission

The backend authenticates the running service before admitting its API or provisioning plugins. `packages/server-rs/src/opencode/daemon.rs` uses the selected host CLI's `service status`, `service get password` and `/api/info`. It requires a loopback HTTP(S) origin and normalizes `0.0.0.0` to `127.0.0.1`. Credentialed discovery bypasses proxies and refuses redirects. A stopped status can fall back to bounded, read-only registration/configuration discovery before any start. An authenticated registration must match the reported PID; a refused connection can establish a stale registration, whereas authentication or transport uncertainty blocks a start.

On HTTP 404 the authenticated metadata read falls back from `/api/info` to `/api/status`, then to `/api/health`. A valid reply supplies the endpoint's version and PID. `packages/server-rs/src/opencode/mod.rs` compares URL, password, version and PID: when discovery finds a replacement, it retires the captured connection and qualifies the new endpoint even at the same URL. OpenCode owns its service files and database.

`packages/server-rs/src/opencode/admission.rs` rejects numeric release versions below **2.4.2** with or without build metadata (for example `2.4.1+build`) and numbered `0.0.0-beta-*` builds before schema recognition (`426`, `opencode_update_required`). The exact minimum uses the known contract. Remaining labels go through authenticated, read-only recognition of `/openapi.json`: session, permission, Form and inbox shapes; the session environment PUT; and assistant and compaction replay fields. Recognition also records optional configuration-reload and on-demand automation capabilities. See [qualification policy](OPENCODE_COMPATIBILITY.md#qualification-policy) for the plugin pins and required behaviours.

Saving a programmed Mission routes calendar creation and edits through the workspace-fenced `codenomad.missions` RPC (`packages/server-rs/src/missions/v2_compat/calendars.rs`, `packages/server-rs/src/missions/v3_rpc.rs`) to the bundled Missions plugin (`packages/opencode-plugins/src/missions-v3/schedule-sync.ts`), which lists and registers session-bound native Automations on the Mission's coordinator session via `ctx.experimental.automation`. See [Missions recurring](MISSIONS_RECURRING.md) and [native contracts](MISSIONS_NATIVE_CONTRACTS.md).

## Opening a workspace

Opening a folder in Rune ([`open_path`](../packages/rune-app/src/launcher/projects.rs)) sends `POST /api/workspaces` to [`workspaces::create`](../packages/server-rs/src/workspaces.rs), which calls [`Native::acquire`](../packages/server-rs/src/opencode/acquire.rs) with a 30-second [`daemon::TIMEOUT`](../packages/server-rs/src/opencode/daemon.rs) before checking `/api/location`.

### Acquire, verify and reuse

1. **Fresh reuse.** When `endpoint` was confirmed within [`RECHECK`](../packages/server-rs/src/opencode/mod.rs) (30 s), `Native::acquire` returns the shared `Arc<Endpoint>` directly, skipping CLI and HTTP probes.
2. **Stale recheck.** Past 30 s, `Native::acquire` returns the live endpoint immediately and starts or joins one detached `AcquireFlight` in the background. A failed or empty recheck keeps that endpoint active. A different daemon retires the old handle and qualifies the replacement.
3. **Cold start or invalidation.** With no validated endpoint, callers await one shared [`run_acquire`](../packages/server-rs/src/opencode/acquire.rs) flight within their deadline; cancelling one waiter leaves siblings intact. `run_acquire` calls [`Lifecycle::discover`](../packages/server-rs/src/opencode/daemon.rs). On `Ok(None)`, it validates the startup environment, re-runs `discover` once, and invokes `Lifecycle::start_with_env`, checking `generation` before spawn and attachment.
4. **Admission and transport reuse.** Every discovered or started daemon passes [`admission::inspect`](../packages/server-rs/src/opencode/admission.rs) before attachment and HTTP pool selection (`30 s` idle for `>= 2.6.4`, `2 s` otherwise in [`connection.rs`](../packages/server-rs/src/opencode/connection.rs)). Under [`handle_transport_error`](../packages/server-rs/src/opencode/connection.rs), a fresh connect error invalidates immediately. A reused-socket reset keeps the endpoint active and runs one pool-free [`verify_endpoint_live`](../packages/server-rs/src/opencode/daemon.rs) probe, retiring it on `(version, pid)` mismatch, failure or non-2xx reply.

### Unavailable versus incompatible

[`admission::Refusal`](../packages/server-rs/src/opencode/admission.rs) separates both outcomes:

- **Incompatible (`Refusal::Unsupported`):** A below-minimum release or failing `/openapi.json` schema returns HTTP `426` (`opencode_update_required`, `reason`) from [`workspaces::create`](../packages/server-rs/src/workspaces.rs) and the [workspace proxy](../packages/server-rs/src/opencode_proxy/request.rs). [`update::status`](../packages/server-rs/src/opencode/update.rs) reports `serviceState: "incompatible"` (or `"restart_required"` with a newer binary).
- **Unavailable (`Refusal::Failed`):** An acquisition failure such as a missing
  CLI, failed start or unreachable daemon returns HTTP `400` on workspace
  creation and HTTP `502` on the proxy.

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

## Setup and recovery

### Setup surfaces

Rune Settings → OpenCode (`packages/rune-app/src/settings/opencode.rs` and `packages/rune-app/src/settings/opencode/`) shows the on-demand installation and daemon diagnostic, version details and explicit service actions. It uses `GET /api/opencode/update` (`packages/server-rs/src/opencode/update.rs`), with `recheck=1` for an explicit recheck. Rune's saved-server OpenCode recovery and its target checks live in `packages/rune-app/src/settings/opencode/remote.rs`.

Automatic discovery normally uses the first PATH command (`opencode2` before `opencode` within each directory). The managed binary in the user prefix takes precedence over a recognized OpenCode 1.x npm launcher or a foreign PATH command whose probe returns a definite failure or a comparable below-minimum version. A timeout is an unknown result and leaves the foreign command first. Discovery identifies the managed fallback by its npm manifest, launcher target and binary presence without running it. A recognized incomplete Windows npm shim in the user prefix selects the expected user binary path for repair. With no PATH command, discovery uses an existing user-prefix binary or the `opencode2` default (`packages/server-rs/src/opencode/install/plan.rs`). A saved custom command keeps precedence. The private CodeNomad OpenCode tree under `~/.local/share/codenomad/opencode` is excluded from automatic discovery, executable validation, saved custom selections and normal launches.

On Windows, the launcher checks a selected `.cmd` or `.bat` for a forwarding pattern and launches the referenced `.exe` directly if it exists (`packages/server-rs/src/opencode/launch.rs`). The installation planner separately verifies npm package ownership by checking the manifest's package and command declaration and matching the resolved target to the prefix's binary.

### When a version probe expires

The [installation planner](../packages/server-rs/src/opencode/install/plan.rs)
gives a foreign command five seconds to report its version. A timeout leaves
the command first on PATH. With the same executable identity, an ordinary
lookup can reuse that unknown result for 60 seconds. A forced probe skips
the cache.

The [version probe](../packages/server-rs/src/opencode/install/mod.rs) runs
the command in a [process group](../packages/server-rs/src/shared/process_group.rs)
so expiration also stops descendants of a launcher. On Windows the server
assigns the suspended launcher to a Job Object before resuming it.

In [`an_expired_probe_ends_its_whole_process_family`](../packages/server-rs/src/opencode/install/tests.rs),
check the two observations separately. First the fixture waits for both
members to run. On Windows each child holds its own marker file exclusively.
Only a sharing violation counts as a live member. The fixture then triggers
expiration and checks that both markers become readable. A missing member
at startup calls for checking launch and readiness first.

### Selecting and removing a local executable

A custom path can appear in the saved list while `server.opencodeBinary`
still reads `opencode2`. Start with the [executable picker](../packages/rune-app/src/settings/opencode/executable.rs).
For a new path, [`POST /api/storage/binaries/validate`](../packages/server-rs/src/opencode/update.rs)
checks `--version` and `service --help`. The picker accepts the result only
for the current selection and connection. Picking a saved path cancels a
pending custom submission.

[`select_opencode_binary`](../packages/rune-app/src/settings/preferences/server.rs)
can queue two writes. Check each response separately:

- `PATCH /api/storage/config/server` changes `server.opencodeBinary`.
- `PATCH /api/storage/state/ui` updates `ui.opencodeBinaries` in `state.yaml`.
  The client reads the list again before [moving the path to the front](../packages/rune-app/src/settings/preferences/document/choice.rs).
  In the [selection fixture](../packages/rune-app/src/settings/preferences/tests/opencode.rs),
  another window's `Team build` entry survives below `/custom/opencode2`.

In the same file, follow `Alpha`. The server patch returns 503 and a
fresh read still shows `opencode2`. State successfully saves `/a/opencode2`.
Removing that entry clears the failed selection. When the list read also
returns 503, **Retry** reads State again and sends just the removal.
Removing an active custom path also queues a server reset to `opencode2`.

#### What happens to open projects?

In the [server fixture](../packages/server-rs/src/opencode/service_tests.rs),
the first CLI finds PID 11. After the server saves a different CLI,
the next acquisition finds PID 22. Both daemons stay running.

The [settings route](../packages/server-rs/src/settings/routes.rs) starts
adoption in a separate task after committing the change. Even if the
caller disconnects, [`adopt_configured_binary`](../packages/server-rs/src/opencode/connection.rs)
serializes updates and reads the latest selection under the lock.
A changed executable invalidates the previous connection and pending
discovery. Check `binaryId` and `binaryLabel` on the existing workspace in
[`GET /api/workspaces`](../packages/server-rs/src/opencode/service_regression_tests.rs).
A pinned backend keeps its configured executable.

On the client, [changing to `/alt/opencode2`](../packages/rune-app/src/settings/opencode/tests.rs)
while a service request is pending clears the queued restart and stale
feedback. [Settings polling](../packages/rune-app/src/settings/opencode/poll.rs)
requests fresh status. The previous request's 502 stays out of the new
selection's status.

### Installation and updates

`POST /api/opencode/update` is an explicit install/update on the selected backend's host. In-app installation requires the default host command selection and a writable npm installation plan; custom binaries and WSL selections are ineligible (`packages/server-rs/src/opencode/update.rs`, `packages/server-rs/src/opencode/install/mod.rs`). The Rust installer selects the registry from `@opencode:registry` or defaults to `https://registry.npmjs.org/`. It verifies registry SHA-512 integrity and extracts only the required manifest and executable into an npm-compatible layout. It probes the staged platform binary, swaps packages under `.codenomad-opencode-install.lock` and keeps the previous package for rollback. It uses a verified writable npm prefix on PATH, or an absolute `NPM_CONFIG_PREFIX`, `%APPDATA%/npm` on Windows or `~/.local` on POSIX. It runs without a Node or npm process.

`packages/server-rs/src/opencode/install/layout.rs` publishes the verified commands. Windows updates the user PATH while retaining the registry value type and unexpanded variables. POSIX writes idempotent shell startup entries. A PATH-registration failure can be repaired through the same install operation. Standalone commands are `codenomad-rs opencode status`, `codenomad-rs opencode install [<version>]` and `codenomad-rs opencode rollback`.

The prefix lock is acquired by exclusive creation. A competing installer receives `installation_busy`; inspect the active installer before removing a crash residue. Installation rechecks the plan under the lock and keeps a newer verified version on ordinary install or repair. On Windows, when changing versions from a published npm layout whose executable reports an exact release of 2.0.15 or newer, the installer skips the executable writability preflight and stages and swaps the package itself. Rollback is explicit (`packages/server-rs/src/opencode/install/mod.rs`).

`install/plan.rs` verifies launcher identity before treating an existing command as managed. For a foreign command that runs, the fallback comparison recognizes exact numeric releases and numbered `0.0.0-beta-*` builds below the minimum. The numeric release check excludes build metadata (`packages/server-rs/src/opencode/install/package.rs`), so a foreign `2.4.1+build` on PATH keeps precedence over the managed fallback even though daemon admission rejects that version. An occupied command name or unwritable user prefix blocks installation. Probe results follow file identity; a timeout remains unknown for 60 seconds and an explicit Check bypasses the cache. `install/mod.rs` confines probes to an owned process group.

#### The OpenCode update button appeared but the version stayed the same

Follow `/api/opencode/update` on the **server selected in OpenCode settings**.
For a saved server the host sees `/api/backends/{id}/api/opencode/update`.
Check `currentVersion` for the installed executable and `daemonVersion` for
the [running service](#shared-service-actions). The [button](../packages/rune-app/src/settings/opencode/view.rs)
requires a usable offer: check `canUpgrade`, the binary path and any
[status error](../crates/codenomad-client/src/settings/opencode_status.rs).
Trace the click by **who issued each GET**. Two ordinary status reads and
zero POSTs can occur even when the offer check stopped at `/api/meta`:

- The first GET supplied the button. On a failed check,
  [`Install::record`](../packages/rune-app/src/settings/opencode/install.rs)
  saves a diagnostic even when it has no status. When the open section
  consumes it, [`Status::read`](../packages/rune-app/src/settings/opencode/poll.rs)
  requests [display status](../packages/rune-app/src/settings/opencode/service.rs)
  again. This GET and the offer check's [status GET](../crates/codenomad-client/src/settings/opencode_status.rs)
  use the same URL without `recheck=1`.
- [Switching servers](../packages/rune-app/src/settings/opencode.rs) during
  the local metadata request cancels the check. [Returning to the local target](../packages/rune-app/src/settings/opencode/remote_recovery_tests/host_support_and_switching.rs)
  starts a new status read for that visit.

1. **The offer check stops at metadata.** After a click, [`opencode_offer`](../crates/codenomad-client/src/settings/opencode_actions.rs)
   checks the target before reading status again. A paired browser with
   `localRequest: false` needs a live server identity matching
   [`/api/meta`](../crates/codenomad-client/src/settings/info.rs), API contract
   1 and `opencode-admin`. A saved-server relay uses
   [server attestation](../crates/codenomad-client/src/catalog/meta.rs).
2. **Metadata passed but the write stopped.** Follow the status GET inside
   `opencode_offer`. Check that it succeeded and still offers an upgrade.
   Compare the [offer](../packages/rune-app/src/settings/opencode/install.rs)
   at the click with that response: binary path, installed and offered
   versions, shared or foreign installation and any legacy replacement.
   In the [preference tests](../packages/rune-app/src/settings/preferences/tests/opencode.rs),
   a different offered version updates the diagnostic and stops the write.
   With the section open, the display refresh can then be the third GET.
   Closing Preferences during the check or losing the connection after a
   matching response also prevents the POST.
3. **One POST, then `GET /api/opencode/update?recheck=1`.** The same tests drop the POST reply.
   The action reports failure, yet the fresh read finds the installed version.
   Check that read before another attempt. If the section stays open, it
   can follow the recheck with another ordinary display GET.
   For a [502 from a saved server](../packages/rune-app/src/settings/opencode/remote_recovery_tests/post_admission_relay.rs),
   `upgrade_failed` keeps the connection usable and permits the reread.
   A relay classified as unreachable needs a fresh connection proof first.

The [browser fixture](../packages/rune-app/fixtures/providers-web-fixture.mjs)
takes the Web bundle path and `--remote-opencode` or `--local-opencode`.
Both [cases](../packages/rune-app/fixtures/providers-web/checks-runtime-sections.mjs)
close Settings while the [simulated install](../packages/rune-app/fixtures/providers-web/server.mjs)
is pending. The recheck runs while Settings is closed. Reopening the section
adds one GET and shows the installed version. Both cases read the logs.

### Older OpenCode installations

`install/legacy.rs` identifies an `opencode-ai` npm launcher by package and command identity. Replacement requires explicit confirmation of the displayed path and version, checked again under the prefix lock. On Windows the installer checks package images for use before removal. Partial removal or failure to install after removal has its own diagnostic. Shared OpenCode data stays in OpenCode's storage.

### Shared service actions

`POST /api/opencode/service` (`packages/server-rs/src/opencode/service_action.rs`) performs start/reconnect, restart or reload. The start path reuses an existing service or starts a missing one, delegating to the native parent when available so the daemon can outlive the backend. Ordinary backend shutdown leaves OpenCode running.

When the running daemon is older than the selected executable, an admitted daemon reports `restart_available` and can stay in use. An older daemon found incompatible reports `restart_required` (`packages/server-rs/src/opencode/update.rs`).

Troubleshooting's **Restart OpenCode service** runs immediately on click and can replace a running daemon at the same version (`packages/rune-app/src/settings/opencode.rs`, `packages/server-rs/src/opencode/update.rs`). Both versions must be comparable and the selected version must be at least as new as the running one. Restart stops and replaces the shared daemon for every connected client (`packages/server-rs/src/opencode/service_action.rs`, `packages/server-rs/src/opencode/daemon.rs`). Identical concurrent actions join; conflicting actions are refused.

Reload is a separate, capability-checked native `POST /api/location/reload`. It rebuilds loaded Locations, cancels pending Forms and permissions, closes interactive PTY terminals and preserves session history. In OpenCode 2.4.5, background Shell commands owned by the persistent process daemon survive reload. Reload tears down Location-owned commands, including fallback spawns when that daemon is unavailable ([OpenCode `shell.ts` teardown](https://github.com/anomalyco/opencode/blob/v2.4.5/packages/core/src/shell.ts#L692-L721) and [spawn paths](https://github.com/anomalyco/opencode/blob/v2.4.5/packages/core/src/shell.ts#L947-L961)). Never use reload as an automatic watcher fallback or restart as part of a status check.

The Rust daemon lifecycle requires a host CLI and rejects WSL executables before invoking lifecycle commands (`packages/server-rs/src/opencode/daemon.rs`). Global log discovery also requires the host CLI. A standalone server can launch a selected WSL executable at login through the separate [Windows login-start adapter](#start-opencode-at-login).

#### Reload OpenCode configuration is missing

Start with the command's location. [Config Files → **Reload**](../packages/rune-app/src/settings/config_files/view.rs)
rereads one file and [asks before replacing a draft](../packages/rune-app/src/settings/config_files/tests.rs).
The shared service action lives under **OpenCode → Troubleshooting**.

The section, including the log viewer, opens on local HTTP, direct HTTPS and
the tunnel. The [remote catalog](../packages/server-rs/src/auth/remote/tests.rs)
admits the update, service, login-start and logs routes.

1. **The button is missing.** Check the selected
   server's `GET /api/opencode/update`. The [view](../packages/rune-app/src/settings/opencode/view.rs)
   offers **Reload OpenCode configuration** only with `canReload: true`.
   [Status discovery](../packages/server-rs/src/opencode/update.rs) requires
   both a [host lifecycle](../packages/server-rs/src/opencode/connection.rs)
   and reload support on the running daemon.
2. **The button is disabled.** Check for a failed status read, an offline
   target or a pending check, install or service action.
   [Dispatch](../packages/rune-app/src/settings/opencode/poll.rs) rechecks
   the selected connection before [sending `{"reload": true}`](../packages/rune-app/src/settings/opencode/service.rs).
   For a 502, follow [service discovery](#two-reloads-and-a-restart).

Use the [browser fixture](#the-opencode-update-button-appeared-but-the-version-stayed-the-same)
to compare section access. In the
[native inline test](../packages/rune-app/src/settings/web_tests/remote_and_sidecars.rs),
`localRequest: false` permits the status read and the log viewer. The [dispatch test](../packages/rune-app/src/settings/opencode/tests.rs)
exercises the button against a simulated service.

#### Two reloads and a restart

The [concurrent action fixture](../packages/server-rs/src/opencode/service_tests.rs)
holds the first reload open. A second reload for the same executable joins
it. A restart during that interval returns 502 `service_activation_failed`.
Both reload callers receive `ready` from a single native reload.

To diagnose a 502, check [`activate`](../packages/server-rs/src/opencode/service_action.rs)
before assuming the daemon received a request. After checking reload support,
the server discovers the service again. In the [replacement fixture](../packages/server-rs/src/opencode/service_regression_tests.rs)
the PID changes at the same URL. The reload count stays at zero. If the
service disappears, reload leaves it stopped. Restart validates the
startup environment before issuing the stop command.

### Finding the Config Files directory

In the [service fixtures](../packages/server-rs/src/opencode/service_tests.rs),
the same `GET /api/config-files/opencode-global-config/content` reads
`config/opencode.json` from PID 111's directory, then `next-config/opencode.json`
after PID 112 takes over. The CLI's start log stays empty.

1. [`attach_running`](../packages/server-rs/src/opencode/acquire.rs) reuses the
   current validated endpoint or discovers and checks a running daemon.
2. [`global_config_directory`](../packages/server-rs/src/opencode_wire/mod.rs)
   reads the first directory entry from the daemon's `GET /api/config`.
   A connection failure or HTTP 401/403 makes
   [`config_directory`](../packages/server-rs/src/settings/config_files.rs)
   invalidate that endpoint and try once more.
3. If the endpoint is retired and discovery reports a stopped service,
   listing, reading and saving return 503. The existing file stays intact.
   If the directory changes during a save, follow
   [the final destination check](architecture.md#saving-an-opencode-configuration-file).

### Global log snapshots

**OpenCode Log Level** sets `OPENCODE_LOG_LEVEL` in CodeNomad's daemon-start environment, taking precedence over the same key in profile overrides. OpenCode then overlays its [saved service environment](SESSION_ENVIRONMENT.md#scope) when spawning the daemon (`packages/server-rs/src/opencode/launch.rs`).

Opening the [log window](../packages/rune-app/src/settings/opencode/logs.rs)
or pressing **Refresh** requests `GET /api/opencode/logs`. The file may
contain private data. The host and its [paired devices](REMOTE_CONTROL.md#opencode-log-access)
can read it.
The response uses `Cache-Control: no-store`.

The [server](../packages/server-rs/src/opencode/logs.rs) runs `debug paths log`
with the selected host CLI and reads the regular file `opencode.log` in the
reported absolute directory. In `route_enforces_query_no_store_and_binary_change`,
the selection changes to `/other/opencode2` during discovery. After reading
the file, the server compares executable paths and returns 409
`logs_source_changed`. On the client, [Settings polling](../packages/rune-app/src/settings/opencode/poll.rs)
passes the selection to `poll_target`, which closes the log window and
drops the pending read when the binary or backend client ID changes.

For a truncated snapshot, compare the two tail tests in the server module.
The server reads up to the last 128 KiB. When the cut leaves several lines,
it skips through the first newline. If a single line fills the tail, even
with a final newline, it skips only leading UTF-8 continuation bytes.
The window also limits displayed text to 128 KiB and flags truncation at
either stage.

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
- **Linux**: the unit is enabled for `default.target` with `Restart=on-abnormal` and `RestartPreventExitStatus=SIGKILL`. The user manager must be available; WSL is excluded. Enable and disable leave the current process untouched.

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
  obtains a new [relay proof](REMOTE_CONTROL.md#saved-profile-relay)
  before refreshing status.

## Validation and release gates

- Server admission/lifecycle and installation: `packages/server-rs/src/opencode/daemon_tests.rs`, `service_tests.rs`, `install/tests.rs`, and the tests in the login-start and logs modules.
- [Native runtime fixtures](NATIVE_FIXTURES.md#opencode-runtime) cover installation, legacy replacement, live upgrade, explicit reload and relay lifecycle. Explicit reload in an isolated fixture uses its attested OpenCode connection. [Native login-start fixtures](NATIVE_FIXTURES.md#login-start) cover Windows, WSL and systemd.
- Rune controls: `packages/rune-app/src/settings/preferences/tests/opencode.rs` and `packages/rune-app/src/settings/opencode/remote_tests.rs`.
- Stored OpenCode history: `scripts/test-opencode-history-migration.mjs` copies a synthetic database and WAL into isolated fixture storage, verifies native migration and preserves the shared daemon. Follow the fixture's declared CLI arguments.

## Agent conventions

- Keep the required, recommended and unverified versions distinct. Each refusal needs an actual consumed contract; inspect authenticated daemon identity and capability before granting authority.
- Keep install, start/reconnect, restart and reload distinct. Confirm legacy replacement explicitly, and reconcile uncertain mutations from fresh status. Never replay a session input from setup or settings maintenance.
