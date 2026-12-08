import assert from "node:assert/strict"
import { readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { assertNoSentinels, FAKE_INTEGRATION_SENTINELS, packFakeIntegration, startFakeHost } from "./fixtures/fake-integration/index.mjs"
import { assertIntegrationMarker, assertIntegrationRpcOutput } from "./fixtures/fake-integration/contract.mjs"
import { assertNativeCallSet, auditNative, integrationRpc, scanIntegrationLogs, startCatalog } from "./fixtures/fake-integration/product.mjs"
import { startFakeNpmRegistry } from "./fixtures/fake-npm-registry.mjs"
import { activePlugins } from "./fixtures/native-plugin-presence.mjs"
import { jsonRequest, jsonResponse, pluginSourcePost, workspaceApi } from "./fixtures/native-product-http.mjs"
import { spawnFixtureChild, stopFixtureChild } from "./native-fixture-guards.mjs"
import { fixtureFetch, resolveLocalExecutable } from "./native-fixture-http.mjs"
import { fixturePath } from "./native-fixture-location.mjs"

const script = fileURLToPath(new URL("./fixtures/fake-integration/python-host.py", import.meta.url))
const pythonPath = process.env.CODENOMAD_FIXTURE_PYTHON ?? (process.platform === "win32" ? "" : "/usr/bin/python3")
assert(path.isAbsolute(pythonPath), "Set CODENOMAD_FIXTURE_PYTHON to the absolute path of a Python 3 executable")
const python = resolveLocalExecutable(pythonPath, "fixture Python 3 executable")
const ids = ["fixture", "drift", "off", "absent", "broken", "later"]
const audit = auditNative()
let registry, host, catalog, globalFile

async function runPython(fixture, action, service) {
  const { root, env, signal } = fixture
  signal.throwIfAborted()
  const child = spawnFixtureChild(python, ["-I", "-B", script], { cwd: root, env, fixtureRoot: root, windowsHide: true })
  const closed = new Promise((resolve, reject) => {
    child.once("close", resolve)
    child.once("error", reject)
  })
  let stdout = "", stderr = ""
  child.stdout.setEncoding("utf8").on("data", chunk => { stdout += chunk })
  child.stderr.setEncoding("utf8").on("data", chunk => { stderr += chunk })
  child.stdin.on("error", () => {})
  const daemonPort = Number(new URL(service.url).port)
  child.stdin.end(JSON.stringify({
    action, rpc_id: "neuralnomads.fixture", offer: host.advertiseInput(), config_dir: env.OPENCODE_CONFIG_DIR, daemon_port: daemonPort,
  }))
  const deadline = AbortSignal.any([signal, AbortSignal.timeout(30_000)])
  const stop = () => stopFixtureChild(child, closed)
  const onAbort = () => { void stop().catch(() => {}) }
  deadline.addEventListener("abort", onAbort, { once: true })
  try {
    const code = await closed
    deadline.throwIfAborted()
    for (const secret of [FAKE_INTEGRATION_SENTINELS.token, service.password])
      assert(!(stdout + stderr).includes(secret), "Python prints no fixture token or password")
    assert.equal(code, 0, stderr)
    const report = JSON.parse(stdout)
    assert.deepEqual(report.services, [service.url], "discovery finds only the private daemon")
    for (const access of report.accesses) {
      if (access.kind === "connect") assert.equal(access.address, `127.0.0.1:${daemonPort}`)
      else if (access.kind === "resolve") assert.equal(access.address, "127.0.0.1")
      else fixturePath(root, access.path)
    }
    assert(report.accesses.some(access => access.kind === "list" && path.resolve(access.path) === path.join(env.XDG_STATE_HOME, "opencode")))
    assert.equal(report.candidates[0], path.join(env.XDG_CONFIG_HOME, "opencode"))
    return report.results
  } finally {
    deadline.removeEventListener("abort", onAbort)
    await stop()
  }
}

try {
  registry = await startFakeNpmRegistry()
  host = await startFakeHost({ leaky: true })
  catalog = await startCatalog(ids)
  await withCodenomadRs({ cli: process.argv[2], plugins: false, registry: registry.url, catalog: catalog.url, onNativeRequest: audit.observe,
    afterShutdown: logs => scanIntegrationLogs(logs, host),
    async prepare({ root, configDirectory }) {
      const packs = [await packFakeIntegration(root), await packFakeIntegration(root, { id: "drift", markerMismatch: true }),
        await packFakeIntegration(root, { id: "off" })]
      for (const pack of packs) {
        const manifest = JSON.parse(await readFile(path.join(pack.directory, "package.json"), "utf8"))
        assertIntegrationMarker(manifest.opencodeIntegration, pack.name)
        registry.publish(pack.name, pack.version, pack.tarball)
      }
      globalFile = path.join(configDirectory, "opencode.jsonc")
      await writeFile(globalFile, JSON.stringify({
        plugins: [...packs.map(pack => `${pack.name}@${pack.version}`), "-neuralnomads.off", "@neuralnomads/opencode-broken@0.1.0"],
      }))
    },
  }, async fixture => {
    const workspace = await fixture.openWorkspace()
    const { read, send, location } = workspaceApi(fixture, workspace)
    const check = (value, label) => assertNoSentinels(value, { port: host.port }, label)
    const nativeRpc = integrationRpc(fixture, location, check)
    const rpc = async (id, method, input) => {
      const output = await nativeRpc(id, method, input)
      assertIntegrationRpcOutput(method, output)
      return output
    }
    await activePlugins(fixture, location, ["neuralnomads.fixture", "neuralnomads.drift"])
    const status = await rpc("fixture", "status")
    assert.deepEqual(status.integration, { id: "fixture", version: "0.1.0", family: "native", spec: 0 })
    assert.deepEqual(status.host, { state: "absent", expectedRange: "^0.1.0", action: "install" })
    assert.equal(status.connection.state, "none")
    assert.equal((await rpc("drift", "status")).integration.id, "drift-other")
    assert(registry.requested.includes("/@neuralnomads/opencode-fixture"), "the fixture package loads from the loopback registry")
    const unknown = await fixtureFetch(`${registry.url}/@neuralnomads/opencode-unknown`, { signal: fixture.signal })
    assert.equal(unknown.status, 404)
    await unknown.arrayBuffer()

    await until(async () => (await read("plugin-controls")).runtime.find(item =>
      item.source.target === "@neuralnomads/opencode-broken@0.1.0" && item.state.status === "failed"),
    "native ID-less registry failure", 60_000, fixture.signal).then(failed => assert.equal(failed.id, undefined))
    audit.calls.length = 0
    const response = await read("integrations")
    const byId = Object.fromEntries(response.integrations.map(item => [item.id, item]))
    assert.deepEqual(Object.fromEntries(response.integrations.map(item => [item.id, item.state])),
      { fixture: "ok", drift: "non-conforming", off: "inactive", absent: "absent", broken: "failed", later: "absent" })
    assert.equal(byId.off.configured, true)
    assert.deepEqual(byId.off.scopes, ["global"])
    assert.deepEqual(Object.fromEntries(response.integrations.map(item => [item.id, item.plugin])), {
      fixture: { declared: true, runtime: "loaded", runtimeId: "neuralnomads.fixture" },
      drift: { declared: true, runtime: "loaded", runtimeId: "neuralnomads.drift" },
      off: { declared: true }, absent: { declared: false }, broken: { declared: true, runtime: "failed" }, later: { declared: false },
    })
    assert(!response.integrations.some(item => item.ambiguous))
    assert.equal(byId.drift.ambiguous, undefined)
    assert.doesNotMatch(JSON.stringify(response), /127\.0\.0\.1/)
    assert.deepEqual(byId.fixture.status.host, status.host)
    assertNativeCallSet(audit, ["/api/rpc/neuralnomads.drift/status", "/api/rpc/neuralnomads.fixture/status"])

    const before = await readFile(globalFile, "utf8")
    assert.equal((await send("plugin-sources", "POST", { scope: "project", spec: "@neuralnomads/opencode-absent@0.1.0" }, 422)).code, "global-only")
    assert.equal((await send("plugin-sources", "POST", { scope: "global", spec: "@neuralnomads/opencode-fixture@latest" }, 409)).code, "duplicate")
    const install = (id, scope, status) => fixture.fetch(
      `/api/workspaces/${workspace.id}/integrations/${id}/install?${new URLSearchParams(location)}`, pluginSourcePost({ scope }),
    ).then(response => jsonResponse(response, status))
    assert.equal((await install("later", "project", 422)).code, "global-only")
    for (const id of ["fixture", "off", "broken"]) assert.equal((await install(id, "global", 409)).code, "duplicate")
    assert.equal(await readFile(globalFile, "utf8"), before)
    const spec = "@neuralnomads/opencode-later@^0.1"
    assert.deepEqual(await install("later", "global", 200), { scope: "global", spec, reloadPending: true })
    assert.equal(JSON.parse(await readFile(globalFile, "utf8")).plugins.at(-1), spec)
    assert.equal((await install("later", "global", 409)).code, "duplicate")
    console.log("PASS mixed integration inventory, private status calls, and catalog-based install admission")

    const service = await fixture.registerService()
    await activePlugins(fixture, { directory: fixture.env.OPENCODE_CONFIG_DIR }, ["neuralnomads.fixture"])
    const { id: sessionID } = await fixture.client.session.create({ location }, { signal: fixture.signal })
    const attachment = async (action, input) => {
      const response = await fixture.fetch(`/api/workspaces/${workspace.id}/integrations/fixture/${action}?${new URLSearchParams(location)}`,
        input && jsonRequest("POST", input))
      check([...response.headers], `integration ${action} headers`)
      const result = await jsonResponse(response)
      check(result, `integration ${action} response`)
      return result
    }
    assert.deepEqual(await runPython(fixture, "advertise", service), [{ service: "service.json", outcome: "accepted" }])
    const { offers } = await attachment("hosts")
    assert.equal(offers.length, 1)
    assert.deepEqual(Object.keys(offers[0]).sort(), ["label", "offerID", "protocol"])
    assert.deepEqual(await attachment("attach", { offerID: offers[0].offerID, sessionID }), { outcome: "attached" })
    const attached = await rpc("fixture", "status")
    assert.equal(attached.host.state, "ok")
    assert.deepEqual(attached.connection, { state: "attached", offers: 1, attachedSessions: 1 })
    assert.deepEqual(await attachment("detach", { sessionID }), { outcome: "detached" })

    // Give the raw RPC checks their own live lease; Rust can drop fields before the HTTP response.
    const { outcome } = await rpc("fixture", "advertise", host.advertiseInput())
    assert(outcome === "accepted" || outcome === "renewed", "the raw RPC checks have a live offer")
    const { offers: rawOffers } = await rpc("fixture", "hosts")
    assert.equal(rawOffers.length, 1)
    assert.deepEqual(Object.keys(rawOffers[0]).sort(), ["label", "offerID", "protocol"])
    assert.deepEqual(await rpc("fixture", "attachHost", { offerID: rawOffers[0].offerID, sessionID }), { outcome: "attached" })
    assert.deepEqual(await rpc("fixture", "detachHost", { sessionID }), { outcome: "detached" })

    assert.deepEqual(await runPython(fixture, "withdraw", service), [{ service: "service.json", outcome: "withdrawn" }])
    assert.deepEqual(await attachment("hosts"), { offers: [] })
    assert.deepEqual(await rpc("fixture", "hosts"), { offers: [] })
    console.log("PASS Python discovery isolation, native integration host lifecycle, and RPC secret scans")
  })
} finally {
  await Promise.all([catalog?.close(), host?.close(), registry?.close()])
}
