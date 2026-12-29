# OpenCode setup and recovery

Part of [OPENCODE_RUNTIME_SETUP.md](OPENCODE_RUNTIME_SETUP.md).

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

`install/plan.rs` verifies launcher identity before treating an existing command as managed. For a foreign command that runs, the fallback comparison recognizes exact numeric releases and numbered `0.0.0-beta-*` builds below the minimum. The numeric release check excludes build metadata (`packages/server-rs/src/opencode/install/package.rs`), so a foreign `2.6.6+build` on PATH keeps precedence over the managed fallback even though daemon admission rejects that version. An occupied command name or unwritable user prefix blocks installation. Probe results follow file identity; a timeout remains unknown for 60 seconds and an explicit Check bypasses the cache. `install/mod.rs` confines probes to an owned process group.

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

The Rust daemon lifecycle requires a host CLI and rejects WSL executables before invoking lifecycle commands (`packages/server-rs/src/opencode/daemon.rs`). Global log discovery also requires the host CLI. A standalone server can launch a selected WSL executable at login through the separate [Windows login-start adapter](OPENCODE_RUNTIME_SETUP.md#start-opencode-at-login).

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
   [the final destination check](ARCHITECTURE_BOUNDARIES.md#saving-an-opencode-configuration-file).

### Global log snapshots

**OpenCode Log Level** sets `OPENCODE_LOG_LEVEL` in CodeNomad's daemon-start environment, taking precedence over the same key in profile overrides. OpenCode then overlays its [saved service environment](SESSION_ENVIRONMENT.md#scope) when spawning the daemon (`packages/server-rs/src/opencode/launch.rs`).

Opening the [log window](../packages/rune-app/src/settings/opencode/logs.rs)
or pressing **Refresh** requests `GET /api/opencode/logs`. The file may
contain private data. The host and its [paired devices](REMOTE_RELAY.md#opencode-log-access)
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
