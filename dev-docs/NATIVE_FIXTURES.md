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
- `prepare({ root, configDirectory, signal })` can create files and return OpenCode
  config. The `registry`, `respond`, `flags`, `service` and `projectConfig`
  options go to `withProductRuntime`. Rust's OpenCode installer uses the same loopback `registry`
  and requires it for update checks. Use `plugins: true` for the default bundled set,
  or pass a comma-separated selection (also accepted via `CNRS_PROVISION_PLUGINS`).
  Build those assets first with `npm run build --workspace @codenomad/opencode-plugins`.
  `fixturePluginAssets` selects assets prepared under the private fixture root.
- `catalog` selects a loopback integration release server for positional fixtures.
  Supply a deterministic server, such as `startCatalog` in `scripts/fixtures/fake-integration/product.mjs`.
  Without a loopback release server, the Rust release monitor stays offline and
  integration reads use the private catalog cache.
- `deferBackend: true` lets a test sample the daemon before Rust starts. `startBackend()` adds an
  authenticated Rust backend with an independent identity, data directory and daemon relay;
  `stop()` closes that backend's relay and process. `distinctBackendConfig: true` tests
  discovery against an already-running daemon with different configuration paths.
- `onNativeRequest` observes Rust-to-daemon traffic after relay attestation. `fetchNative` uses the
  same owned, location-bounded transport as the SDK. Native event streams follow the subscriber's
  abort signal; ordinary requests use a total deadline. `registerService()` publishes the attested
  daemon in the fixture's private service-registration directory for host discovery.
- `afterShutdown({ root })` inspects final logs after the owned processes stop and their complete
  stdout and stderr captures are flushed to private `.log` files. `outputFiles()` lists the
  harness-owned capture files during the run, before the private profile is removed.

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

### Plugins, integrations and settings

Run the cases serially: `npm run test:native:<case> -- <absolute-path-to-private-opencode-binary>`.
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
