import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { mkdtemp, readFile, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test } from "node:test"
import { pathToFileURL } from "node:url"
import { fixtureFetch } from "../../native-fixture-http.mjs"
import { startFakeNpmRegistry } from "../fake-npm-registry.mjs"
import { assertIntegrationMarker, assertIntegrationRpcOutput } from "./contract.mjs"
import { assertNoSentinels, createFakeIntegrationRpc, createOfferRegistry, FAKE_INTEGRATION_SENTINELS,
  fakeIntegrationMarker, findSentinels, MAX_BINDINGS, MAX_OFFERS, OFFER_LEASE_MS, sharedOfferRegistry, startFakeHost,
  writeFakeIntegrationPackage } from "./index.mjs"

async function fakeHost(t, options) {
  const host = await startFakeHost(options)
  t.after(() => host.close())
  return host
}

function harness(t, options) {
  let time = 1_000_000
  const events = []
  const registry = createOfferRegistry({ now: () => time })
  const rpc = createFakeIntegrationRpc({ marker: fakeIntegrationMarker(), registry, ...options })
  t.after(rpc.connect({ events: { emit: async (name, data) => { events.push({ name, data }) } } }, 60_000))
  const call = async (method, input = {}, port) => {
    const output = await rpc.handlers[method](input)
    assertIntegrationRpcOutput(method, output)
    if (port !== undefined) assertNoSentinels(output, { port }, method)
    return output
  }
  return { call, events, registry, advance: ms => { time += ms } }
}

test("reads only the exact binding, with closed authority and revisions across detach and expiry", async t => {
  const host = await fakeHost(t)
  const { call, advance } = harness(t)
  const none = await call("bindingRead", { sessionID: "ses_a" }, host.port)
  assert.equal(none.state, "none")
  await call("advertise", host.advertiseInput())
  const { offers: [offer] } = await call("hosts")
  const binding = { offerID: offer.offerID, sessionID: "ses_a" }
  await call("attachHost", binding)
  const attached = await call("bindingRead", { sessionID: "ses_a" }, host.port)
  assert.deepEqual(attached.binding, { offerID: offer.offerID, label: offer.label })
  assert.equal(attached.authority.registryGeneration, none.authority.registryGeneration)
  assert(attached.authority.revision > none.authority.revision)
  assert.equal((await call("bindingRead", { sessionID: "ses_b" })).state, "none")
  for (const input of [{}, null, { sessionID: "ses_a\n" }, { sessionID: "ses_a", extra: true }]) {
    assert.deepEqual(await call("bindingRead", input), { state: "unknown" })
  }
  await call("detachHost", { sessionID: "ses_a" })
  assert((await call("bindingRead", { sessionID: "ses_a" })).authority.revision > attached.authority.revision)
  await call("attachHost", binding)
  const renewed = await call("bindingRead", { sessionID: "ses_a" })
  advance(OFFER_LEASE_MS)
  const expired = await call("bindingRead", { sessionID: "ses_a" })
  assert.equal(expired.state, "none")
  assert(expired.authority.revision > renewed.authority.revision)
})

test("creates an offer only after a valid hello and keeps secrets out of outputs and events", async t => {
  const host = await fakeHost(t, { leaky: true })
  const { call, events } = harness(t)
  assert.deepEqual(await call("advertise", host.advertiseInput(), host.port), { outcome: "accepted" })
  const { offers } = await call("hosts", {}, host.port)
  assert.deepEqual(Object.keys(offers[0]).sort(), ["label", "offerID", "protocol"], "the leaky document and app version are dropped")
  assert.deepEqual(await call("attachHost", { offerID: offers[0].offerID, sessionID: "ses_a" }, host.port), { outcome: "attached" })
  const status = await call("status", {}, host.port)
  assert.equal(status.host.state, "ok")
  assert.deepEqual(status.connection, { state: "attached", offers: 1, attachedSessions: 1 })
  assert.deepEqual([...new Set(events.map(event => event.name))].sort(), ["hosts_changed", "status_changed"])
  for (const event of events) assert.deepEqual(event.data, {})
  assert.deepEqual(host.requests, [{ method: "hello", authorized: true }])
})

test("refuses announcements outside the contract without saying why", async t => {
  const host = await fakeHost(t)
  const { call } = harness(t)
  for (const input of [
    host.advertiseInput({ host: "localhost" }),
    host.advertiseInput({ protocol: 2 }),
    host.advertiseInput({ label: `Scene ${FAKE_INTEGRATION_SENTINELS.token}` }),
    host.advertiseInput({ label: `Scene on ${host.port}` }),
    host.advertiseInput({ token: "f".repeat(64) }),
    host.advertiseInput({ script_handle: "another-handle" }),
    { ...host.advertiseInput(), extra: true },
    "not an object",
  ]) assert.deepEqual(await call("advertise", input), { outcome: "refused" }, JSON.stringify(input))
  const otherProtocol = await fakeHost(t, { protocol: 2 })
  assert.deepEqual(await call("advertise", otherProtocol.advertiseInput({ protocol: 1, offer_key: "other" })), { outcome: "refused" })
  assert.deepEqual(await call("hosts"), { offers: [] })
})

test("expires an offer 15 seconds after its last renewal and breaks its bindings", async t => {
  const host = await fakeHost(t)
  const { call, advance, events } = harness(t)
  await call("advertise", host.advertiseInput())
  const { offers: [offer] } = await call("hosts")
  await call("attachHost", { offerID: offer.offerID, sessionID: "ses_a" })
  advance(OFFER_LEASE_MS - 1)
  assert.deepEqual(await call("advertise", host.advertiseInput()), { outcome: "renewed" })
  assert.equal(host.requests.length, 1, "a renewal sends no hello")
  advance(OFFER_LEASE_MS - 1)
  assert.equal((await call("hosts")).offers.length, 1)
  events.length = 0
  advance(1)
  assert.deepEqual(await call("hosts"), { offers: [] })
  assert.deepEqual(events.map(event => event.name), ["hosts_changed", "status_changed"])
  assert.deepEqual((await call("status")).connection, { state: "none", offers: 0, attachedSessions: 0 })
  assert.deepEqual(await call("attachHost", { offerID: offer.offerID, sessionID: "ses_a" }), { outcome: "gone" })
})

test("answers busy, refused, detached and none as the RPC contract defines", async t => {
  const first = await fakeHost(t)
  const second = await fakeHost(t, { token: "c".repeat(64), scriptHandle: "second" })
  const newer = await fakeHost(t, { token: "d".repeat(64), scriptHandle: "newer", hostVersion: "0.2.0" })
  const { call } = harness(t)
  await call("advertise", first.advertiseInput({ offer_key: "first" }))
  await call("advertise", second.advertiseInput({ offer_key: "second" }))
  await call("advertise", newer.advertiseInput({ offer_key: "newer" }))
  const { offers: [a, b, c] } = await call("hosts")
  assert.equal(c.protocol, "incompatible", "a host part above ^0.1.0 is incompatible")
  assert.equal((await call("status")).host.state, "incompatible", "the least favourable live hello wins")
  const attach = offer => call("attachHost", { offerID: offer.offerID, sessionID: "ses_a" })
  assert.deepEqual(await attach(c), { outcome: "refused" })
  assert.deepEqual(await attach(a), { outcome: "attached" })
  assert.deepEqual(await attach(a), { outcome: "attached" })
  assert.deepEqual(await attach(b), { outcome: "busy" })
  assert.deepEqual(await call("detachHost", { sessionID: "ses_a" }), { outcome: "detached" })
  assert.deepEqual(await call("detachHost", { sessionID: "ses_a" }), { outcome: "none" })
})

test("replaces an offer with another token only after a successful hello", async t => {
  const original = await fakeHost(t)
  const replacement = await fakeHost(t, { token: "e".repeat(64) })
  const { call } = harness(t)
  await call("advertise", original.advertiseInput())
  const { offers: [offer] } = await call("hosts")
  await call("attachHost", { offerID: offer.offerID, sessionID: "ses_a" })
  assert.deepEqual(await call("advertise", original.advertiseInput({ token: replacement.token })), { outcome: "refused" })
  assert.equal((await call("hosts")).offers[0].offerID, offer.offerID)
  assert.deepEqual(await call("advertise", replacement.advertiseInput()), { outcome: "accepted" })
  const { offers: [next] } = await call("hosts")
  assert.notEqual(next.offerID, offer.offerID)
  assert.equal((await call("status")).connection.attachedSessions, 0, "the replaced offer's bindings break")
  const offer_key = FAKE_INTEGRATION_SENTINELS.offerKey
  assert.deepEqual(await call("withdraw", { offer_key, token: original.token }), { outcome: "none" })
  assert.deepEqual(await call("withdraw", { offer_key, token: replacement.token }), { outcome: "withdrawn" })
})

test(`holds at most ${MAX_OFFERS} offers`, async t => {
  const host = await fakeHost(t)
  const { call } = harness(t)
  for (let index = 0; index < MAX_OFFERS; index++) {
    assert.equal((await call("advertise", host.advertiseInput({ offer_key: `k${index}` }))).outcome, "accepted")
  }
  assert.deepEqual(await call("advertise", host.advertiseInput({ offer_key: "one-more" })), { outcome: "refused" })
})

test("keeps the cap and one offer per key under concurrent announcements", async t => {
  const host = await fakeHost(t)
  const { promise, resolve } = Promise.withResolvers()
  const hello = async () => { await promise; return host.hello() }
  const registry = createOfferRegistry({ hello })
  const second = createOfferRegistry({ hello })
  const many = Array.from({ length: MAX_OFFERS + 4 }, (_, index) => registry.advertise(host.advertiseInput({ offer_key: `k${index}` })))
  const same = host.advertiseInput({ offer_key: "same" })
  const pending = Promise.all([...many, second.advertise(same), second.advertise(same)])
  resolve()
  const results = await pending
  assert.equal(results.slice(0, many.length).filter(result => result.outcome === "accepted").length, MAX_OFFERS)
  const hosts = registry.hosts()
  assertIntegrationRpcOutput("hosts", hosts)
  assert.equal(hosts.offers.length, MAX_OFFERS)
  assert.equal(second.hosts().offers.length, 1, "one offer per offer key")
})

test("refuses invalid hello answers and reports a 0.1.0 prerelease as outdated", async t => {
  const { call } = harness(t)
  const broken = [
    hello => { const { revision: _, ...rest } = hello; return rest },
    hello => ({ ...hello, host_version: "not-a-version" }),
    hello => ({ ...hello, app_version: "C:\\Blender" }),
    hello => ({ ...hello, document: "/home/a/scene" }),
    hello => ({ ...hello, capabilities: { ...hello.capabilities, extra: true } }),
    hello => ({ ...hello, capability_hash: "0".repeat(64) }),
  ]
  for (const [index, helloOverride] of broken.entries()) {
    const host = await fakeHost(t, { helloOverride })
    assert.deepEqual(await call("advertise", host.advertiseInput({ offer_key: `broken-${index}` })), { outcome: "refused" }, `hello variant ${index}`)
  }
  const prerelease = await fakeHost(t, { hostVersion: "0.1.0-dev.1" })
  assert.deepEqual(await call("advertise", prerelease.advertiseInput()), { outcome: "accepted" })
  assert.deepEqual((await call("status")).host, { state: "outdated", partVersion: "0.1.0-dev.1", expectedRange: "^0.1.0", appVersion: "1.0.0", action: "update" })
})

test("validates attachment IDs and bounds the bindings", async t => {
  const host = await fakeHost(t)
  const { call, registry } = harness(t)
  await call("advertise", host.advertiseInput())
  const { offers: [offer] } = await call("hosts")
  assert.deepEqual(await call("attachHost", { offerID: offer.offerID, sessionID: "ses.dotted" }), { outcome: "refused" })
  assert.deepEqual(await call("attachHost", { offerID: "short", sessionID: "ses_a" }), { outcome: "gone" })
  assert.deepEqual(await call("attachHost", null), { outcome: "refused" })
  assert.deepEqual(await call("detachHost", { sessionID: "s".repeat(129) }), { outcome: "none" })
  for (let index = 0; index < MAX_BINDINGS; index++) registry.attach(offer.offerID, `ses_${index}`)
  assert.deepEqual(await call("attachHost", { offerID: offer.offerID, sessionID: "ses_extra" }), { outcome: "refused" })
  assert.equal((await call("status")).connection.attachedSessions, MAX_BINDINGS)
})

test("equivalent markers share a registry and different integrations have separate registries", () => {
  const marker = fakeIntegrationMarker("shared")
  const registry = sharedOfferRegistry(marker)
  assert.equal(sharedOfferRegistry(structuredClone(marker)), registry)
  assert.notEqual(sharedOfferRegistry(fakeIntegrationMarker("other")), registry)
})

test("the secret scanner finds each sentinel and the port outside offer IDs", () => {
  const port = 54_321
  const value = { ...FAKE_INTEGRATION_SENTINELS, token: [`prefix${FAKE_INTEGRATION_SENTINELS.token}`], port }
  assert.deepEqual(findSentinels(value, { port }).sort(), ["bindingKey", "offerKey", "port", "scriptHandle", "token"])
  assert.deepEqual(findSentinels({ label: "build 54321" }, { port }), ["port"])
  assert.deepEqual(findSentinels({ offerID: "offer_54321abc" }, { port }), [])
})

test("the generated package registers the full native RPC definition", async t => {
  const directory = await mkdtemp(path.join(os.tmpdir(), "fake-integration-"))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const written = await writeFakeIntegrationPackage(directory)
  const manifest = JSON.parse(await readFile(path.join(directory, "package.json"), "utf8"))
  assert.equal(manifest.name, "@neuralnomads/opencode-fixture")
  assertIntegrationMarker(manifest.opencodeIntegration, manifest.name)
  assert.deepEqual(manifest.opencodeIntegration, written.marker)

  const { default: plugin } = await import(pathToFileURL(path.join(directory, manifest.exports["."])).href)
  let registered
  const dispose = await plugin.setup({ rpc: {
    async register(definition, handlers) {
      registered = { definition, handlers }
      return { events: { emit: async () => {} } }
    },
  } })
  t.after(dispose)
  assert.equal(registered.definition.id, manifest.opencodeIntegration.rpc)
  assert.deepEqual(Object.keys(registered.definition.methods).sort(),
    ["advertise", "attachHost", "bindingRead", "detachHost", "hosts", "installHost", "status", "withdraw"])
  for (const [method, definition] of Object.entries(registered.definition.methods)) {
    assert(definition.input && definition.output, `${method} has input and output schemas`)
    assert.equal(typeof registered.handlers[method], "function")
  }
  assert.doesNotMatch(JSON.stringify(registered.definition), /"pattern":/)
})

test("the RPC schema rejects Unicode control characters in installer details", () => {
  const output = { outcome: "failed", detail: "Copy failed" }
  assertIntegrationRpcOutput("installHost", output)
  assert.throws(() => assertIntegrationRpcOutput("installHost", { ...output, detail: "Copy\u0085failed" }), /installHost\.output/)
})

test("the fake installer reports an installed part without a live hello as unknown", async t => {
  const calls = []
  const { call } = harness(t, { calls })
  assert.deepEqual((await call("status")).host, { state: "absent", expectedRange: "^0.1.0", action: "install" })
  assert.deepEqual(await call("installHost"), { outcome: "installed" })
  assert.deepEqual(calls, ["installHost"])
  assert.deepEqual((await call("status")).host, { state: "unknown", expectedRange: "^0.1.0" })
})

test("the fake npm registry serves scoped packages with integrity and rejects malformed escapes", async t => {
  const registry = await startFakeNpmRegistry()
  t.after(() => registry.close())
  const archive = Buffer.from("tarball")
  registry.publish("@neuralnomads/opencode-fixture", "0.1.0", archive)
  const get = pathname => fixtureFetch(`${registry.url}/${pathname}`, { signal: AbortSignal.timeout(5_000) })
  const packument = await (await get("@neuralnomads%2fopencode-fixture")).json()
  assert.equal(packument["dist-tags"].latest, "0.1.0")
  const { integrity, tarball } = packument.versions["0.1.0"].dist
  assert.equal(integrity, `sha512-${createHash("sha512").update(archive).digest("base64")}`)
  const archivePath = "@neuralnomads/opencode-fixture/-/opencode-fixture-0.1.0.tgz"
  assert.equal(tarball, `${registry.url}/${archivePath}`)
  assert.deepEqual(Buffer.from(await (await get(archivePath)).arrayBuffer()), archive)
  const missing = await get("@neuralnomads/opencode-unknown")
  assert.equal(missing.status, 404)
  await missing.text()
  const malformed = await get("%E0%A4%A")
  assert.equal(malformed.status, 400)
  await malformed.text()
})
