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
