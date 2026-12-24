// The Missions of the plugin move to the Rust server against a real OpenCode, while that server is killed twice
// during the switch: a Mission at work ends with the new tools, one that waits for an answer goes on, the others keep
// their state and calendar, documents the plugin itself ignored hold nothing, and nothing of it is left in OpenCode.
// With `broken` after the CLI, the project has a document the plugin cannot read, which makes it refuse every pause.
import assert from "node:assert/strict"
import { existsSync, readFileSync, rmSync } from "node:fs"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const model = { providerID: "fixture", id: "fixture" }
const broken = process.argv[3] === "broken"
const serverEnv = {}
const calls = new Map()
let switched = false, kills = 0, reads = 0, cut = false, refuse = false, toolCalls = 0, lastToolError = ""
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
  plugins: true,
  missions: true,
  deferBackend: true,
  serverEnv,
  // Nobody is there to allow the new tools.
  prepare: () => ({ update: "disable", snapshots: false, automations: true,
    permissions: [{ action: "missions_*", resource: "*", effect: "ask" }] }),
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
  let backend = await fixture.startBackend()
  let workspace = (await backend.openWorkspace()).id
  const record = path.join(backend.data, "missions.sqlite")
  const request = (method, route, body) => backend.fetch(`/api/workspaces/${workspace}/missions${route}`, {
    method, headers: { "content-type": "application/json" }, ...(body ? { body: JSON.stringify(body) } : {}),
  })
  const call = async (method, route, body) => {
    const reply = await request(method, route, body)
    const answer = await reply.text()
    assert(reply.ok, `${method} ${route}: ${reply.status} ${answer}`)
    return JSON.parse(answer)
  }
  const plugins = async () => (await (await fixture.fetchNative(
    `/api/plugin?${new URLSearchParams({ "location[directory]": fixture.root })}`)).json()).data.map(plugin => plugin.id)
  const questions = async () => (await (await fixture.fetchNative(
    `/api/form?${new URLSearchParams({ "location[directory]": fixture.root })}`)).json()).data
  const rules = async () => (await (await fixture.fetchNative("/api/experimental/automation")).json()).data
  const read = async id => (await call("GET", `/v3/${id}`)).mission
  const turns = async sessionID => (await (await fixture.fetchNative(
    `/api/session/${sessionID}/message?type=synthetic&limit=100&order=asc`)).json()).data

  await until(async () => (await request("GET", "/v3")).ok, "the Missions of the plugin", 60_000, fixture.signal)
  const create = (mode, more) => call("POST", "",
    { title: mode, objective: `MODE_${mode}_END`, profiles: { coordinator: { model } }, requestId: `req-${mode}`, ...more })
  const atWork = await create("WORK", { start: true })
  const held = await create("HELD", { start: true })
  const asks = await create("ASK", { start: true })
  await call("POST", "/calendars", { paused: false, configuration: {
    title: "DAILY", objective: "MODE_DAILY_END", profiles: { coordinator: { model } }, schedules: [
      { id: "night", enabled: true, name: "Night", kind: "mission", trigger: { type: "cron", cron: "0 4 * * *", tz: "UTC" } },
    ] } })
  const daily = { missionID: (await call("GET", "/v3")).missions.find(({ mission }) => mission.title === "DAILY").mission.id }
  await until(() => calls.get("WORK") && calls.get("HELD"), "both model calls", 60_000, fixture.signal)
  await call("POST", `/${held.missionID}/control`,
    { requestId: "hold", action: "pause", expectedRevision: (await read(held.missionID)).revision })
  await until(async () => (await rules()).length === 1, "the calendar in OpenCode", 30_000, fixture.signal)
  await until(async () => (await questions()).length === 1, "the question", 30_000, fixture.signal)
  assert.equal((await read(daily.missionID)).status, "idle")
  assert((await plugins()).includes("codenomad.missions"))
  assert(!existsSync(record))

  // What years of use leave in OpenCode: the original of a copied Mission, one under an earlier ID of its project, and
  // one that cannot be read.
  const native = new DatabaseSync(path.join(fixture.root, "fixture.db"), { timeout: 5_000 })
  const row = native.prepare("SELECT * FROM kv WHERE key LIKE ?").get(`%missions-v3/%/${daily.missionID}`)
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
  backend = await backend.restart()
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
  assert((await plugins()).includes("codenomad"), "The other plugin stays")
  assert.deepEqual(await rules(), [], "No calendar of the plugin is left")

  await until(async () => (await read(atWork.missionID)).status === "completed", "the end of the Mission at work", 120_000, fixture.signal)
    .catch(cause => { throw Error(`${toolCalls} tool calls, ${lastToolError.slice(0, 600)}\n${backend.serverOutput().slice(-3_000)}`, { cause }) })
  await until(async () => (await read(asks.missionID)).status === "completed", "the end of the Mission that asked", 120_000, fixture.signal)
    .catch(cause => { throw Error(log(), { cause }) })
  assert.deepEqual(await questions(), [], "A question left open would wait for nobody")
  const told = (await turns(atWork.coordinatorSessionId)).filter(turn => turn.text.includes("your Mission tools changed"))
  assert.equal(told.length, 1, "The agent learns once that its tools changed")
  assert.equal((await read(held.missionID)).status, "paused")
  assert.equal(calls.get("HELD"), 1, "A Mission the user paused stays paused")
  const calendar = await read(daily.missionID)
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
  assert.equal((await read(daily.missionID)).status, "idle")
  console.log("PASS the application switches the Missions of the server off and on")

  // The plugin did not pause its copies.
  if (broken) return
  await backend.killServer()
  // Windows releases the files of a killed process a moment later.
  for (const end of ["", "-wal", "-shm"]) await until(() => {
    try { rmSync(record + end, { force: true }); return true } catch (cause) { if (cause.code !== "EBUSY") throw cause }
  }, "the closed record", 10_000, fixture.signal)
  backend = await backend.restart()
  workspace = (await backend.openWorkspace()).id
  await until(async () => (await request("GET", "/v3")).ok, "the plugin again", 60_000, fixture.signal)
  const back = (await call("GET", "/v3")).missions.map(({ mission }) => mission.status)
  assert.deepEqual(back, ["paused", "paused", "paused", "paused"])
  console.log("PASS without the record, the plugin comes back with its Missions paused")
})
