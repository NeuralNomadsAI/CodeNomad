# OpenCode runtime setup and admission

Minimum and recommendation: `packages/server/src/opencode/runtime-support.ts`;
pins: the server, UI and pruning `package.json`; rationale and qualification:
[OPENCODE_COMPATIBILITY.md](OPENCODE_COMPATIBILITY.md). Source changes
never upgrade or restart a user's service.

## Admission

- `0.0.0-beta-*` labels and versions below the minimum are refused with HTTP 426
  and a concrete reason (`runtime-support.ts`). Unlisted, future-major, custom
  and prerelease labels are unverified and admitted after authenticated bounded
  API recognition.
- Admission uses authenticated daemon metadata, never the selected discovery
  CLI's version, and precedes functional requests and plugin provisioning;
  replacement daemons are rechecked even at the same URL. Client/plugin pins
  are separate from admission.
- Recognition checks canonical session/permission/Form/inbox shapes and the
  required `PUT /api/session/{sessionID}/environment`; missing APIs are reported
  separately from an untested version. Optional configuration reload follows
  its own route presence. Never probe support with a write.

Scheduled Missions additionally require the consumed Automation contract and an enabled
effective native `automations` setting in the acquired Location. Play/Resume
prepare activation automatically, refusing on every discovered explicit
OFF and native environment OFF. An enabled Location receives a ready proof;
no configuration is written. The setting read and the activation check
are described in [Missions](MISSIONS.md) and
[native contracts](MISSIONS_NATIVE_CONTRACTS.md).
Missing APIs, explicit OFF, failed activation or missing exact
calendar registration keep the schedule paused or in an explained error state.
Play of a Mission without launch criteria follows its own admission path.

## Setup and recovery

### Global log snapshots

`GET /api/opencode/logs` resolves the configured OpenCode executable server-side,
runs its read-only `debug paths log` command, and reads the fixed `opencode.log`
file on that execution host. WSL paths use the existing native-to-host translator.
The route accepts no path or executable selectors, returns `Cache-Control: no-store`,
and fences an executable change while reading. A snapshot contains at most the
last 128 KiB, aligned after the first partial line, with an explicit truncation
flag. Missing files and discovery/read failures return fixed error codes.

Settings → OpenCode opens the snapshot on demand in the common floating output
window; Refresh requests a new snapshot. Logs may contain private data. Native
`experimental.session.stats` provides aggregates and `experimental.session.log`
provides durable session events; diagnostic log-file access uses the selected
CLI's documented global log directory.

### Setup surfaces

Startup recovery and Preferences share `OpenCodeSetupPanel` and its store, but
missing installations, known incompatibility and optional updates expose
different actions; installed/running/minimum/recommended versions and
incompatibility reasons appear with retry and executable selection. Dismissal
leaves a recovery entry; optional updates never force the dialog. Connection
changes, foreground entry and unsupported proxy responses refresh state; stale
responses cannot overwrite a changed executable or completed action. Only a
pending folder open may resume; prompts are never replayed.
Local workspace inventory and local SSE drive local readiness. Automatic local
recovery follows the selected/restoring backend: remote selection releases its
automatic dialog; explicit local opening or maintenance retains ownership.
When multi-backend is enabled with saved remote servers, Settings → OpenCode
offers a **Server** selector (defaulting to the local host without probing
remote servers) that scopes `OpenCodeSetupPanel` and `OpenCodeLoginStartCard`
to the selected backend via `backendRegistry.ensure()` and an isolated
`createOpenCodeSetupController()`. Executable selection, log level and global
OpenCode logs remain local-only.

Automatic selection follows PATH order (`opencode2`, then `opencode` within
each directory), then the conventional user npm installation. An explicit
supported executable keeps priority. Setup and binary validation share one
discovery. The selector labels this source “automatic”; **Choose another binary…**
reveals path entry and browsing.
Recovery puts diagnosis and installation before executable selection.
Discovery reads each npm package's published `bin` map and real launcher target,
choosing `opencode` when `opencode2` is only a `bin/*.cjs` alias.
Discovery preserves terminal PATH/PATHEXT ordering even when a standalone
executable shares the npm command directory; such an executable remains
user-managed. On POSIX, only the prefix's actual `bin` directory counts as an
npm command directory. A standalone executable replacing a POSIX npm symlink is
selected in PATH order and remains user-managed; only an actual symlink to
the package's `.cjs` alias is skipped in favor of the working `opencode`
command. On Windows, that alias is skipped only when the npm `.cmd` script
positively invokes the package's `.cjs` target; a customized `.cmd` wrapper
keeps PATH priority and the automatic npm updater never overwrites it.

The Rust installer in `packages/server-rs/src/opencode/install/` downloads the published
`@opencode/cli` package and its platform package. It verifies registry integrity,
probes the staged executable, and installs the manifest and terminal commands using
the global npm layout. Existing writable npm installations on PATH are reused
after verifying their manifest and launcher identity; standalone/curl, Homebrew
and custom installations remain user-managed. The fallback user prefix is
`%APPDATA%/npm` on Windows and `~/.local` on POSIX, or an explicit absolute
`NPM_CONFIG_PREFIX`. Windows PATH registration preserves
the HKCU Path value's type and unexpanded variables and broadcasts the environment
change. Bash, zsh, sh and fish profiles receive idempotent entries. The backend
finds a fresh installation through the fallback prefix until its process PATH
includes the command directory. Remote installation and PATH changes apply
on the server host.

PATH registration failure leaves the installed package discoverable; retry repairs
PATH without reinstalling or downgrading a newer shared version. Native data under
`~/.local/share/opencode` belongs to OpenCode.

### Older OpenCode installations

OpenCode 1.x (`opencode-ai`) and 2.x (`@opencode/cli`) both declare an `opencode`
bin. The panel offers
"Replace OpenCode 1.x with OpenCode 2", also when 1.x cannot run (e.g. a
placeholder left by a skipped postinstall); confirmation sends the shown command
path and package version, the server refuses a mismatch under the prefix lock,
the Rust installer removes the verified `opencode-ai` package and its shims, then
installs and verifies `@opencode/cli`.

The Windows running-image preflight covers every native file of the package:
`bin/` and the nested `node_modules/opencode-<os>-<arch>[-variant]/bin/`. 1.0.0-1.15.0
declare a Node launcher bin (`bin/opencode`) that runs the nested platform
package's executable (or a `bin/.opencode` copy); 1.15.1+ declare `bin/opencode.exe`,
which postinstall links or copies from the nested package. An in-use image
returns `installation_in_use` before removal. An incomplete removal reports
`legacy_partially_removed`. A failure after complete removal is reported as
`legacy_removed_install_failed`; the next attempt is an ordinary installation,
never an automatic replay. CodeNomad leaves the data directory untouched: the
OpenCode 2 server imports 1.x sessions from the same `opencode.db` at startup
(upstream `V1Migration`).

For a foreign installation below the minimum or unusable, resolution prefers
the verified side-by-side npm installation (`installationSource: "managed"`);
the UI says the terminal `opencode` may still start the older version. The user
npm prefix cannot take that installation when a non-npm command already holds
OpenCode's name in its bin directory (on macOS/Linux the prefix is `~/.local`,
so a `~/.local/bin/opencode` link to a curl installation qualifies, and npm
would refuse to link over it) or when the prefix is not writable. The plan then
reports `foreignInstallation.blocked` (`occupied` with that command, or
`unwritable` with the prefix), installation is not offered, and the panel says
how to clear the obstacle before an explicit Check. winget
portable packages are identified from default locations only:
`%LOCALAPPDATA%\Microsoft\WinGet\Links` or `%ProgramFiles%\WinGet\Links`
(symlink, or hardlink/copy fallback), or a target under a default `WinGet\Packages`
root. The package ID (for example `SST.opencode`) is shown with an optional manual
`winget uninstall` hint only when the resolved
`<PackageIdentifier>_Microsoft.Winget.Source_8wekyb3d8bbwe` directory proves it.

`opencode-update/foreign-probe.ts` results (5 s deadline) are cached by the
command's file identity (path, mtime and size, plus the executable an npm-style shim launches); any change
reads as unknown until reprobed. A timeout is cached as unknown for 60 s, so a
hanging wrapper reruns at most once a minute while a slow first run (for example
an antivirus scan) is retried later. At most one probe of a command runs at a
time; concurrent readers, including an explicit recheck, join it. The setup
panel's Check action sends `recheck=1`, which forces a fresh probe even within
that delay; automatic reads never do. Synchronous resolution (workspace launch,
binary validation) only reads the cache and starts a background probe on a miss or an expired unknown; status reads and
installation await the bounded probe first, and the backend warms it at startup.

An exclusive `.codenomad-opencode-install.lock` in the npm prefix serializes
CodeNomad backends; the version is re-probed under that lock. A competing backend
gets a retryable conflict. A lock left after a crash is never stolen through
time/PID heuristics. The server error gives the lock path; remove it only after
confirming the installer has exited. Version changes in an admitted published
installation swap complete package directories and retain the previous package
for rollback. A running daemon retains its executable image. Same-version repair
checks the image for write access before republishing missing commands.

The [native runtime fixtures](NATIVE_FIXTURES.md#opencode-runtime) exercise package
installation, repair, consent, live upgrade and explicit reload. The legacy package
seed defaults to 1.18.10 (`CODENOMAD_FIXTURE_LEGACY_VERSION`).

Explicit custom binaries stay selected. WSL and custom installations receive
execution-host instructions.

Installation and service activation are separate. A technically incompatible running daemon requires
the explicit **Restart shared service** action, whose copy explains interruption
of other clients' active work. Activation uses official `service stop` and the
existing native-parent `service start` bridge, authenticates the daemon, validates
its contract and replaces local authority. Ordinary backend shutdown never stops
OpenCode. Unknown version labels/newer daemons cannot be downgraded by this action.
For an admitted but older daemon, `restart_available` keeps activation optional:
non-disruptive reconnect updates backend executable ownership so opening additional
workspaces remains possible while restart is deferred. Executable selection and
workspace execution-host eligibility are rechecked before service mutation.

Troubleshooting's **Restart OpenCode service** may replace an authenticated same-version daemon;
unknown versions stay fail-closed. It is disabled without restart authority or
after a failed fresh status check, shares the host/WSL path and serialization
with update activation, confirms the all-client interruption, fences a changed
executable or unmounted view and never resumes a pending workspace-open callback.
Opening settings, checking status, reconnecting and reloading never restart
implicitly; both actions keep session history.

Both restart controls remain actionable during passive status refreshes, including
window focus. They exclude concurrent mutations and pending confirmations, retain
failed-check and executable-selection fences, and use the setup action's fresh
pre-mutation status read before dispatching the explicit restart.

The setup card offers explicit **Reload OpenCode configuration** recovery for a
local OpenCode daemon. The shared setup panel
confirms it before dispatch from Settings or startup recovery. Its dialog names every
effect (all loaded locations rebuilt, pending permissions/Forms cancelled,
terminals/background commands closed for all clients), warns that active work can
be interrupted and never presents it as a
process restart or memory reclamation. Conflicting service actions are refused
while an explicit action runs.

## Start OpenCode at login

`packages/server-rs/src/opencode/login_start.rs` backs Settings → OpenCode **Launch at startup** (started at login):
a voluntary preference, off by default, whose only state is one OS artifact per account.
Missions never read or change it. `GET|POST /api/opencode/login-start`
returns `{ state: "on" | "off" | "unavailable" }` and accepts `{ enabled }`;
POST requires a live human session.
Failures cross the boundary only as `login-start-unavailable` (503),
`login-start-unsupported-binary` (422) and `login-start-failed` (500). The server
runs reads and changes one at a time; mutations only
write or remove the artifact. OpenCode then runs on its own: on Windows a crashed OpenCode
stays stopped until the next login.

The artifact starts exactly `opencode serve --service` for the selected executable
(`resolveLoginStartLaunch`). Windows takes the native image `buildSpawnSpec` launches, or
`%SystemRoot%\System32\wsl.exe --distribution … --exec <binary> serve --service` for a WSL
UNC selection (a distribution root alone is refused); command wrappers (`.cmd`, `.ps1`) are
`unsupported-binary`. POSIX takes the absolute executable. Both validate the link target but
keep the selected path, so a package manager's stable link survives its versioned upgrades.
The Windows task inherits the session environment. launchd and the systemd user manager supply
a minimal one, so the plist (`EnvironmentVariables`) and the unit (`Environment=`) carry the
server's `PATH` as it is at the last ON or refresh, and nothing else
(`loginStartEnvironment`). Profile overrides are never persisted in the artifact. Explicit
executable changes (both Settings patch routes) and verified installations
(`opencode/install/mod.rs`) call `refresh()`, which rewrites an installed artifact; its
failure never refuses the save or the update and leaves the artifact starting the previous
executable.

- **Windows** (`opencode-login-start-windows.ts`): one root-folder task
  `CodeNomad-OpenCode-Login` with the description marker `CodeNomad: start OpenCode at login`,
  registered from XML through Windows PowerShell's ScheduledTasks module (hidden process,
  process-scoped `-ExecutionPolicy Bypass`, system module path). A single `LogonTrigger` and an
  `InteractiveToken`/`LeastPrivilege` principal for the current SID: no password, no
  elevation; `IgnoreNew`, no time limit, normal priority. The action runs a stable copy of the
  GUI-subsystem `opencode-login-launcher.exe` under `%LOCALAPPDATA%\CodeNomadOpenCodeLogin`,
  which starts the program with `CreateNoWindow` and exits: no console appears and the task
  instance ends while OpenCode keeps running. A same-named task with another description is
  foreign and never replaced or removed. OFF unregisters the owned task and deletes the
  launcher copy.
- **macOS** (`opencode-login-start-posix.ts`): `~/Library/LaunchAgents/org.codenomad.opencode-login.plist`
  with `RunAtLoad` and `KeepAlive { Crashed = true }`: launchd relaunches it after a crash
  while an explicit `opencode service stop` keeps it stopped. ON writes and OFF deletes the
  plist without `launchctl`, so it applies at the next login and a running OpenCode is untouched.
- **Linux**: `~/.config/systemd/user/codenomad-opencode-login.service` with
  `WantedBy=default.target`, `Restart=on-abnormal` and `RestartPreventExitStatus=SIGKILL`:
  systemd relaunches it after a crash signal (SIGSEGV, SIGABRT…) but never after an exit code
  or SIGKILL: an explicit `opencode service stop` (exit 130), a start failing with a code and a
  forced kill stay stopped. It is enabled with `systemctl --user enable`
  (never `--now`) and removed with `disable`, its link and file. Lingering stays as the user
  set it. A server running inside WSL, or a host without `/usr/bin/systemctl`, reports
  `unavailable`.

`cargo build --manifest-path packages/server-rs/Cargo.toml` compiles and embeds the
Windows GUI launcher in the server binary. Enabling login-start publishes the
embedded launcher to its stable per-user path.

#### Native login-start qualification

Run only in a disposable VM, as a fresh `cn-native-fixture` account (an optional
`-<suffix>` is allowed), with the account name in `~/.codenomad-login-fixture`.
Build `codenomad-rs` and the fixture launcher as described in
[Native fixtures](NATIVE_FIXTURES.md#rust-server-fixtures). The scripts use the
account's real scheduler and a private service port. Start with an absent task/unit
and a stopped service:

```sh
npm run test:native:login-start-windows -- <absolute-cli>
npm run test:native:login-start-windows -- --wsl CodeNomad-Native-Fixture <absolute-linux-cli>
npm run test:native:login-start-linux -- install <absolute-cli>
npm run test:native:login-start-linux -- run <absolute-cli>
```

On Windows, run from the disposable account's interactive session. For WSL,
prepare the dedicated stopped distro with the same marked default user and the
native CLI under that user's home. On Linux, disable linger before the test and
end the account's last login session between `install` and `run`. If interrupted
between phases, use `cleanup` in place of `run` to remove the test unit.

## Stored-history migration

`scripts/test-opencode-history-migration.mjs OLD_CLI TARGET_CLI` seeds synthetic
older storage (location identities, forks, long histories with
reasoning/tool/compaction checkpoints, a moved worktree session, pending inbox,
provider configuration and a synthetic credential, pending Forms), copies its
DB/WAL and lets the target migrate it, retaining seeds, CLI hashes and logs in a
fresh fixture; it never touches the shared service or rewrites native tables. CI
seeds from 2.0.3, beta-19271 and 2.0.32. The target maps stored `workspaceID`
values to the local directory scope, keeping session IDs and content, and
CodeNomad uses that scope as is. Pending Forms end with a native restart, and
migration drops them the same way. Assertions compare old connection fields
fully and never discard unknown fields or relax history checks.

## Compatibility seams

- Authentication, cancellation, origin and connection generations are
  regression-tested at the shared connection seam.
- Older discovery routes serve only to diagnose an outdated running daemon; they
  are probed only after `/api/info` (served by every admitted daemon) returns 404.
- Internal identity and directory authorization keep the location/context,
  import/cursor and pruning checks for older stored identities. Public workspace
  selectors (`workspaceID`, `x-opencode-workspace`) are rejected unconditionally;
  original cursor bytes and independent import-history ownership are preserved.
- Unrecognised contracts receive the `canonical_api` refusal;
  `legacyContractFixture` (`compatibility/contract-fixture.ts`) is a rejection
  input.
- Catalogs update through resource-specific events. `session.message.content.updated`
  is replay-only (never published live), so live invalidation ignores it.
- Pruning preview stays query-only, and the CodeNomad transcript invalidates and
  rereads after a prune: the plugin API has no `session.message`, and publication
  can race.
- Keep these older-identity authority checks; the synthetic migration seed alone
  never justifies removing them.

## Validation and release gates

Checks include server typechecks, server regressions, isolated bundled-Node installation, native
migration, native locations/worktrees, automation heartbeat/provisioning and
pruning acceptance.

### Reproduce host configuration acceptance

`npm run test:native:opencode-reload -- <absolute-private-cli>` checks late
plugin activation, lease heartbeat isolation and the effect of explicit reload
on a held provider call, a pending Form, a Shell and a PTY.

## Agent conventions

- OpenCode settings start with the OpenCode version card (runtime status, install/update and service actions directly inline), followed by the executable selection card, which has only the selector's own "OpenCode binary" heading and folds path entry/browsing under **Choose another binary…**. The runtime card shows the running version separately when different or unknown; version details shows the recommendation separately when different from the minimum. Version details and troubleshooting are collapsed disclosures at the bottom of the runtime panel; log levels remain the final settings card, with one label beside the selector and the logs action below. Troubleshooting always exposes an explicit, confirmed shared-service restart independently of updates; retain the inline activation shortcut after an update, and never downgrade a newer daemon through an older selected CLI. Configuration reload remains a separate process-preserving action. Share controls with the startup recovery dialog; never route settings through a separate management modal. The disclosures use the shared `.settings-disclosure` (`styles/components/settings-disclosure.css`).
- Startup restoration remembers only definite `426 opencode_update_required` workspace refusals for the recovery dialog's successful action or explicit Continue. Keep this window-owned continuation separate from the latest manually requested folder: run the manual open first, then resume only still-unbound saved tabs under their original selection/order/removal guards. Read-only status refresh and settings maintenance do not replay restoration; disposal cancels it. Never replay uncertain creations, generic errors or session mutations.
- Keep installed package swaps, same-version repair and Windows native-image preflight in `opencode/install/`. Recheck 1.x consent under the prefix lock against the manifest and shim target, and preflight all package images. Register terminal PATH only upon installation. Disclose incomplete removal and report installation failure after removal without replay. Foreign installations and the CodeNomad-private `~/.local/share/codenomad/opencode` tree remain untouched.
- OpenCode minimum requirements follow demonstrated technical dependencies. Keep required, recommended and unverified versions distinct in `opencode/admission.rs` and setup diagnostics. Verify authenticated daemon metadata and capabilities before client use or plugin provisioning. Keep service restart and configuration reload explicit; reload rebuilds Locations and cancels pending Forms and permissions.
- A selected CLI's `service status` can report `stopped` for a live older daemon. Preserve the bounded, read-only registration fallback in `workspaces/native-service-registration.ts` and authenticate that daemon's metadata before allowing start; `ensure()` repeats discovery. Native service lookup is separate from plugin-root discovery, which must still use the connected daemon's `config.get`. Never write service registration/configuration files from the backend.
