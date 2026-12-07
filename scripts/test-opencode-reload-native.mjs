import assert from "node:assert/strict"
import { watch } from "node:fs"
import { mkdir, readFile, readdir, stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { probeProcessIdentity } from "./native-fixture-http.mjs"
import { fixturePath } from "./native-fixture-location.mjs"

const ids = ["codenomad.automation", "codenomad-session-pruning", "codenomad.memory"]
const head = "Original prompt started. "
const tail = "Original prompt completed after reload."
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
  async *respond() {
    yield { role: "assistant", content: head }
    await released.promise
    yield { content: tail }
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
    const text = events => events.filter(event => event.type === "session.text.delta" &&
      event.data.sessionID === promptSession.id)
    await wait(() => text(events).map(event => event.data.delta).join("") === head, "first delta reaches the conversation")
    const message = text(events)[0].data.assistantMessageID
    assert.equal(requests.length, 1)
    const form = await client.session.form.create({
      sessionID: resourceSession.id, title: "Pending Form", fields: [{ key: "answer", type: "string", required: true }],
    })
    const windows = process.platform === "win32"
    const marker = path.join(other, "reload-shell-heartbeat")
    const pidFile = path.join(other, "reload-shell-pid")
    const literal = file => `'${file.replaceAll("'", "''")}'`
    const shell = (await client.shell.create({
      location: resourceLocation, command: windows
        ? `[IO.File]::WriteAllText(${literal(pidFile)}, "$PID"); while ($true) { [IO.File]::AppendAllText(${literal(marker)}, 'x'); Start-Sleep -Milliseconds 250 }`
        : "printf '%s' \"$$\" > reload-shell-pid; while :; do printf x >> reload-shell-heartbeat; sleep 0.25; done",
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
    const beats = () => stat(marker).then(info => info.size, error => {
      if (error.code !== "ENOENT") throw error
      return 0
    })
    await wait(async () => await beats() >= 2, "the running Shell writes heartbeats")
    const shellPid = Number(await readFile(pidFile, "utf8"))
    assert.ok(Number.isSafeInteger(shellPid) && shellPid > 0)
    const shellIdentity = await probeProcessIdentity(shellPid, { refresh: true })
    assert.equal(shellIdentity.status, "ok", "the fixture Shell has a verifiable process identity")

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
    const shellAfter = (async () => {
      await delay(4_000, undefined, { signal })
      const before = await beats()
      await delay(1_000, undefined, { signal })
      const after = await beats()
      const process = await probeProcessIdentity(shellPid, { refresh: true })
      assert.notEqual(process.status, "unknown", "the OS reports whether the original Shell is still alive")
      return { before, after, alive: process.identity?.startId === shellIdentity.identity.startId }
    })()
    void shellAfter.catch(() => {})
    await assert.rejects(client.pty.get(ptyArgs), { _tag: "PtyNotFoundError" })
    await wait(() => events.some(event => event.type === "form.cancelled" && event.data.id === form.id), "native Form cancelled")
    released.resolve()
    await client.session.wait({ sessionID: promptSession.id }, { signal: AbortSignal.timeout(25_000) })
    await wait(() => text(events).map(event => event.data.delta).join("") === head + tail, "same stream delivers its final delta")
    assert.ok(text(events).every(event => event.data.assistantMessageID === message))
    const history = await client.session.context({ sessionID: promptSession.id })
    assert.ok(history.some(message => message.type === "assistant" &&
      message.content.some(part => part.type === "text" && part.text === head + tail)))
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
    const heartbeat = await shellAfter
    const state = await client.shell.get(shellArgs).then(result => result.data.status, error => {
      if (error._tag !== "ShellNotFoundError") throw error
      return error._tag
    })
    console.log(`Shell after reload: ${state}, original process alive: ${heartbeat.alive}, heartbeat bytes at +4s and +5s: ${heartbeat.before}, ${heartbeat.after}`)
    assert.equal(heartbeat.alive, false, "Reload left the original Shell process alive after 5 seconds")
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
