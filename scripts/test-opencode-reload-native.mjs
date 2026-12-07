import assert from "node:assert/strict"
import { watch } from "node:fs"
import { mkdir, readFile, readdir, stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { fixturePath } from "./native-fixture-location.mjs"

const ids = ["codenomad.automation", "codenomad-session-pruning", "codenomad.memory"]
const answer = "Original prompt completed after reload."
const released = Promise.withResolvers()
const setupLog = root => path.join(root, "fixture-setup.log")
const activePlugins = async (client, location, signal) =>
  (await client.plugin.list({ location }, { signal })).data.filter(plugin => plugin.state.status === "active").map(plugin => plugin.id)

await withCodenomadRs({
  cli: process.argv[2], plugins: "automation,session-pruning,memory",
  async prepare({ root }) {
    const plugin = path.join(root, "probe-plugin")
    await mkdir(plugin)
    await writeFile(path.join(plugin, "package.json"), JSON.stringify({ name: "reload-fixture-probe", exports: "./index.mjs" }))
    await writeFile(path.join(plugin, "index.mjs"), `
      import { appendFile } from "node:fs/promises"
      export default { id: "reload-fixture-probe", async setup(ctx) {
        await appendFile(${JSON.stringify(setupLog(root))}, ctx.location.directory + "\\n")
      } }
    `)
    return { plugins: [plugin] }
  },
  async beforeServer({ root, client, signal }) {
    const location = { directory: root }
    await client.location.get({ location }, { signal })
    const active = await until(async () => {
      const current = await activePlugins(client, location, signal)
      return current.includes("reload-fixture-probe") && current
    }, "probe active before Rust provisions plugins", 20_000, signal)
    for (const id of ids) assert.ok(!active.includes(id), `${id} is initially absent`)
  },
  async respond() {
    await released.promise
    return { role: "assistant", content: answer }
  },
}, async ({ root, client, fetch, openWorkspace, requests, signal }) => {
  const wait = (check, label, timeout) => until(check, label, timeout, signal)
  let subscriber, shellArgs, ptyArgs
  const subscription = new AbortController()
  try {
    const workspace = await openWorkspace()
    const initial = await client.server.info()
    const provision = await wait(async () => {
      try {
        const status = JSON.parse(await readFile(path.join(root, "identity.data", "plugin-provision.json"), "utf8"))
        return status.state === "provisioned" && status
      } catch (error) {
        if (error.code !== "ENOENT") throw error
      }
    }, "Rust provisions the three bundled plugins", 30_000)
    assert.deepEqual(provision.features.map(item => item.feature).sort(), ["automation", "memory", "session-pruning"])
    const discovery = fixturePath(root, provision.discovery)
    const presenceRoot = path.join(path.dirname(discovery), ".codenomad")
    const leases = (await readdir(presenceRoot, { recursive: true }))
      .filter(file => /\.lease$/.test(file)).map(file => path.join(presenceRoot, file))
    assert.equal(leases.length, 3)

    const other = path.join(root, "pending-resources")
    await mkdir(other)
    const resourceLocation = { directory: other }
    const promptSession = await client.session.create({ location: workspace.location, title: "Held request" })
    const resourceSession = await client.session.create({ location: resourceLocation, title: "Pending resources" })
    const events = []
    let eventFailure
    subscriber = (async () => {
      for await (const event of client.event.subscribe({ signal: AbortSignal.any([signal, subscription.signal]) })) events.push(event)
    })().catch(error => { if (!subscription.signal.aborted && !signal.aborted) eventFailure = error })
    await wait(() => {
      if (eventFailure) throw eventFailure
      return events.some(event => event.type === "server.connected")
    }, "native event stream ready")
    await client.session.prompt({ sessionID: promptSession.id, text: "Complete one answer." })
    await wait(() => requests.length === 1, "provider request held")
    const form = await client.session.form.create({
      sessionID: resourceSession.id, title: "Pending Form", fields: [{ key: "answer", type: "string", required: true }],
    })
    const windows = process.platform === "win32"
    const shell = (await client.shell.create({
      location: resourceLocation, command: windows ? "Start-Sleep -Seconds 600" : "sleep 600",
    })).data
    shellArgs = { location: resourceLocation, id: shell.id }
    const pty = (await client.pty.create({
      location: resourceLocation,
      command: windows ? path.join(process.env.SystemRoot, "System32/WindowsPowerShell/v1.0/powershell.exe") : "/bin/sh",
      args: windows ? ["-NoProfile", "-Command", "Start-Sleep -Seconds 600"] : ["-c", "sleep 600"],
      title: "Pending PTY",
    })).data
    ptyArgs = { location: resourceLocation, ptyID: pty.id }
    assert.ok((await client.session.form.list({ sessionID: resourceSession.id })).some(item => item.id === form.id))
    assert.equal((await client.shell.get(shellArgs)).data.status, "running")
    assert.equal((await client.pty.get(ptyArgs)).data.status, "running")

    const control = await fetch("/api/opencode/service", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ reload: true }),
      signal: AbortSignal.timeout(60_000),
    })
    assert.equal(control.status, 200, await control.text())
    assert.equal((await client.server.info()).pid, initial.pid)
    assert.equal((await client.session.active())[promptSession.id]?.type, "running")
    assert.deepEqual(await client.session.form.list({ sessionID: resourceSession.id }), [])
    await assert.rejects(client.session.form.reply({
      sessionID: resourceSession.id, formID: form.id, answer: { answer: "late" },
    }), { _tag: "FormNotFoundError" })
    const resources = await Promise.allSettled([client.shell.get(shellArgs), client.pty.get(ptyArgs)])
    await wait(() => events.some(event => event.type === "form.cancelled" && event.data.id === form.id), "native Form cancelled")
    released.resolve()
    await client.session.wait({ sessionID: promptSession.id }, { signal: AbortSignal.timeout(25_000) })
    const history = await client.session.context({ sessionID: promptSession.id })
    assert.ok(history.some(message => message.type === "assistant" &&
      message.content.some(part => part.type === "text" && part.text === answer)))
    assert.ok(history.some(message => message.type === "idle" && message.outcome === "succeeded"))
    assert.equal(requests.length, 1, "the admitted model call is never replayed")

    await wait(async () => {
      const active = await activePlugins(client, workspace.location, signal)
      return ids.every(id => active.includes(id))
    }, "all three plugins activate after reload", 30_000)
    await delay(1_500, undefined, { signal })
    const changes = []
    const watcher = watch(discovery, { recursive: true }, (event, file) => changes.push([event, file]))
    try {
      const before = await Promise.all(leases.map(async file => (await stat(file)).mtimeMs))
      const setups = await readFile(setupLog(root), "utf8")
      await wait(async () => (await Promise.all(leases.map(async file => (await stat(file)).mtimeMs)))
        .every((mtime, index) => mtime > before[index]), "all three leases heartbeat")
      assert.deepEqual(changes, [], "heartbeats leave the entire discovery tree unchanged")
      assert.equal(await readFile(setupLog(root), "utf8"), setups, "heartbeats preserve loaded plugin instances")
      assert.equal((await client.server.info()).pid, initial.pid)
    } finally { watcher.close() }
    const problems = []
    for (const [result, tag] of [[resources[0], "ShellNotFoundError"], [resources[1], "PtyNotFoundError"]]) {
      if (result.status === "fulfilled") problems.push(`Expected ${tag}; resource is ${result.value.data.status}`)
      else if (result.reason._tag !== tag) problems.push(`Expected ${tag}; got ${result.reason._tag ?? result.reason.message}`)
    }
    assert.deepEqual(problems, [])
  } finally {
    released.resolve()
    subscription.abort()
    await subscriber
    // Reload outcomes vary by resource; release any process still owned by the fixture.
    const cleanup = async (action, missing) => {
      try { await action() } catch (error) { if (error._tag !== missing) throw error }
    }
    await Promise.all([
      shellArgs && cleanup(() => client.shell.remove(shellArgs), "ShellNotFoundError"),
      ptyArgs && cleanup(() => client.pty.remove(ptyArgs), "PtyNotFoundError"),
    ])
  }
})

console.log("PASS host reload, late plugin activation, quiet heartbeats and live resource behavior")
