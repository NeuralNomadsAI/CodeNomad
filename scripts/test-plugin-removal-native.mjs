import assert from "node:assert/strict"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { assertNoSentinels, packFakeIntegration, startFakeHost } from "./fixtures/fake-integration/index.mjs"
import { auditNative, catalogReads, integrationRpc, scanIntegrationLogs, startCatalog } from "./fixtures/fake-integration/product.mjs"
import { startFakeNpmRegistry } from "./fixtures/fake-npm-registry.mjs"
import { activePlugins } from "./fixtures/native-plugin-presence.mjs"
import { jsonRequest, workspaceApi } from "./fixtures/native-product-http.mjs"

const audit = auditNative()
let registry, host, catalog, file, target, original, project, foreign
try {
  registry = await startFakeNpmRegistry()
  host = await startFakeHost()
  catalog = await startCatalog([], { unavailable: true })
  await withCodenomadRs({ cli: process.argv[2], plugins: false, registry: registry.url, catalog: catalog.url,
    onNativeRequest: audit.observe, afterShutdown: logs => scanIntegrationLogs(logs, host),
    async prepare({ root, configDirectory }) {
      const pkg = await packFakeIntegration(root)
      registry.publish(pkg.name, pkg.version, pkg.tarball)
      target = `${pkg.name}@${pkg.version}`
      file = path.join(configDirectory, "opencode.jsonc")
      original = JSON.stringify({ plugins: [{ package: target, options: {} }, "-kept.plugin"], keep: true })
      await writeFile(file, original)
      project = path.join(root, "project")
      foreign = path.join(root, "foreign")
      await mkdir(project)
      await mkdir(foreign)
    },
  }, async fixture => {
    const workspace = await fixture.openWorkspace(project)
    const { read, location } = workspaceApi(fixture, workspace)
    const check = (value, label) => assertNoSentinels(value, { port: host.port }, label)
    const rpc = (method, input) => integrationRpc(fixture, location, check)("fixture", method, input)
    await activePlugins(fixture, location, ["neuralnomads.fixture"])
    const session = await fixture.client.session.create({ location }, { signal: fixture.signal })
    const metadata = { "codenomad.integrationAttachment": { integration: "fixture", label: "Fixture", attachedAt: 1 }, keep: "unchanged" }
    await fixture.client.session.update({ sessionID: session.id, location, metadata }, { signal: fixture.signal })
    const attachLiveHost = async () => {
      const { outcome } = await rpc("advertise", host.advertiseInput())
      assert(outcome === "accepted" || outcome === "renewed", "the host offer is fresh")
      const { offers: [offer] } = await rpc("hosts")
      assert(offer, "the native registry lists the host")
      assert.equal((await rpc("attachHost", { offerID: offer.offerID, sessionID: session.id })).outcome, "attached")
      const binding = await rpc("bindingRead", { sessionID: session.id })
      assert.equal(binding.state, "attached")
      assert.equal(binding.binding.offerID, offer.offerID)
    }
    await attachLiveHost()

    const protectedFiles = ["scene.blend", "installed-host", "user-data"].map(name => path.join(fixture.root, name))
    for (const protectedFile of protectedFiles) await writeFile(protectedFile, "preserve")
    const snapshot = await read("plugin-controls")
    const { entryIndex } = snapshot.configured.sources.find(source => source.target === target)
    const { expectedRevision } = snapshot.targets.find(target => target.scope === "global")
    assert.match(expectedRevision, /^[a-f0-9]{64}$/)
    const body = { location, scope: "global", target, entryIndex, expectedRevision }
    const remove = async (payload, expected, fetch = fixture.fetch) => {
      const response = await fetch(`/api/workspaces/${workspace.id}/plugin-sources`, jsonRequest("DELETE", payload))
      const text = await response.text()
      check([...response.headers], "source response headers")
      check(text, "source response")
      assert.equal(response.status, expected, text)
      return text && JSON.parse(text)
    }

    const readsBefore = await catalogReads(fixture)
    audit.calls.length = 0
    await remove(body, 401, fixture.unauthenticated)
    await remove({ ...body, location: { directory: foreign } }, 403)
    await remove({ ...body, expectedRevision: undefined }, 400)
    const changed = JSON.stringify({ plugins: [{ package: target, options: { changed: true } }, "-kept.plugin"], keep: true })
    await writeFile(file, changed)
    assert.equal((await remove(body, 409)).code, "stale")
    assert.equal(await readFile(file, "utf8"), changed)
    await writeFile(file, original)

    const confirmed = await until(async () => (await read("plugin-controls")).targets
      .find(target => target.scope === "global")?.expectedRevision, "restore a confirmed source document", 30_000, fixture.signal)
    await activePlugins(fixture, location, ["neuralnomads.fixture"])
    await attachLiveHost()
    await remove({ ...body, expectedRevision: confirmed }, 200)
    assert.deepEqual(JSON.parse(await readFile(file, "utf8")), { plugins: ["-kept.plugin"], keep: true })
    assert.equal(await catalogReads(fixture), readsBefore, "source removal makes no catalog read, including cached reads")
    assert.deepEqual(catalog.requests, [], "a live binding does not require the unavailable catalogue")
    assert.deepEqual(audit.calls.filter(call => /^\/api\/(?:rpc|session)(?:\/|$)/.test(call.route)), [],
      "source removal makes no integration RPC, session census or metadata request")
    assert.deepEqual((await fixture.client.session.get({ sessionID: session.id, location }, { signal: fixture.signal })).metadata, metadata)
    for (const protectedFile of protectedFiles) assert.equal(await readFile(protectedFile, "utf8"), "preserve")
    console.log("PASS authenticated exact-source removal, options staleness and live attachment preservation")
  })
} finally {
  await Promise.all([catalog?.close(), host?.close(), registry?.close()])
}
