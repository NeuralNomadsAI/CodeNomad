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
  `fixture.requests` records synthetic provider requests.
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
- `quota(req, res)` answers loopback quota reads from the Rust backend. The Rust
  transport maps upstream provider hosts and paths to the fixture's HTTP server;
  any allowed redirect stays on that loopback origin. `loopbackProviders` points
  named model providers at the synthetic model endpoint while retaining settings
  loaded from the daemon's config files.
  `onNativeRequest(req, res, url)` observes or gates an already attested relay
  request. `restartServer()` renews the Rust backend and its subscriptions in the
  same profile while the private OpenCode process stays up. `routeTrace: true`
  enables diagnostic timing and synchronization lines through `serverStdout()`.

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
