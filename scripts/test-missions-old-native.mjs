// Someone who comes straight from CodeNomad 1.x, against a real OpenCode: only the plugin converts those Missions, when
// their project opens. The Rust server must have it convert all of them before it leaves, projects still closed included.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { projectTokenFor, stableToken } from "../packages/opencode-plugins/src/missions-v3/schema.ts"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const serverEnv = { CODENOMAD_MISSIONS_ENGINE: "server" }
const calendarCode = "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }"
const encoded = [..."codenomad.missions"].map(c => c.charCodeAt(0).toString(16).padStart(4, "0")).join("")

await withCodenomadRs({
  cli: process.argv[2],
  plugins: true,
  missions: true,
  deferBackend: true,
  serverEnv,
  prepare: () => ({ update: "disable", snapshots: false, automations: true }),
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
  const seed = ({ id: projectID, canonical }, id) => write(db => {
    const token = projectTokenFor(projectID, canonical)
    const put = (key, value) => db.prepare("INSERT INTO kv (key, value, time_created, time_updated) VALUES (?, ?, ?, ?)")
      .run(`plugin:${encoded}:codenomad-missions/${key}`, JSON.stringify(value), createdAt, createdAt)
    const shared = { version: 1, projectID, projectCanonical: canonical, createdAt }
    put(`documents-v1/project/${token}/missions/${id}`, { ...shared, id, revision: 3, state: "running",
      configuration: { title: id, objective: "Old", template: "custom", launch: { when: [] } }, history: [] })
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
  // A calendar that never launched: only its automation names the project.
  const owner = await project(calendar)
  const sessionID = `ses_cn_schedule_calendar_${stableToken(`${owner.id}\0${owner.canonical}`)}`
  await native("POST", "/api/session", undefined, { id: sessionID, title: "Calendar", location: { directory: calendar } })
  const rule = (await native("POST", "/api/experimental/automation", undefined, { sessionID, name: "Nightly",
    trigger: { type: "cron", cron: "0 4 * * *", tz: "UTC" }, action: { type: "code", code: "return" } }))
  const ruleID = (rule.data ?? rule).id
  write(db => {
    const table = db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE '%automation%'").all()
      .map(({ name }) => name).find(name => db.prepare(`SELECT 1 FROM "${name}" WHERE id = ?`).get(ruleID))
    db.prepare(`UPDATE "${table}" SET action = ? WHERE id = ?`).run(
      JSON.stringify({ type: "code", code: calendarCode, args: { calendar: "cal_nightly", title: "Nightly", objective: "Old" } }), ruleID)
  })
  for (const directory of [closed, plain, gone, calendar]) await native("DELETE", "/api/debug/location", directory)
  rmSync(gone, { recursive: true, force: true })

  const backend = await fixture.startBackend()
  await backend.openWorkspace()
  const record = path.join(backend.data, "missions.sqlite")
  await until(() => existsSync(record), "the switch", 180_000, fixture.signal).catch(cause => { throw Error(log(), { cause }) })
  const moved = new DatabaseSync(record, { readOnly: true })
  const missions = moved.prepare("SELECT id, title, status FROM mission ORDER BY title").all()
  moved.close()
  assert.deepEqual(missions.map(({ title }) => title), ["Nightly", "msn_closed", "msn_open", "msn_plain"], log())
  assert.equal(missions[0].status, "idle", "The calendar waits for its next launch")
  console.log("PASS the Missions of CodeNomad 1.x reach the server, those of projects still closed included")
})
