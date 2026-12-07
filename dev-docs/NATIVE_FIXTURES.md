# Native fixtures

Most native product fixtures (`scripts/test-*-native.mjs`) run an isolated OpenCode daemon through
`withProductRuntime` in `scripts/native-product-fixture.mjs`; others, such as `test-session-pruning-native.mjs`,
start their own service with `fixtureEnvironment`. `withProductRuntime` provides a private home, profile, temp, XDG and npm tree,
an allowlisted environment (`fixtureEnvironment`) that every fixture-owned child also receives, and a loopback
synthetic provider.

Plugin-dependent native checks establish the named plugin's readiness in each newly
admitted Location (its active state, or its own status RPC) before their first RPC.

- Package installs go to a loopback fake npm registry, `scripts/fixtures/fake-npm-registry.mjs`, passed as the
  `registry` option (`npm_config_registry`); it serves what a test publishes and answers 404 for every other name.
- The fake OpenCode integration, `scripts/fixtures/fake-integration/`, is an installable plugin package with the
  integration marker, the native RPC contract on an injectable clock, a marker-mismatch mode and a fake host with
  sentinel secrets; its Python driver runs the reference discovery client against the fixture's own service
  registration (`writeFixtureServiceRegistration`). [OpenCode integrations](OPENCODE_INTEGRATIONS.md#test-fixtures)
  describes their options and commands.

## Rust server fixtures

`withCodenomadRs({ cli, ...options }, async fixture => { ... })` in
`scripts/codenomad-rs-native.mjs` starts private OpenCode and `codenomad-rs` processes
with a synthetic provider. It stops them and removes the private profile when the callback settles.

- `fixture.root` holds the test's project folders; `openWorkspace(directory = root)`
  opens one through HTTP and returns the workspace record.
- `fixture.fetch(path, init)` returns an authenticated HTTP response.
  `subscribeEvents(onEvent)` opens the CodeNomad SSE stream, handles pings and
  returns an async unsubscribe function. `fixture.client` is the direct OpenCode
  Promise client, and `fixture.requests` records synthetic provider requests.
- `prepare({ root, configDirectory })` can create files and return OpenCode
  config. The `registry`, `respond`, `flags`, `service` and `projectConfig`
  options go to `withProductRuntime`. Use `plugins: true` for the default bundled set,
  or pass a comma-separated selection (also accepted via `CNRS_PROVISION_PLUGINS`).
  Build those assets first with `npm run build --workspace @codenomad/opencode-plugins`.

Use the checkout's Node version (`.node-version`) and Git on `PATH`.
Run `npm ci --ignore-scripts --no-audit --no-fund`, then build the server and,
on Windows and macOS, the owned-process launcher:

```sh
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
cargo +1.99.1 build --locked -p codenomad-host-process --bin codenomad-fixture-job
node scripts/test-session-goal-native.mjs <absolute-path-to-private-opencode-binary>
```

`RUNE_SERVER_EXE` and `CODENOMAD_FIXTURE_JOB_EXE` select absolute executable paths;
the defaults are the debug binaries under `CARGO_TARGET_DIR` or the checkout's
`target/` directory. Install OpenCode 2.4.5 in a private prefix with
`npm install --prefix <private-prefix> @opencode/cli@2.4.5` and pass the native
executable from that installation, such as `node_modules/@opencode/cli/bin/opencode.exe`
on Windows.
