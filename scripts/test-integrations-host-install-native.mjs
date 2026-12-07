import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { mkdir, readFile, readdir, realpath, writeFile } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { pathToFileURL } from "node:url"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { assertNoSentinels, FAKE_INTEGRATION_SENTINELS, fakeIntegrationMarker, startFakeHost } from "./fixtures/fake-integration/index.mjs"
import { auditNative, catalogReads, integrationRpc, scanIntegrationLogs, startCatalog } from "./fixtures/fake-integration/product.mjs"
import { activePlugins } from "./fixtures/native-plugin-presence.mjs"
import { jsonRequest, workspaceApi } from "./fixtures/native-product-http.mjs"
import { sseReader } from "./perf/lib.mjs"

assert(path.isAbsolute(process.argv[3] ?? ""), "Pass the absolute path to a checkout with the built integration kit")
const kitFolder = await realpath(path.join(process.argv[3], "packages", "integration-kit"))
const manifest = JSON.parse(await readFile(path.join(kitFolder, "package.json"), "utf8"))
const kitFile = await realpath(path.resolve(kitFolder, manifest.exports["."].import))
const relativeKit = path.relative(kitFolder, kitFile)
assert(relativeKit && !path.isAbsolute(relativeKit) && relativeKit.split(path.sep)[0] !== "..",
  "The built kit entrypoint belongs to its checkout")
const kit = pathToFileURL(kitFile).href
const probes = {
  environment: { env: { WSL_DISTRO_NAME: "FixtureWSL" }, version: "Linux version 6.8.0-generic" },
  kernel: { env: {}, version: "Linux version 6.6.87.2-microsoft-standard-WSL2" },
  linux: { env: {}, version: "Linux version 6.8.0-generic" },
}
const ids = Object.keys(probes).map(name => `install-${name}`)
const audit = auditNative()
let host, catalog

async function snapshot(root, backendLogs) {
  const files = {}
  async function visit(directory) {
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      const file = path.join(directory, entry.name)
      const relative = path.relative(root, file).split(path.sep).join("/")
      if (backendLogs.has(file) ||
          /^(?:fixture\.db(?:-shm|-wal)?$|XDG_(?:CACHE|DATA|STATE)_HOME\/opencode\/(?:log|cache)(?:\/|$))/.test(relative)) continue
      if (entry.isDirectory()) await visit(file)
      else if (entry.isFile()) {
        files[relative] = createHash("sha256").update(await readFile(file)).digest("hex")
      }
    }
  }
  await visit(root)
  return files
}

try {
  host = await startFakeHost({ leaky: true })
  catalog = await startCatalog(ids)
  const check = (value, label) => assertNoSentinels(value, { port: host.port }, label)
  await withCodenomadRs({ cli: process.argv[2], plugins: false, catalog: catalog.url, onNativeRequest: audit.observe,
    afterShutdown: logs => scanIntegrationLogs(logs, host),
    async prepare({ root, configDirectory }) {
      const plugins = []
      for (const [name, probe] of Object.entries(probes)) {
        const id = `install-${name}`
        const marker = fakeIntegrationMarker(id)
        const directory = path.join(root, id)
        await mkdir(directory)
        await writeFile(path.join(directory, "package.json"), JSON.stringify({ name: `@neuralnomads/opencode-${id}`,
          version: "0.1.0", type: "module", exports: "./index.js", opencodeIntegration: marker }))
        await writeFile(path.join(directory, "index.js"), `
import { appendFile } from "node:fs/promises"
import { createIntegrationRpc, sharedOfferRegistry, isWslDaemon } from ${JSON.stringify(kit)}
const marker = ${JSON.stringify(marker)}
const probe = ${JSON.stringify(probe)}
const registry = sharedOfferRegistry(marker.id, { expected: marker.host })
const wsl = () => isWslDaemon({ platform: "linux", env: probe.env, procVersion: () => probe.version })
export default { id: marker.plugin, async setup(ctx) {
  let callbackCount = 0, installCalls = 0
  const rpc = createIntegrationRpc({ marker, version: "0.1.0", registry, wsl,
    inspectHost: async () => ({ kind: "not-found" }),
    installHost: async () => {
      callbackCount++
      await appendFile(${JSON.stringify(path.join(root, `installer-${name}.sentinel`))}, "private installer callback\\n")
      return { outcome: "installed", detail: "Private fixture installation completed" }
    },
  })
  const install = rpc.handlers.installHost
  rpc.handlers.installHost = input => { installCalls++; return install(input) }
  const registration = await ctx.rpc.register(rpc.definition, rpc.handlers)
  const inspection = await ctx.rpc.register({ id: marker.rpc + ".audit", events: {}, methods: { read: {
    input: { type: "object", additionalProperties: false }, output: { type: "object", properties: {
      callbackCount: { type: "integer" }, installCalls: { type: "integer" }, wsl: { type: "boolean" }
    }, required: ["callbackCount", "installCalls", "wsl"], additionalProperties: false }
  } } }, { read: async () => ({ callbackCount, installCalls, wsl: wsl() }) })
  const disconnect = rpc.connect(registration)
  return async () => { disconnect(); await inspection.dispose(); await registration.dispose() }
} }
`)
        plugins.push({ package: directory, options: {} })
      }
      await writeFile(path.join(configDirectory, "opencode.jsonc"), JSON.stringify({ plugins }))
    },
  }, async fixture => {
    const workspace = await fixture.openWorkspace()
    const { read, location } = workspaceApi(fixture, workspace)
    const rpc = integrationRpc(fixture, location, check)
    const { signal, root } = fixture
    const selectedWsl = await fixture.startBackend({ selectedWsl: true })
    const kernelWsl = await fixture.startBackend({ wslKernel: true })
    const earlyBackends = [selectedWsl, kernelWsl]
    if (process.platform === "linux") earlyBackends.push(await fixture.startBackend({ wslEnvironment: true }))
    const earlyWorkspaces = await Promise.all(earlyBackends.map(backend => backend.openWorkspace()))
    const backendLogs = new Set([...fixture.outputFiles(), ...[fixture, ...earlyBackends].flatMap(({ data }) =>
      ["server.log", "server.previous.log"].map(name => path.join(data, "logs", name)))])
    const snapshotFiles = () => snapshot(root, backendLogs)
    await activePlugins(fixture, location, ids.map(id => `neuralnomads.${id}`))
    assert.equal((await read("integrations")).integrations.length, ids.length, "prime the reviewed catalogue")
    assert.equal(await catalogReads(fixture), 1, "the trace records the priming read")
    assert.deepEqual(catalog.requests, ["/integration-catalog/releases", "/catalog"])
    const catalogCount = catalog.requests.length
    const request = async (id, status, body = {}, extra = {}, backend = fixture, ws = workspace) => {
      const query = new URLSearchParams({ ...location, ...extra })
      const response = await backend.fetch(`/api/workspaces/${ws.id}/integrations/${id}/install-host?${query}`, jsonRequest("POST", body))
      check([...response.headers], "HTTP headers")
      assert.equal(response.headers.get("cache-control"), "no-store")
      const bodyText = await response.text()
      check(bodyText, "HTTP body")
      assert.equal(response.status, status, `install-host for ${id}`)
      const data = JSON.parse(bodyText)
      check(data, "HTTP body")
      return data
    }

    const events = [], frames = []
    const eventsLife = new AbortController()
    const streamSignal = AbortSignal.any([signal, eventsLife.signal])
    let eventFailure
    const watch = (async () => {
      for await (const event of fixture.client.event.subscribe({ signal: streamSignal })) {
        check(event, "native SDK event")
        events.push(event)
      }
    })().catch(error => {
      if (!streamSignal.aborted) eventFailure = error
    })
    let stopSse
    try {
      stopSse = await sseReader(fixture.fetchNative, data => frames.push(data), 15_000, {
        route: "/api/event", signal: streamSignal, onRawFrame: frame => check(frame, "raw native SSE frame"),
      })
      await until(() => events.length && frames.length, "native SDK and SSE connected", 15_000, signal)
      // Expire the catalog refresh window with both event streams already open.
      // The ensuing install events must reach subscribers past the ordinary HTTP deadline.
      await delay(31_000, undefined, { signal })
      const backendWsl = process.platform === "linux" && /microsoft/i.test(await readFile("/proc/version", "utf8"))
      const rpcAudit = () => audit.calls.filter(call => call.route.startsWith("/api/rpc/"))
      for (const name of ["environment", "kernel"]) {
        const id = `install-${name}`
        for (const offered of [false, true]) {
          const before = await rpc(`${id}.audit`, "read")
          assert.equal(before.wsl, true)
          assert.equal(before.callbackCount, 0, "the WSL installer has never run")
          const files = await snapshotFiles()
          if (offered) {
            const count = host.requests.length
            assert.equal((await rpc(id, "advertise", host.advertiseInput())).outcome, "accepted")
            assert.deepEqual(host.requests.slice(count), [{ method: "hello", authorized: true }])
          }
          const status = await rpc(id, "status")
          assert.equal(status.host.state, offered ? "ok" : "unsupported")
          assert.equal(status.connection.offers, Number(offered))
          audit.calls.length = 0
          for (const [index, backend] of earlyBackends.entries()) {
            assert.equal((await request(id, 409, {}, {}, backend, earlyWorkspaces[index])).code, "unsupported")
            assert.equal(await catalogReads(backend), 0, "early WSL refusal precedes every catalog read")
          }
          assert.deepEqual(rpcAudit(), [], "backend WSL policies refuse before native RPC")
          assert.equal(catalog.requests.length, catalogCount)
          assert.deepEqual(await snapshotFiles(), files, "backend WSL policies refuse without writing")
          const readsBefore = await catalogReads(fixture)
          if (offered) {
            const { outcome } = await rpc(id, "advertise", host.advertiseInput())
            assert(outcome === "renewed" || outcome === "accepted", "a fresh offer precedes the measured install-host request")
            if (backendWsl) assert.equal((await rpc(id, "installHost", { target: "default" })).outcome, "refused")
          }
          const refused = await request(id, offered && !backendWsl ? 200 : 409)
          assert.equal(await catalogReads(fixture) - readsBefore, backendWsl ? 0 : 1,
            "backend WSL refuses before a catalog read; the kit case reads the cache once")
          assert.deepEqual(refused, offered && !backendWsl ? { outcome: "refused" }
            : { error: "Integration attachment unsupported", code: "unsupported" })
          assert.deepEqual(rpcAudit().map(call => call.route), backendWsl ? [] : [
            `/api/rpc/neuralnomads.${id}/status`, ...(offered ? [`/api/rpc/neuralnomads.${id}/installHost`] : []),
          ])
          if (offered && !backendWsl) assert.deepEqual(JSON.parse(rpcAudit().at(-1).body), { input: { target: "default" } })
          if (!offered) assert.equal((await rpc(id, "installHost", { target: "default" })).outcome, "refused")
          if (offered) assert.equal((await rpc(id, "withdraw", { offer_key: FAKE_INTEGRATION_SENTINELS.offerKey, token: host.token })).outcome, "withdrawn")
          assert.deepEqual(await rpc(`${id}.audit`, "read"), {
            ...before, installCalls: before.installCalls + 1,
          })
          assert.equal(catalog.requests.length, catalogCount)
          assert.deepEqual(await snapshotFiles(), files, "WSL offers, status and refusals write no protected file")
        }
      }

      const linux = "install-linux"
      const before = await rpc(`${linux}.audit`, "read")
      assert.deepEqual(before, { callbackCount: 0, installCalls: 0, wsl: false })
      const files = await snapshotFiles()
      const positiveReads = await catalogReads(fixture)
      audit.calls.length = 0
      if (backendWsl) {
        assert.equal((await request(linux, 409)).code, "unsupported")
        assert.deepEqual(rpcAudit(), [])
      } else {
        assert.deepEqual(await request(linux, 200), { outcome: "installed" })
        assert.deepEqual(rpcAudit().map(call => call.route), [
          "/api/rpc/neuralnomads.install-linux/status", "/api/rpc/neuralnomads.install-linux/installHost",
        ])
        assert.deepEqual(JSON.parse(rpcAudit().at(-1).body), { input: { target: "default" } })
        assert.deepEqual(await rpc(`${linux}.audit`, "read"), { callbackCount: 1, installCalls: 1, wsl: false })
        assert.equal(await readFile(path.join(root, `installer-linux.sentinel`), "utf8"), "private installer callback\n")
      }
      assert.equal(await catalogReads(fixture) - positiveReads, backendWsl ? 0 : 1)
      const saved = await snapshotFiles()
      delete saved["installer-linux.sentinel"]
      assert.deepEqual(saved, files)

      const beforeMalformed = await snapshotFiles()
      const malformedReads = await catalogReads(fixture)
      audit.calls.length = 0
      await request(linux, 400, { ...FAKE_INTEGRATION_SENTINELS, port: host.port })
      await request(linux, 400, {}, { offer_key: FAKE_INTEGRATION_SENTINELS.offerKey })
      assert.equal(await catalogReads(fixture), malformedReads, "validation refuses malformed requests before a catalog read")
      assert.deepEqual(rpcAudit(), [])
      assert.equal(catalog.requests.length, catalogCount)
      assert.deepEqual(await snapshotFiles(), beforeMalformed)
      const sentinels = (await readdir(root)).filter(name => /^installer-.*\.sentinel$/.test(name))
      assert.deepEqual(sentinels, backendWsl ? [] : ["installer-linux.sentinel"], "only the positive control creates an installer sentinel")
      await until(() => events.some(event => event.type.startsWith("rpc.neuralnomads.install-")) &&
        frames.some(frame => frame.includes("rpc.neuralnomads.install-")), "real kit events on native SDK and raw SSE", 15_000, signal)
      assert.equal(fixture.requests.length, 0)
      if (backendWsl) console.log("PASS direct live-offer kit refusal; SKIP backend forwarding and positive install under WSL")
      else console.log("PASS live-offer kit installHost refusal and positive install")
      console.log("PASS WSL backend guards, direct kit refusals, and local HTTP and native RPC/SSE secret scans")
    } finally {
      eventsLife.abort()
      await Promise.all([watch, stopSse?.()])
      if (eventFailure) throw eventFailure
    }
  })
} finally {
  await Promise.all([catalog?.close(), host?.close()])
}
