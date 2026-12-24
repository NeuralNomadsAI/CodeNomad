// The Missions of CodeNomad 1.x that nobody converted, against a real OpenCode: someone who comes straight from 1.x, with
// projects never opened since or gone, a server killed halfway, then a record made without them by an earlier version.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { setTimeout as delay } from "node:timers/promises"
import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const serverEnv = { CODENOMAD_MISSIONS_ENGINE: "server" }
const calendarCode = "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }"
let cut = false, killed = false, reads = 0, refused
const stableToken = value => createHash("sha256").update(value).digest("hex").slice(0, 24)
const encoded = [..."codenomad.missions"].map(c => c.charCodeAt(0).toString(16).padStart(4, "0")).join("")

await withCodenomadRs({
  cli: process.argv[2],
  plugins: true,
  missions: true,
  deferBackend: true,
  serverEnv,
  prepare: () => ({ update: "disable", snapshots: false, automations: true }),
  // The server dies once the plugin has left, before the record is there.
  async onNativeRequest(request, response, url) {
    if (refused && request.method === "DELETE" && url.pathname.endsWith(refused)) {
      response.writeHead(500, { "content-type": "application/json" }).end("{}")
      return false
    }
    // The private OpenCode reads no project configuration: this is what it answers for one that switches the plugin off.
    const home = url.searchParams.get("location[directory]") ?? ""
    if (url.pathname === "/api/config" && path.basename(home) === "off") {
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify([
        { type: "directory", path: path.join(home, "..", "config") },
        { type: "document", path: path.join(home, ".opencode", "opencode.json"), info: { plugins: ["-codenomad.missions"] } },
      ]))
      return false
    }
    if (killed || request.method !== "GET" || !url.pathname.startsWith("/api/experimental/automation")) return
    if (++reads < 2) return
    const closed = new Promise(resolve => response.once("close", resolve))
    cut = true
    await closed
    return false
  },
  respond: async () => ({ role: "assistant", content: "ok" }),
}, async fixture => {
  serverEnv.CLI_LOG_DESTINATION = path.join(fixture.root, "server.log")
  const log = () => readFileSync(serverEnv.CLI_LOG_DESTINATION, "utf8").split("\n").filter(line => /mission|plugin/i.test(line)).slice(-20).join("\n")
  const database = path.join(fixture.root, "fixture.db")
  const native = async (method, route, directory, body) => {
    const query = directory ? `?${new URLSearchParams({ "location[directory]": directory })}` : ""
    const reply = await fixture.fetchNative(route + query, { method,
      ...(body ? { headers: { "content-type": "application/json" }, body: JSON.stringify(body) } : {}) })
    const answer = await reply.text()
    assert(reply.ok, `${method} ${route}: ${reply.status} ${answer}`)
    return answer ? JSON.parse(answer) : undefined
  }
  const project = async directory => {
    const answer = await native("GET", "/api/location", directory)
    return (answer.data ?? answer).project
  }
  const write = use => {
    const db = new DatabaseSync(database, { timeout: 5_000 })
    try { return use(db) } finally { db.close() }
  }
  const createdAt = Date.now() - 86_400_000
  const seed = ({ id: projectID, canonical }, id, launch = { when: [] }) => write(db => {
    const token = stableToken(`${projectID}\0${canonical}`)
    const put = (key, value) => db.prepare("INSERT INTO kv (key, value, time_created, time_updated) VALUES (?, ?, ?, ?)")
      .run(`plugin:${encoded}:codenomad-missions/${key}`, JSON.stringify(value), createdAt, createdAt)
    const shared = { version: 1, projectID, projectCanonical: canonical, createdAt }
    put(`documents-v1/project/${token}/missions/${id}`, { ...shared, id, revision: 3, state: "running",
      configuration: { title: id, objective: "Old", template: "custom", launch }, history: [] })
    put(`v2/${token}/${id}/evt_001`, { ...shared, id: "evt_001", missionID: id, type: "mission.created", title: id,
      objective: "Old", template: "custom", coordinator: { sessionID: `ses_${id}`, title: id, location: { directory: canonical } } })
  })
  const folder = (name, git) => {
    const directory = path.join(fixture.root, name)
    mkdirSync(directory)
    const identity = ["-c", "user.name=t", "-c", "user.email=t@invalid"]
    if (git) for (const args of [["init", "-q"], [...identity, "commit", "-q", "--allow-empty", "-m", name]]) {
      execFileSync("git", args, { cwd: directory, windowsHide: true })
    }
    return directory
  }

  seed(await project(fixture.root), "msn_open")
  const [closed, plain, gone, calendar] = [folder("closed", true), folder("plain"), folder("gone", true), folder("calendar", true)]
  seed(await project(closed), "msn_closed")
  // OpenCode gave this ID to a folder without a commit.
  seed({ ...await project(plain), id: "global" }, "msn_plain")
  seed(await project(gone), "msn_gone")
  // The user switched the plugin off there: its calendar must not start.
  const off = folder("off", true)
  seed(await project(off), "msn_off", { when: [{ kind: "cron", expression: "0 4 * * *", zone: "UTC" }] })
  // A calendar that never launched, made from a folder inside its project: only its automation names it.
  const inside = path.join(calendar, "inside")
  mkdirSync(inside)
  const owner = await project(calendar)
  const sessionID = `ses_cn_schedule_calendar_${stableToken(`${owner.id}\0${inside}`)}`
  await native("POST", "/api/session", undefined, { id: sessionID, title: "Calendar", location: { directory: inside } })
  // OpenCode refuses a new automation that calls a tool it does not have.
  const automation = async (name, trigger, action) => {
    const rule = await native("POST", "/api/experimental/automation", undefined, { sessionID, name, trigger, action: { type: "code", code: "return" } })
    const { id } = rule.data ?? rule
    write(db => {
      const table = db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE '%automation%'").all()
        .map(({ name }) => name).find(name => db.prepare(`SELECT 1 FROM "${name}" WHERE id = ?`).get(id))
      db.prepare(`UPDATE "${table}" SET action = ? WHERE id = ?`).run(JSON.stringify({ type: "code", ...action }), id)
    })
    return id
  }
  const nightly = await automation("Nightly", { type: "cron", cron: "0 4 * * *", tz: "UTC" },
    { code: calendarCode, args: { calendar: "cal_nightly", title: "Nightly", objective: "Old" } })
  // What looked after `/goal` Missions, calling a tool that is gone.
  const watch = () => automation("codenomad-mission-goal-watchdog", { type: "every", every: "1 minute" },
    { code: "await tools.codenomad.mission_goal_reconcile({}); return null" })
  const automations = async () => (await native("GET", "/api/experimental/automation")).data.map(({ id }) => id)
  const watched = await watch()
  refused = await watch()
  assert.deepEqual((await automations()).sort(), [nightly, watched, refused].sort())
  for (const directory of [closed, plain, gone, off, inside, calendar]) await native("DELETE", "/api/debug/location", directory)
  rmSync(gone, { recursive: true, force: true })

  let backend = await fixture.startBackend()
  await backend.openWorkspace()
  const record = path.join(backend.data, "missions.sqlite")
  const wait = (done, what) => until(done, what, 180_000, fixture.signal).catch(cause => { throw Error(log(), { cause }) })
  await wait(() => cut, "the server halfway")
  assert(!existsSync(record))
  await backend.killServer()
  killed = true
  backend = await backend.restart()
  await backend.openWorkspace()
  await wait(() => existsSync(record), "the switch")
  const missions = () => {
    const db = new DatabaseSync(record, { readOnly: true })
    try { return Object.fromEntries(db.prepare("SELECT title, status FROM mission").all().map(row => [row.title, row.status])) } finally { db.close() }
  }
  const moved = sql => {
    const db = new DatabaseSync(record, { readOnly: true })
    try { return db.prepare(sql).get().value } finally { db.close() }
  }
  const first = missions()
  assert.deepEqual(Object.keys(first).sort(), ["Nightly", "msn_closed", "msn_gone", "msn_off", "msn_open", "msn_plain"], log())
  assert.equal(first.Nightly, "idle", "The calendar waits for its next launch")
  assert.equal(moved("SELECT directory AS value FROM mission WHERE title = 'Nightly'"), calendar)
  assert.equal(first.msn_gone, "paused", "Nothing starts in a folder that is gone")
  assert.equal(first.msn_off, "paused", "Nor where the plugin was switched off")
  assert(log().includes(gone), "The log names the folder that is gone")
  assert.deepEqual((await automations()).sort(), [nightly, refused].sort(), "The Missions do not wait for one that OpenCode keeps")
  console.log("PASS the Missions of CodeNomad 1.x reach the server across a kill, with their projects closed or gone")

  // A record made by a version that left them behind.
  await backend.killServer()
  const done = path.join(backend.data, "missions-1x.done")
  await until(() => {
    try { rmSync(done, { force: true }); return !existsSync(done) } catch { return false }
  }, "the closed files", 10_000, fixture.signal)
  seed(await project(folder("late", true)), "msn_late")
  refused = undefined
  backend = await backend.restart()
  await backend.openWorkspace()
  await wait(() => existsSync(done), "the Missions left behind")
  const second = missions()
  assert.deepEqual(Object.keys(second).sort(), [...Object.keys(first), "msn_late"].sort(), log())
  assert.equal(second.msn_late, "paused", "It does not start by itself")
  assert.deepEqual(await automations(), [nightly], "Only the automation of the user stays")
  console.log("PASS those an earlier version left behind join the others, once and paused")

  // The user removed one since.
  await backend.killServer()
  // Windows can still hold the files of the server that stopped.
  await until(() => {
    const db = new DatabaseSync(record, { timeout: 5_000 })
    try { db.exec("PRAGMA foreign_keys=ON; DELETE FROM mission WHERE id = 'msn_late'"); return true } catch { return false } finally { db.close() }
  }, "the closed record", 10_000, fixture.signal)
  backend = await backend.restart()
  await backend.openWorkspace()
  await delay(5_000, undefined, { signal: fixture.signal })
  assert.equal(missions().msn_late, undefined)
  console.log("PASS a Mission removed since does not come back")
})