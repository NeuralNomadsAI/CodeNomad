# Native fixtures

Most native product fixtures (`scripts/test-*-native.mjs`) run an isolated OpenCode daemon through
`withProductRuntime` in `scripts/native-product-fixture.mjs`; others, such as `test-session-pruning-native.mjs`,
start their own service with `fixtureEnvironment`. `withProductRuntime` provides a private home, profile, temp, XDG and npm tree,
an allowlisted environment (`fixtureEnvironment`) that every fixture-owned child also receives, and a loopback
synthetic provider.

Plugin-dependent native checks establish the named plugin's readiness in each newly
admitted Location (its active state, or its own status RPC) before their first RPC.

- Daemon package installs default to offline mode with a loopback registry on port 0. Package fixtures pass a
  loopback URL as the `registry` option (`npm_config_registry`). `scripts/fixtures/fake-npm-registry.mjs` serves
  packages published by a fixture and answers 404 for other names. `scripts/test-plugin-packages-native.mjs`
  serves its own versioned packages.

## Rust server fixtures

Fixture isolation protects the host from accidental access by our tests and launchers, including
inherited environment, host paths and normal operations such as cloning. The harness creates
the fixture inputs and trusts them; crafted profiles, port takeovers and forged proofs are outside
this guarantee.

`withCodenomadRs({ cli, ...options }, async fixture => { ... })` in
`scripts/codenomad-rs-native.mjs` starts private OpenCode and `codenomad-rs` processes
with a synthetic provider. Allocate the root with `createFixtureRoot` or `temporaryFixtureRoot`
before preparing a launch. The daemon launcher takes the root explicitly; it and Rust require its `.codenomad-fixture-root`
marker before writing anything. Ordinary Rune and Chromium test profile directories can use
`privateEnvironment` without a marker. Positional launch preparation builds an allowlisted child
environment. Rust validates private paths, PATH and the Git discovery ceiling, and refuses
inherited credentials and HTTP proxy variables. The fixture environment allowlist captured
after validation is applied immediately before subprocess launch.
Fixture subprocesses use the system shell and a private Git config with an empty credential
helper and system config disabled. Git discovery stops at the private root's parent. Git SSH
transports, forge CLIs and saved-server SSH previews are unavailable in fixtures. Daemons and
session shells only use Git's `file` transport. Fixture session sends pass the validated PATH
and private npm settings and admit only allowlisted test variables from profile overrides. OpenCode executable probes,
installation, and filesystem access to reported configuration and plugin paths stay inside the
fixture root. Fixture OpenCode selection skips PATH lookup. Login-start and CLI pairing are
unavailable under an injected daemon. Positional launches ignore `CLI_REMOTE_CONTROL`.
The optional fifth positional argument sets the private root when it differs from the workspace
root. `CNRS_FIXTURE_TOOL_DIRS` uses the platform's PATH-list syntax.
Resuming a saved Rune live profile adds the fixture marker under its lease after checking
the profile tree and its Rune ownership marker.
Positional launchers use the shared preparation to issue a private, one-use daemon challenge.
The server proves ownership through the fixture mock or PID-attested relay before sending credentials.
The fixture stops both processes and removes the private profile when the callback settles or
it receives SIGINT or SIGTERM. Shutdown gives preparation twelve seconds to settle before
discarding the profile and exiting.

- `fixture.root` holds the test's project folders; `openWorkspace(directory = root)`
  opens one through HTTP and returns the workspace record.
- `fixture.fetch(path, init)` returns an authenticated HTTP response.
  `subscribeEvents(onEvent)` opens the CodeNomad SSE stream, handles pings and
  returns an async unsubscribe function. Event callbacks run in order, independently of
  heartbeat replies. `fixture.client` is the direct OpenCode
  Promise client; its transport admits directory selectors only inside the fixture root.
   `fixture.requests` records synthetic model request bodies. `fixture.providerRequests`
   records the method and path of every request to the loopback provider.
  `fixture.signal` cancels waits and native requests when teardown starts. The callback and any
  in-flight event handlers get a bounded wait before the profile is discarded. Handler errors
  can fail the fixture during that wait even if the main callback succeeded. An empty guard
  file blocks late writes until that work settles or the process exits. Cleanup retries transient
  locks and reports any profile it cannot remove.
- `prepare({ root, configDirectory, signal, env })` can create files and return OpenCode
  config. The `registry`, `respond`, `flags`, `service` and `projectConfig`
  options go to `withProductRuntime`. Rust's OpenCode installer uses the same loopback `registry`
  and requires it for update checks. Use `plugins: true` for the default bundled set,
  or pass a comma-separated selection (also accepted via `CNRS_PROVISION_PLUGINS`).
  Build those assets first with `npm run build --workspace @codenomad/opencode-plugins`.
- `git: false` leaves the fixture root markerless; `noGit: true` gives both owned
  processes a private PATH containing the forge stubs and no Git. Fixture setup
  may still use the isolated Git environment supplied to `prepare`.
- `quota(req, res)` answers loopback quota reads from the Rust backend; without a
  handler the fixture returns 404. The Rust transport maps upstream provider hosts
  and paths to the fixture's HTTP server;
  any allowed redirect stays on that loopback origin. `loopbackProviders` points
  named model providers at the synthetic model endpoint while retaining settings
  loaded from the daemon's config files.
  `onNativeRequest(req, res, url)` observes or gates an already attested relay
  request. Keep each hold bounded and release it in teardown.
  Return an inspection callback `(status, body)` to observe a response of up to
  16 KiB before the backend can discard it.
  `beforeNativeEventChunk()` can hold delivery on that relay's native event stream.
  `restartServer()` renews the Rust backend and its subscriptions in the
  same profile while the private OpenCode process stays up. `routeTrace: true`
  enables diagnostic timing and synchronization lines through `serverStdout()`.
- `beforeServer({ client, root, signal })` establishes native baseline observations before
  the Rust backend starts. `fixture.git(directory, ...args)` runs Git with the private fixture environment.
  `fixture.stopServer()` joins Rust shutdown while the independent native client stays live.
  `fixture.serverOutput()` reads the redacted Rust output for failure diagnostics.

Use the checkout's Node version (`.node-version`) and Git on `PATH`.
Run `npm ci --ignore-scripts --no-audit --no-fund`, then build the server and,
on Windows and macOS, the owned-process launcher:

```sh
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
cargo +1.99.1 build --locked -p codenomad-host-process --bin codenomad-fixture-job
# Set CODENOMAD_NATIVE_CLI_ROOT to the absolute private npm prefix.
node scripts/test-session-goal-native.mjs <absolute-path-to-private-opencode-binary>
```

`RUNE_SERVER_EXE` and `CODENOMAD_FIXTURE_JOB_EXE` select absolute paths to binaries built from the checkout.
With `CARGO_TARGET_DIR` set, both debug binaries are read from that directory.
Otherwise the server uses `packages/server-rs/target/debug` and the launcher uses
`target/debug` at the checkout root. Install the OpenCode 2.4.5 platform package in
a private prefix and pass its native executable. For Windows x64:

```sh
npm install --prefix <private-prefix> --ignore-scripts @opencode/cli-windows-x64@2.4.5
```

Use `<private-prefix>/node_modules/@opencode/cli-windows-x64/bin/opencode.exe`.
Select the matching platform package on macOS and Linux, where the binary is
`bin/opencode`. The platform packages contain the executable directly and work
with npm 12's install-script policy. Pass the prefix through `cliInstallRoot`
or `CODENOMAD_NATIVE_CLI_ROOT`; the private npm prefix is separate from the user's home and
other per-user directories. A relative `cli` can select an executable
prepared inside the fixture itself. Native fixture daemons and the Rust backend inherit only
allowlisted system variables and use a PATH restricted to system and Git/Node tool directories.
Daemon launch takes an absolute executable, checks the host's system OpenCode config on Unix,
and accepts only a loopback npm registry. Private PATH stubs for `gh`, `glab` and `tea` refuse
execution and keep co-located tools available. A private PATH entry takes precedence over
OpenCode names found beside the system or developer tools. These executables live under the
fixture's temporary directory, which must allow execution and which the Rune live launcher
discards after each run. PATH entries must be free of the platform's PATH delimiter.

### Workspace and session fixtures

Run each workspace fixture separately with
`npm run test:native:<name> -- <absolute-path-to-private-opencode-binary>`.

| Area | Fixture names |
|---|---|
| Workspace and Git | `git-degraded`, `git-init`, `temporary-workspaces`, `worktree-management`, `worktree-families` |
| Usage and accounts | `service-usage`, `provider-usage`, `usage-settings`, `provider-account-selection` |
| Sessions | `session-goal`, `session-environment`, `session-permission-mode`, `permission-receipts`, `pruning-location-ready` |

Build the bundled plugin assets before running `pruning-location-ready`. Pass
`--part-rows` after the executable to check the split-part storage format.

Run `cargo +1.99.1 test --locked --manifest-path packages/server-rs/Cargo.toml git_fallback_`
alongside `test:native:git-degraded`. The Rust tests check warm display fallback
and strict ownership under Git's dubious-ownership refusal and a custom discovery
ceiling, plus filesystem-only linked-checkout identity with Git missing.

The native `test:native:session-environment` fixture reserves its private temp
paths. Run `cargo +1.99.1 test --locked --manifest-path packages/server-rs/Cargo.toml session_shell_dispatches_profile_temp_overrides`
to check that the production proxy forwards profile temp overrides on each
session's next shell send and restores inherited values when cleared.

### OpenCode runtime

Run each case separately. Pass the approved private executable as `<cli>`:

```sh
npm run test:native:opencode-install
npm run test:native:opencode-replacement -- <cli>
npm run test:native:opencode-upgrade
npm run test:native:opencode-reload -- <cli>
npm run test:native:opencode-location -- <cli>
npm run test:native:event-relay -- <cli>
```

The worktree and relay cases are also Cargo integration tests. Set
`CODENOMAD_NATIVE_CLI` to `<cli>` and run
`cargo +1.99.1 test --locked --manifest-path packages/server-rs/Cargo.toml --test real_opencode -- --ignored --test-threads=1`.

The install fixtures download published tarballs from the public npm registry,
verify their published SHA-512 digests and serve those bytes from a private loopback registry.
The installer CLI uses an empty tools directory on PATH for a fresh install,
then checks discovery with the installed command directory on PATH. The POSIX check
sources its private shell profile. The Windows check records the user PATH registration
request in the private fixture root and maps the actual installed executable for the repair preflight.
Replacement seeds the OpenCode 1.x package using npm with scripts disabled, then
runs its verified postinstall to select the platform image;
`CODENOMAD_FIXTURE_NPM_CLI` selects `npm-cli.js` if it is installed separately from Node.

The injected daemon supports explicit in-process configuration reload through its attested
connection. The upgrade fixture uses the normal CLI lifecycle with a private home and service
port, and attests each native client against its own daemon process. It covers the live package
swap and explicit restart from the admitted minimum and from OpenCode 2.0.15.

### Login-start

Run the login-start fixture from one disposable account at a time per machine.

Run only in a disposable VM, as a fresh `cn-native-fixture` account (an optional
`-<suffix>` is allowed), with the account name in `~/.codenomad-login-fixture`.
Start with an absent task/unit and absent or empty OpenCode config and state
directories. Linux records the planned unit and port before installation so
`cleanup` can recover an incomplete install.
Cleanup does not restore the disposable account's CodeNomad automation registry.

```sh
npm run test:native:login-start-windows -- <absolute-cli>
npm run test:native:login-start-windows -- --wsl CodeNomad-Native-Fixture <absolute-linux-cli>
npm run test:native:login-start-linux -- install <absolute-cli>
npm run test:native:login-start-linux -- run <absolute-cli>
```

On Windows, run from the disposable account's interactive session. For WSL,
start the dedicated distro with the same marked default user and the native CLI
under that user's home before running the fixture. The fixture checks the marker
through the running distro's share and leaves it running. To recover an interrupted
Windows run, put `--cleanup` before the same CLI arguments. The receipt is written
before configuring the port, and only one run can hold the account's lock.
Run `--cleanup` before using the disposable account for anything else.
On Linux, disable linger before the test and end the account's last login session
between `install` and `run`. If interrupted between phases, use `cleanup` in place
of `run` to remove the test unit and restore the service profile.
