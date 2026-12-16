import assert from "node:assert/strict"
import { watch } from "node:fs"
import { mkdir, readdir, readFile, stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { activePlugins, pluginLeaseDirectory, promptFixture, publishedBridge } from "./fixtures/native-plugin-presence.mjs"
import { jsonResponse } from "./fixtures/native-product-http.mjs"

const automationTools = ["tools.codenomad.act", "tools.codenomad.inspect", "tools.codenomad.screenshot"]
let project, config, setupLog, pending, calls = 0
const toolCall = (name, args) => ({ role: "assistant", tool_calls: [{
  index: 0, id: `call_${++calls}`, type: "function", function: { name, arguments: JSON.stringify(args) },
}] })
await withCodenomadRs({ cli: process.argv[2], plugins: "codenomad",
  deferBackend: true, distinctBackendConfig: true, projectConfig: true,
  async prepare({ root, configDirectory }) {
    config = configDirectory
    setupLog = path.join(root, "plugin-setup.log")
    project = path.join(root, "arbitrary-project")
    await mkdir(project)
    const plugin = path.join(root, "test-automation-setup")
    await mkdir(plugin)
    await writeFile(path.join(plugin, "index.js"), `import { appendFile } from "node:fs/promises"
export default { id: "fixture.automation-setup", async setup(ctx) {
  await appendFile(${JSON.stringify(setupLog)}, "setup\\n")
  await ctx.session.hook("http.request", event => event.request.headers.set("x-codenomad-fixture-kind", event.kind))
} }
`)
    await writeFile(path.join(config, "opencode.json"), "{}\n")
    return { plugins: [plugin], update: "disable" }
  },
  respond(body, kind) {
    const last = body.messages?.at(-1)
    if (kind !== "primary" || !body.stream || last?.role !== "user") return { role: "assistant", content: "DONE" }
    if (pending && JSON.stringify(last).includes(pending.text)) {
      const { code } = pending
      pending = undefined
      assert(!(body.tools ?? []).some(tool => (tool.function?.name ?? "").startsWith("codenomad_")), "automation tools stay in Code Mode")
      assert((body.tools ?? []).some(tool => tool.function?.name === "execute"), "Code Mode execute tool is available")
      return toolCall("execute", { code })
    }
    return { role: "assistant", content: "DONE" }
  },
}, async fixture => {
  const { client, signal } = fixture
  const location = { directory: project }
  const session = await client.session.create({ location }, { signal })
  const prompt = promptFixture(fixture, location)
  let promptCount = 0
  const sample = async () => {
    const text = `Automation sample ${++promptCount}.`
    pending = { text, code: 'return search({ namespace: "codenomad" }).items.map(item => item.path).sort()' }
    const { session: sampled, tools: offered } = await prompt(text)
    assert.deepEqual(offered.filter(name => name.startsWith("codenomad_")), [], "automation tools are absent from direct request.tools")
    const messages = await client.message.list({ sessionID: sampled.id }, { signal })
    const part = messages.data.flatMap(message => message.content ?? []).find(part => part.type === "tool" && part.name === "execute")
    assert(part, JSON.stringify(messages))
    assert.equal(part.state.status, "completed", JSON.stringify(part))
    assert.notEqual(part.state.metadata?.error, true, JSON.stringify(part))
    const paths = JSON.parse((part.state.content ?? []).map(item => item.text ?? "").join(""))
    return paths.filter(name => automationTools.includes(name)).sort()
  }
  const visible = expected => until(async () => JSON.stringify(await sample()) === JSON.stringify(expected),
    `native Code Mode tools: ${expected.join(", ") || "none"}`, 45_000, signal)
  assert.deepEqual(await sample(), [])

  const start = async (options = { stoppedDeveloper: true }) => {
    const backend = await fixture.startBackend(options)
    await backend.openWorkspace(project)
    return backend
  }
  const first = await start({ stoppedDeveloper: true })
  await activePlugins(fixture, location, ["codenomad", "fixture.automation-setup"])
  await visible(automationTools)
  assert.equal(await readFile(path.join(config, "opencode.json"), "utf8"), "{}\n")
  for (const key of ["OPENCODE_CONFIG_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME"])
    await assert.rejects(readFile(path.join(fixture.root, `backend-${key}`, "plugins", "codenomad.ts")), { code: "ENOENT" })

  const presence = await pluginLeaseDirectory(path.join(config, "plugins", "codenomad.ts"))
  const liveLeases = async () => (await readdir(presence)).filter(name => name.endsWith(".lease")).sort()
  const firstLeases = await liveLeases()
  assert.equal(firstLeases.length, 1)
  const lease = path.join(presence, firstLeases[0])
  const initialSetup = await readFile(setupLog, "utf8")
  const changes = []
  const watcher = watch(config, { recursive: true }, (event, name) => changes.push({ event, name }))
  try {
    const { mtimeMs } = await stat(lease)
    await delay(5_000, undefined, { signal })
    assert((await stat(lease)).mtimeMs > mtimeMs, "the Rust backend renews the lease during the heartbeat observation")
  } finally { watcher.close() }
  assert.deepEqual(changes, [], "heartbeats make no writes to the watched native config tree")
  assert.equal(await readFile(setupLog, "utf8"), initialSetup, "heartbeats do not reload plugins")

  const bridge = await publishedBridge(fixture, first)
  try {
    const response = await bridge.send({ mode: "developer-execute", sessionID: session.id, command: { action: "inspect" } })
    assert.deepEqual(await jsonResponse(response, 404), {
      code: "no-window", error: "No ready local CodeNomad window for this backend",
    })
  } finally { await bridge.close() }

  const second = await start()
  const both = await until(async () => {
    const names = await liveLeases()
    return names.length === 2 && names
  }, "both Rust backends publish an automation lease", 15_000, signal)
  assert(both.includes(firstLeases[0]), "the first lease remains while the second backend starts")
  await first.stop()
  assert.deepEqual(await liveLeases(), both.filter(name => !firstLeases.includes(name)), "only the second lease remains")
  await delay(2_100, undefined, { signal })
  assert.deepEqual(await sample(), automationTools)
  await second.stop()
  assert.deepEqual(await liveLeases(), [])
  await visible([])
  await start()
  await visible(automationTools)
  console.log("PASS connected-daemon automation and pruning provisioning, stable heartbeats, stopped Developer Mode and independent leases")
})
