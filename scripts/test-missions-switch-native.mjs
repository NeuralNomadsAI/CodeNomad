// The Missions of the plugin move to the Rust server against a real OpenCode, while that server is killed twice
// during the switch: a Mission at work ends with the new tools, one that waits for an answer goes on, the others keep
// their state and calendar, documents the plugin itself ignored hold nothing, and every entry CodeNomad generated
// leaves OpenCode while a plugin the user added stays.
// With `broken` after the CLI, the project has a document the plugin cannot read, which makes it refuse every pause.
// The plugin is the one of the release in RELEASE, built from that tag.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { setTimeout as delay } from "node:timers/promises"
import { pathToFileURL } from "node:url"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const RELEASE = "v2.0.7"
const repo = path.resolve(import.meta.dirname, "..")
const sha256 = bytes => createHash("sha256").update(bytes).digest("hex")

// Built by the script of that release, in a temporary folder with that release's own dependencies.
function releasedPlugin() {
  const directory = mkdtempSync(path.join(tmpdir(), "codenomad-release-"))
  const run = (cwd, command, args, env) => execFileSync(command, args, { cwd, env, windowsHide: true, stdio: "pipe" })
  try {
    run(repo, "git", ["archive", "--output", path.join(directory, "release.tar"), RELEASE, "packages/opencode-plugins"])
    run(directory, "tar", ["-xf", "release.tar"])
    const source = path.join(directory, "packages/opencode-plugins")
    const env = { ...process.env, BUN_BE_BUN: "1" }
    run(source, process.execPath, ["install", "--ignore-scripts"], env)
    run(source, process.execPath, ["scripts/build-codenomad-plugin.mjs"], env)
    return readFileSync(path.join(source, "dist/plugins/codenomad/plugin.mjs"))
  } finally { rmSync(directory, { recursive: true, force: true }) }
}

// What CodeNomad generated there, and a plugin the user added beside it.
const GENERATED = [["codenomad.ts", "codenomad", "desktopPlugin"], ["codenomad-missions.ts", "missions", "missionsPlugin"]]
const USERS = "mine.ts"

// Where that release installed them: the bundle beside OpenCode's configuration folder, a shim in its plugins.
function install(config, bundle) {
  const data = path.join(path.dirname(config), ".codenomad", sha256(process.platform === "win32" ? config.toLowerCase() : config))
  const plugin = path.join(data, "codenomad", `${sha256(bundle)}.mjs`)
  const plugins = path.join(config, "plugins")
  for (const folder of [path.dirname(plugin), plugins]) mkdirSync(folder, { recursive: true })
  writeFileSync(plugin, bundle)
  for (const [name, feature, factory] of GENERATED) {
    const presence = path.join(data, feature, "presence")
    mkdirSync(presence, { recursive: true })
    writeFileSync(path.join(plugins, name), `// Managed by CodeNomad: ${feature} lifecycle v1\n` +
      `import { ${factory} } from ${JSON.stringify(pathToFileURL(plugin).href)}\n` +
      `export default ${factory}(${JSON.stringify(presence)})\n`)
  }
  writeFileSync(path.join(plugins, USERS), 'export default { id: "fixture.mine", async setup() {} }\n')
  return plugins
}

const bundle = releasedPlugin()
const model = { providerID: "fixture", id: "fixture" }
const broken = process.argv[3] === "broken"
const serverEnv = {}
const calls = new Map()
let switched = false, kills = 0, reads = 0, cut = false, refuse = false, toolCalls = 0, lastToolError = "", entries
const work = `const m = await tools.missions.read({})
if (!m.steps.length) {
  await tools.missions.plan({ set: [{ key: "fix", title: "Fix", role: "r", brief: "b" }] })
  return "OK planned"
}
const at = state => m.steps.find(step => step.state === state)?.key
if (at("running")) return "OK " + (await tools.missions.report({ step: at("running"), state: "succeeded", summary: "Done" })).state
if (at("ready")) return "OK " + (await tools.missions.start({ step: at("ready") })).state
return "OK " + (await tools.missions.finish({ outcome: "completed", summary: "Done" })).status`

await withCodenomadRs({
  cli: process.argv[2],
  missions: true,
  deferBackend: true,
  serverEnv,
  prepare: ({ configDirectory }) => {
    entries = install(configDirectory, bundle)
    // Nobody is there to allow the new tools.
    return { update: "disable", snapshots: false, automations: true,
      permissions: [{ action: "missions_*", resource: "*", effect: "ask" }] }
  },
  // The server dies while it asks the plugin to pause, then once the plugin has left.
  async onNativeRequest(request, response, url) {
    if (refuse && url.pathname.startsWith("/api/experimental/automation")) {
      response.writeHead(500, { "content-type": "application/json" }).end("{}")
      return false
    }
    const cuts = [["POST", "/api/rpc/codenomad.missions/control"], ["GET", "/api/experimental/automation"]]
    if (!switched || !cuts[kills] || request.method !== cuts[kills][0] || !url.pathname.startsWith(cuts[kills][1])) return
    // The server reads them a first time before the plugin leaves.
    if (kills === 1 && ++reads < 2) return
    const closed = new Promise(resolve => response.once("close", resolve))
    cut = true
    await closed
    return false
  },
  async respond(request, _kind, response) {
    const mode = request.stream && request.tools?.length && /MODE_(\w+?)_END/.exec(JSON.stringify(request.messages))?.[1]
    if (!mode) return { role: "assistant", content: "Title" }
    calls.set(mode, (calls.get(mode) ?? 0) + 1)
    if (!switched && mode === "ASK") {
      return { role: "assistant", tool_calls: [{ index: 0, id: `call_${++toolCalls}`, type: "function", function: {
        name: "question", arguments: JSON.stringify({ questions: [{ header: "Probe", question: "Proceed?",
          options: [{ label: "Yes", description: "Continue" }] }] }) } }] }
    }
    if (!switched) {
      await new Promise(resolve => response.once("close", resolve))
      return { role: "assistant", content: "" }
    }
    const last = request.messages.at(-1)
    const result = last.role === "tool" ? JSON.stringify(last.content) : ""
    if (result.includes("OK ")) return { role: "assistant", content: "Turn done" }
    if (result) { lastToolError = result; await delay(500) }
    return { role: "assistant", tool_calls: [{ index: 0, id: `call_${++toolCalls}`, type: "function",
      function: { name: "execute", arguments: JSON.stringify({ code: work }) } }] }
  },
}, async fixture => {
  serverEnv.CLI_LOG_DESTINATION = path.join(fixture.root, "server.log")
  const log = () => readFileSync(serverEnv.CLI_LOG_DESTINATION, "utf8").split("\n").filter(line => /missions|plugin/i.test(line)).slice(-20).join("\n")
  let backend, workspace, record
  const location = new URLSearchParams({ "location[directory]": fixture.root })
  // What that release's server asked its plugin for.
  const rpc = async (method, input) => {
    const reply = await fixture.fetchNative(`/api/rpc/codenomad.missions/${method}?${location}`, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ input }),
    })
    const answer = await reply.text()
    assert(reply.ok, `${method}: ${reply.status} ${answer}`)
    const { output, error } = JSON.parse(answer)
    assert(output, `${method}: ${JSON.stringify(error)}`)
    return output
  }
  const document = async id => (await rpc("document", { missionID: id })).mission
  const request = (method, route, body) => backend.fetch(`/api/workspaces/${workspace}/missions${route}`, {
    method, headers: { "content-type": "application/json" }, ...(body ? { body: JSON.stringify(body) } : {}),
  })
  const call = async (method, route, body) => {
    const reply = await request(method, route, body)
    const answer = await reply.text()
    assert(reply.ok, `${method} ${route}: ${reply.status} ${answer}`)
    return JSON.parse(answer)
  }
  const plugins = async () => (await (await fixture.fetchNative(`/api/plugin?${location}`)).json()).data.map(plugin => plugin.id)
  const questions = async () => (await (await fixture.fetchNative(`/api/form?${location}`)).json()).data
  const rules = async () => (await (await fixture.fetchNative("/api/experimental/automation")).json()).data
  const read = async id => (await call("GET", `/v3/${id}`)).mission
  const turns = async sessionID => (await (await fixture.fetchNative(
    `/api/session/${sessionID}/message?type=synthetic&limit=100&order=asc`)).json()).data

  const loaded = async () => {
    const ids = await plugins()
    return ["codenomad.missions", "codenomad", "fixture.mine"].every(id => ids.includes(id))
  }
  await until(loaded, "both plugins of the release and the user's", 60_000, fixture.signal)
  const create = (mode, more) => rpc("create",
    { title: mode, objective: `MODE_${mode}_END`, profiles: { coordinator: { model } }, ...more })
  const atWork = await create("WORK", { start: true })
  const held = await create("HELD", { start: true })
  const asks = await create("ASK", { start: true })
  const daily = await create("DAILY", { start: false, schedules: [
    { id: "night", enabled: true, name: "Night", kind: "mission", trigger: { type: "cron", cron: "0 4 * * *", tz: "UTC" } },
  ] })
  await until(() => calls.get("WORK") && calls.get("HELD"), "both model calls", 60_000, fixture.signal)
  await rpc("control", { missionID: held.id, action: "pause", expectedRevision: (await document(held.id)).revision })
  await until(async () => (await rules()).length === 1, "the calendar in OpenCode", 30_000, fixture.signal)
  await until(async () => (await questions()).length === 1, "the question", 30_000, fixture.signal)
  assert.equal((await document(daily.id)).status, "idle")
  const coordinator = (await document(atWork.id)).sessionID

  // What years of use leave in OpenCode: the original of a copied Mission, one under an earlier ID of its project, and
  // one that cannot be read.
  const native = new DatabaseSync(path.join(fixture.root, "fixture.db"), { timeout: 5_000 })
  const row = native.prepare("SELECT * FROM kv WHERE key LIKE ?").get(`%missions-v3/%/${daily.id}`)
  const saved = JSON.parse(row.value)
  const [, prefix, own] = /^(.*\/)([^/]+)\/[^/]+$/.exec(row.key)
  const put = (project, id, document) => native.prepare("INSERT INTO kv (key, value, time_created, time_updated) VALUES (?, ?, ?, ?)")
    .run(`${prefix}${project}/${id}`, JSON.stringify(document), row.time_created, row.time_updated)
  // An older OpenCode gives this folder the `global` project itself.
  if (saved.projectID !== "global") {
    put("original", saved.id, { ...saved, projectID: "global", title: "OLD", updatedAt: saved.updatedAt + 60_000 })
  }
  put("earlier", "msn_orphan", { ...saved, id: "msn_orphan", rootID: "msn_orphan", projectID: "earlier", sessionID: undefined })
  put(broken ? own : "earlier", "msn_bad", { version: 3, id: "msn_bad", nodes: [] })
  native.close()

  serverEnv.CODENOMAD_MISSIONS_ENGINE = "server"
  switched = true
  backend = await fixture.startBackend()
  record = path.join(backend.data, "missions.sqlite")
  await backend.openWorkspace()
  while (kills < 2) {
    await until(() => cut, `cut ${kills + 1}`, 90_000, fixture.signal).catch(cause => { throw Error(log(), { cause }) })
    assert(!existsSync(record))
    await backend.killServer()
    cut = false
    kills++
    refuse = kills === 2
    backend = await backend.restart()
    await backend.openWorkspace()
  }
  workspace = (await backend.openWorkspace()).id
  await until(async () => {
    const reply = await request("GET", "/v3")
    return reply.status === 503 && (await reply.text()).includes("tries again: the automations of OpenCode cannot be read")
  }, "the reason of the wait", 90_000, fixture.signal).catch(cause => { throw Error(log(), { cause }) })
  refuse = false
  await until(() => existsSync(record), "the switch", 180_000, fixture.signal)
    .catch(cause => { throw Error(log(), { cause }) })
  console.log("PASS a switch that cannot end says why, then ends")
  await until(async () => (await request("GET", "/v3")).ok, "the record", 30_000, fixture.signal)
  assert(!(await plugins()).includes("codenomad.missions"), "OpenCode unloaded the plugin")
  await until(async () => !(await plugins()).includes("codenomad"), "the other plugin of the release leaves", 60_000, fixture.signal)
  assert((await plugins()).includes("fixture.mine"), "The user's plugin stays")
  assert.deepEqual(readdirSync(entries), [USERS], "Only the user's entry is left")
  assert.deepEqual(await rules(), [], "No calendar of the plugin is left")

  await until(async () => (await read(atWork.id)).status === "completed", "the end of the Mission at work", 120_000, fixture.signal)
    .catch(cause => { throw Error(`${toolCalls} tool calls, ${lastToolError.slice(0, 600)}\n${backend.serverOutput().slice(-3_000)}`, { cause }) })
  await until(async () => (await read(asks.id)).status === "completed", "the end of the Mission that asked", 120_000, fixture.signal)
    .catch(cause => { throw Error(log(), { cause }) })
  assert.deepEqual(await questions(), [], "A question left open would wait for nobody")
  const told = (await turns(coordinator)).filter(turn => turn.text.includes("your Mission tools changed"))
  assert.equal(told.length, 1, "The agent learns once that its tools changed")
  assert.equal((await read(held.id)).status, "paused")
  assert.equal(calls.get("HELD"), 1, "A Mission the user paused stays paused")
  const calendar = await read(daily.id)
  assert.equal(calendar.title, "DAILY")
  const moved = new DatabaseSync(record, { readOnly: true })
  // A plugin that refuses everything does not tell which Missions it no longer finds.
  assert.equal(moved.prepare("SELECT status FROM mission WHERE id = 'msn_orphan'").get().status, broken ? "idle" : "paused")
  assert.equal(moved.prepare("SELECT count(*) AS count FROM mission").get().count, 5)
  moved.close()
  assert.deepEqual([calendar.status, calendar.schedules[0].trigger.cron, calendar.schedules[0].enabled], ["idle", "0 4 * * *", true])
  console.log(`PASS the Missions of the plugin moved to the server across ${kills} kills, and the one at work ended there`)

  // Another CodeNomad on the same OpenCode leaves them alone.
  const other = await fixture.startBackend()
  const elsewhere = (await other.openWorkspace()).id
  const refused = async () => await (await other.fetch(`/api/workspaces/${elsewhere}/missions/v3`)).text()
  await until(() => existsSync(path.join(other.data, "missions.sqlite")), "the other server", 60_000, fixture.signal)
  // It first says that its record is not open yet.
  await until(async () => (await refused()).includes("The Missions of this OpenCode run in "), "the reason there", 30_000, fixture.signal)
    .catch(async cause => { throw Error(await refused(), { cause }) })
  await other.stopServer()
  assert.equal((await call("GET", "/v3")).missions.length, 4)
  assert(!(await plugins()).includes("codenomad.missions"))
  console.log("PASS another CodeNomad on the same OpenCode takes nothing")

  // The record decides from now on, with or without the setting.
  delete serverEnv.CODENOMAD_MISSIONS_ENGINE
  backend = await backend.restart()
  workspace = (await backend.openWorkspace()).id
  await until(async () => (await request("GET", "/v3")).ok, "the record after a restart", 30_000, fixture.signal)
  await delay(3_000, undefined, { signal: fixture.signal })
  assert(!(await plugins()).includes("codenomad.missions"), "A restart does not bring the plugin back")
  assert.equal((await call("GET", "/v3")).missions.length, 4)
  console.log("PASS a restart keeps the Missions in the server")

  // The switch of the application turned the plugin off; now it turns this engine off.
  const turn = async enabled => {
    const reply = await backend.fetch(`/api/workspaces/${workspace}/plugin-controls`, {
      method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({
        location: { directory: fixture.root }, pluginId: "codenomad.missions", scope: "global", enabled, managedBy: "codenomad" }),
    })
    assert(reply.ok, `${reply.status} ${await reply.text()}`)
  }
  await turn(false)
  assert.equal((await request("GET", "/v3")).status, 503)
  await turn(true)
  assert.equal((await read(daily.id)).status, "idle")
  console.log("PASS the application switches the Missions of the server off and on")
})
