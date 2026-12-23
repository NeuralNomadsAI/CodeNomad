# Native fixtures

Most native product fixtures (`scripts/test-*-native.mjs`) run an isolated OpenCode daemon through
`withProductRuntime` in `scripts/native-product-fixture.mjs`; others, such as `test-session-pruning-native.mjs`,
start their own service with `fixtureEnvironment`. `withProductRuntime` provides a private home, profile, temp, XDG and npm tree,
an allowlisted environment (`fixtureEnvironment`) that every fixture-owned child also receives, and enables only
its loopback synthetic model provider.

The pruning fixture initializes a Git checkout at its private root and a separate nested
history project. With `privateGitRoot: true`, each daemon launch verifies Git's worktree,
Git directory and common directory under the standard discovery ceiling before removing
`GIT_CEILING_DIRECTORIES` for that daemon: ranked search requires unmodified discovery.
Setup tools and other fixtures keep the ceiling at the private root's parent.

Plugin-dependent native checks establish the named plugin's readiness in each newly
admitted Location (its active state, or its own status RPC) before their first RPC.

- Daemon package installs default to offline mode with a loopback registry on port 0. Package fixtures pass a
  loopback URL as the `registry` option (`npm_config_registry`). `scripts/fixtures/fake-npm-registry.mjs` serves
  packages published by a fixture and answers 404 for other names.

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
On Windows, the direct OpenCode client and its HTTP relay share one `codenomad-fixture-job`
socket attestation process for the fixture's lifetime. Each new socket's owner and process
incarnation are checked before requests use it; keep-alive requests reuse the verified socket.
The fixture stops its processes and removes the private profile when the callback settles or
it receives SIGINT or SIGTERM. Shutdown gives preparation twelve seconds to settle before
discarding the profile and exiting.

- `fixture.root` holds the test's project folders; `openWorkspace(directory = root)`
  opens one through HTTP and returns the workspace record.
- `fixture.fetch(path, init)` returns an authenticated HTTP response.
  `subscribeEvents(onEvent)` opens the CodeNomad SSE stream, handles pings and
  returns an async unsubscribe function. Event callbacks run in order, independently of
  heartbeat replies. `fixture.client` is the direct OpenCode
  Promise client; its transport admits directory selectors only inside the fixture root.
  `fixture.requests` records synthetic model request bodies; `requestKind(body)` reads their
  optional request kind. `fixture.providerRequests` records the method and path of every
  request to the loopback provider.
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
  Build those assets first with `bun run --cwd packages/opencode-plugins build`.
  `fixturePluginAssets` selects assets prepared under the private fixture root.
  The synthetic `fixture` provider accepts additional models from
  `prepare`'s `providers.fixture.models`. `respond(request, kind, response)` can
  observe the private provider request headers and hold a turn until the response
  closes. The provider accepts at most 2 MiB per request body.
  `missions: true` enables the positional server's Mission reads and mutations.
  Use `fixture.fetch(path, { authenticated: false, ...init })` for cookie-free requests
  to the same attested server.
  `observeNativeRequest(method, pathname, search)` observes attested Rust-to-daemon paths and query strings.
  `rejectNativeRequest(method, pathname)` can return true to refuse a request before
  forwarding it. `routeTrace: true` enables named Rust fixture
  traces; `fixture.countRouteTrace(label)` counts exact lines on the owned server's stdout.
  `nativeRequestTimeout(method, pathname)` can override the direct SDK transport's
  30-second deadline for a specific request, in milliseconds.
- `git: false` leaves the fixture root markerless; `noGit: true` gives both owned
  processes a private PATH containing the forge stubs and no Git. Fixture setup
  may still use the isolated Git environment supplied to `prepare`.
- `quota(req, res)` answers loopback quota reads from the Rust backend; without a
  handler the fixture returns 404. The Rust transport maps upstream provider hosts
  and paths to the fixture's HTTP server;
  any allowed redirect stays on that loopback origin. `loopbackProviders` admits
  named providers alongside the built-in synthetic provider and points their model
  requests at the loopback recorder while retaining settings from private config files.
- `onNativeRequest(req, res, url)` observes or gates an already attested relay
  request. Keep each hold bounded and release it in teardown.
  Return an inspection callback `(status, body)` to observe a response of up to
  16 KiB before the backend can discard it.
  `beforeNativeEventChunk()` can hold delivery on that relay's native event stream.
  `restartServer()` renews the Rust backend and its subscriptions in the
  same profile while the private OpenCode process stays up. `routeTrace: true`
  enables diagnostic timing and synchronization lines through `serverStdout()`.
- `catalog` selects a loopback integration release server for positional fixtures.
  Supply a deterministic server, such as `startCatalog` in `scripts/fixtures/fake-integration/product.mjs`.
  Without a loopback release server, the Rust release monitor stays offline and
  integration reads use the private catalog cache.
- `deferBackend: true` lets a test sample the daemon before Rust starts. `startBackend()` adds an
  authenticated Rust backend with an independent identity, data directory and daemon relay;
  `stop()` closes that backend's relay and process. `distinctBackendConfig: true` tests
  discovery against an already-running daemon with different configuration paths.
- `fetchNative` uses the
  same owned, location-bounded transport as the SDK. Native event streams follow the subscriber's
  abort signal; ordinary requests use a total deadline. `registerService()` publishes the attested
  daemon in the fixture's private service-registration directory for host discovery.
- `afterShutdown({ root })` inspects final logs after the owned processes stop and their complete
  stdout and stderr captures are flushed to private `.log` files. `outputFiles()` lists the
  harness-owned capture files during the run, before the private profile is removed.
- `beforeServer({ client, root, signal })` establishes native baseline observations before
  the Rust backend starts. `fixture.git(directory, ...args)` runs Git with the private fixture environment.
  `fixture.stopServer()` joins Rust shutdown while the independent native client stays live.
  `fixture.serverOutput()` reads the redacted Rust output for failure diagnostics.
- `missionsRead: true` enables the positional server's Missions reads. The fixture
  callback receives the owned Rust `pid` and its `serverClosed` promise.
  `httpConnections` can reserve additional attested connections for parallel
  read and heartbeat traffic.

Use the checkout's pinned OpenCode Bun (`.opencode-bun`) and Git on `PATH`.
Run `bun install --frozen-lockfile --ignore-scripts`, then build the server and,
on Windows and macOS, the owned-process launcher:

```sh
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
cargo +1.99.1 build --locked -p codenomad-host-process --bin codenomad-fixture-job
# Set CODENOMAD_NATIVE_CLI_ROOT to the absolute private npm prefix.
bun scripts/test-session-goal-native.mjs <absolute-path-to-private-opencode-binary>
```

`RUNE_SERVER_EXE` and `CODENOMAD_FIXTURE_JOB_EXE` select absolute paths to binaries built from the checkout.
With `CARGO_TARGET_DIR` set, both debug binaries are read from that directory.
Otherwise the server uses `packages/server-rs/target/debug` and the launcher uses
`target/debug` at the checkout root. Install the OpenCode 2.6.7 platform package in
a private prefix and pass its native executable. For Windows x64:

```sh
npm install --prefix <private-prefix> --ignore-scripts @opencode/cli-windows-x64@2.6.7
```

Use `<private-prefix>/node_modules/@opencode/cli-windows-x64/bin/opencode.exe`.
Select the matching platform package on macOS and Linux, where the binary is
`bin/opencode`. The platform packages contain the executable directly and work
with npm 12's install-script policy. Pass the prefix through `cliInstallRoot`
or `CODENOMAD_NATIVE_CLI_ROOT`; the private npm prefix is separate from the user's home and
other per-user directories. A relative `cli` can select an executable
prepared inside the fixture itself. Native fixture daemons and the Rust backend inherit only
allowlisted system variables and use a PATH restricted to system and Git/Node tool directories.
Daemon launch takes an absolute executable, checks the host's system OpenCode config,
and accepts only a loopback npm registry. Private PATH stubs for `gh`, `glab` and `tea` refuse
execution and keep co-located tools available. A private PATH entry takes precedence over
OpenCode names found beside the system or developer tools. These executables live under the
fixture's temporary directory, which must allow execution and which the Rune live launcher
discards after each run. PATH entries must be free of the platform's PATH delimiter.

### Missions

Run `bun run test:missions-v3-native <absolute-path-to-private-opencode-binary>`.
The [native probe](../scripts/test-missions-v3-native.mjs) loads the Mission plugin
from source in an isolated OpenCode service. It exercises migration of stored rules,
recursive creation and rollups, schedule and coordinator edits, revision conflicts,
cascading controls and deletion. For races involving a late reply, a lost receipt
or a suspended schedule, start with the [transition diagnostics](MISSIONS_NATIVE_CONTRACTS.md#critical-transition-diagnostics).

Run `bun run test:native:missions-engine <absolute-path-to-private-opencode-binary>` to
exercise the [server engine](../scripts/test-missions-engine-native.mjs) (`codenomad-rs`)
against an isolated OpenCode service while killing and restarting the server around turn deliveries. `test:native:missions-calendar` takes the same argument and exercises its calendars.

Run `bun run test:native:missions-switch <absolute-path-to-private-opencode-binary>` after building the plugin
assets to [move plugin Missions to the server](MISSIONS_ENGINE.md#taking-over-from-the-plugin) while killing it.

### Workspace and session fixtures

Run each workspace fixture separately with
`bun run test:native:<name> -- <absolute-path-to-private-opencode-binary>`.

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

### Plugins, integrations and settings

Run the cases serially: `bun run test:native:<case> -- <absolute-path-to-private-opencode-binary>`.
Build plugin assets for `plugin-packages` and `automation`. Set
`CODENOMAD_NATIVE_FIXTURE_PARENT` to an ancestor without project config outside your home
for `opencode-settings`, `subagent-nesting`, `automation` and `memory-tool`.

| Case | Coverage |
|---|---|
| `plugin-packages` | Registry check/update, source install/failure/removal, Git manifest version and full commit |
| `plugin-removal` | Exact source revision, active host binding, preserved metadata/files and call/log audit |
| `opencode-settings` | Web search, image generation and media storage, watcher reload and Global layering |
| `subagent-nesting` | Depth settings and project inheritance, real General families and completion delivery |
| `integrations-recognition` | Mixed inventory, catalog installation, raw RPC and Python discovery/host lifecycle |
| `integrations-host-install` | Real integration-kit install and WSL policy, RPC/request/event audit and private writes |
| `automation` | Provisioning against an existing daemon, model-visible tools, heartbeat and independent leases |
| `memory-tool` | Model CRUD, ten timed first-child context calls, bridge faults, committed response loss and leases |

`integrations-recognition` uses Python 3. On Windows, set `CODENOMAD_FIXTURE_PYTHON`
to its absolute executable path before running the fixture. On other platforms it defaults
to `/usr/bin/python3`. `integrations-host-install` takes a second absolute argument: the read-only checkout
containing the built `packages/integration-kit` package.

### OpenCode runtime

Run each case separately. Pass the approved private executable as `<cli>`:

```sh
bun run test:native:opencode-install
bun run test:native:opencode-replacement -- <cli>
bun run test:native:opencode-upgrade
bun run test:native:opencode-reload -- <cli>
bun run test:native:opencode-location -- <cli>
bun run test:native:event-relay -- <cli>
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

### Conversation scale

Build the bundled plugins (`bun run --cwd packages/opencode-plugins build`)
and the server in release mode (`cargo +1.99.1 build --release --locked --manifest-path
packages/server-rs/Cargo.toml`). Set `RUNE_SERVER_EXE` to that server binary and
leave the fixture-job launcher configured as above.

```sh
bun run --silent test:native:scale -- <cli> > scale.jsonl
bun run --silent test:native:scale -- <cli> --counts=2
bun run --silent test:native:scale -- <cli> --active-only
```

The default sweep starts 20, 50 and 100 root conversations in separate private
fixtures. Each sends three prompts to the loopback provider, delegates to one
native child and runs a short shell command; selected families move between two
registered worktrees. HTTP samples record the number of fake-provider requests
in flight at dispatch and group latency by endpoint and that count. History
reads report project-root and linked-worktree locations separately. Active
traversals have an independent sampling lane during provider activity, share a
45-second deadline and visit at most 16 pages; an incomplete page makes the
traversal incomplete. Session lists verify expected fixture roots across
continuations, including when a traversal reaches its page cap. At least one
complete active traversal must verify a still-busy root during provider
traffic. Worktree inventory and web search reads validate their response
shape. Every acknowledged family move is verified through native reads.

`--active-only` measures four warmed traversals in each of two held prompt waves,
with brokered worktree moves between waves. Each traversal compares the
expected and returned root IDs separately for stationary roots and movers.
Its report includes page completeness and activity, catalogue and checkout timings.

The fake provider keeps idle connections open until teardown. A lost shell
acknowledgement is reconciled against the exact command and output token in
the native terminal event or transcript; the command is never replayed.

Each CodeNomad subscriber's durable events are compared with an independent
native stream during verified overlap for owned Locations. A known session's
placement supplies the Location when its event omits it. Live text deltas are
excluded. A later delivery on the same session lane proves a skipped event;
gaps and deadline-unresolved events are reported separately. Unverified
workload coverage is inconclusive and exits nonzero. Each JSON line includes
status counts, failure bodies, millisecond percentiles, native retry
observations, and sampled RSS and CPU time.

### Login-start

Run the login-start fixture from one disposable account at a time per machine.

Run only in a disposable VM, as a fresh `cn-native-fixture` account (an optional
`-<suffix>` is allowed), with the account name in `~/.codenomad-login-fixture`.
Start with an absent task/unit and absent or empty OpenCode config and state
directories. Linux records the planned unit and port before installation so
`cleanup` can recover an incomplete install.
Cleanup does not restore the disposable account's CodeNomad automation registry.

```sh
bun run test:native:login-start-windows -- <absolute-cli>
bun run test:native:login-start-windows -- --wsl CodeNomad-Native-Fixture <absolute-linux-cli>
bun run test:native:login-start-linux -- install <absolute-cli>
bun run test:native:login-start-linux -- run <absolute-cli>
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

## When a fixture child exits zero with malformed JSONL

Inspect the `native-fixture-run-*` directory logged by
[`runNativeFixture`](../scripts/native-fixture-diagnostics.mjs) (wired in
[`run-session-pruning-native.mjs`](../scripts/run-session-pruning-native.mjs) for
[`test-session-pruning-native.mjs`](../scripts/test-session-pruning-native.mjs)):
compare `result.json`, `child.jsonl`, `stdout.log`, `stderr.log` and `<fixture>/server.log`.

1. **Locate the last stage.** `runNativeFixture` sets `CODENOMAD_NATIVE_TEST_RECEIPT`
   to `<run>/child.jsonl` and redacts captured streams via
   [`redactSecrets`](../scripts/native-fixture-http/redaction.mjs). Inside the child,
   `createNativeFixtureReporter` starts at `"fixture-created"`, updates the stage on
   `reporter.stage(name)`, refreshes `<fixture>/server.log`, and records `"uncaught-error"`
   and `"exit"` with the last active stage until `reporter.complete()` detaches those listeners.
2. **Validate the full receipt.** On child `close`, `runNativeFixture` splits `child.jsonl`
   on line breaks (trimming one trailing empty line) and runs `JSON.parse` on every line
   before checking for `"completed"`. Any missing file or parse failure leaves `completed`
   false. `result.json` keeps the raw child `code`, while the runner computes
   `exitCode = status.code === 0 && completed ? 0 : status.code || 1`.
3. **Compare malformed, valid and early exits.** In the
   [runner diagnostics tests](../scripts/native-fixture-diagnostics.test.mjs):
   - **Malformed JSONL after completion**: writing `{"event":"completed"}\n{` and exiting
     `0` fails parsing on `{`, yielding `code: 0`, `completed: false` and `exitCode: 1`.
   - **Valid completion (inverse)**: calling `reporter.complete()` and exiting `0` with
     valid JSONL yields `code: 0`, `completed: true` and `exitCode: 0`, keeping the stage
     and `"completed"` in `child.jsonl`.
   - **Early exit or failure**: `early-zero` (`process.exit(0)` after `stage("ui-import-vite")`)
     records the stage and `"exit"` with `completed: false` and `exitCode: 1`; `early-seven`
     (`7`), `throw` (`1`), `unsettled-import` (`13` under Node) and a missing script (no
     receipt, loader error in `stderr.log`) likewise leave `completed: false`.
4. **SQL `blocked` state (separate witness).**
   [`projectFailureSQL`](../scripts/native-fixture-sql-projection.mjs) filters `document.state`
   against `["paused", "running", "stopped", "finished", "blocked"]`: the unit test keeps
   `"blocked"` as `"blocked"` and projects an unknown string (`"arbitrary text"`) to `null`.
