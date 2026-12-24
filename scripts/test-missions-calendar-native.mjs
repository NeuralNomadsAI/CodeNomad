// The calendars of the Rust Missions engine against a real OpenCode: launches that repeat in one conversation, launches
// missed while the server was stopped, a single launch, and a launch that waits for a file to change.
import assert from "node:assert/strict"
import { Database } from "bun:sqlite"
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const model = { providerID: "fixture", id: "fixture" }
const schema = readFileSync(path.join(import.meta.dirname, "../crates/codenomad-missions/src/schema.sql"), "utf8")
// Each launch plans one step under the same key and names the same effect, like a daily report.
const work = `const m = await tools.missions.read({})
const step = m.steps.find(step => step.state !== "succeeded")
if (step?.state === "running") return "OK " + (await tools.missions.report({ step: step.key, state: "succeeded", summary: "Sent" })).state
if (step) return "OK " + (await tools.missions.start({ step: step.key, effect: "daily-report" })).state
if (m.steps.length) return "OK " + (await tools.missions.finish({ outcome: "completed", summary: "Sent" })).status
await tools.missions.plan({ set: [{ key: "send-" + Date.now(), title: "Send", role: "r", brief: "b" }] })
return "OK planned"`
let toolCalls = 0, lastToolError = ""

await withCodenomadRs({
  cli: process.argv[2],
  deferBackend: true,
  missions: true,
  prepare: () => ({ update: "disable", snapshots: false }),
  async respond(request) {
    if (!request.stream || !request.tools?.length) return { role: "assistant", content: "Title" }
    const last = request.messages.at(-1)
    const result = last.role === "tool" ? JSON.stringify(last.content) : ""
    if (result.includes("OK ")) return { role: "assistant", content: "Turn done" }
    if (result) { lastToolError = result; await delay(500) }
    return { role: "assistant", tool_calls: [{ index: 0, id: `call_${++toolCalls}`, type: "function",
      function: { name: "execute", arguments: JSON.stringify({ code: work }) } }] }
  },
}, async fixture => {
  const data = path.join(fixture.root, "identity.data")
  mkdirSync(data, { recursive: true })
  const db = new Database(path.join(data, "missions.sqlite"), { create: true })
  try {
    db.exec("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000")
    db.exec("BEGIN IMMEDIATE"); db.exec(schema); db.exec("COMMIT")
    let backend = await fixture.startBackend()
    let workspace = (await backend.openWorkspace()).id
    const create = async (title, trigger, more = {}) => {
      const reply = await backend.fetch(`/api/workspaces/${workspace}/missions/calendars`, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ paused: false, configuration: { title, objective: title, profiles: { coordinator: { model } },
          schedules: [{ id: "rule", enabled: true, name: title, kind: "mission", trigger, ...more }] } }),
      })
      assert(reply.ok, `${title}: ${reply.status} ${await reply.text()}`)
      return db.query("SELECT id FROM mission WHERE title = ?1").get(title).id
    }
    const passes = id => db.query("SELECT started, ended, outcome, trigger_kind AS kind FROM pass WHERE mission = ?1 ORDER BY number").all(id)
    const mission = id => db.query("SELECT status, session FROM mission WHERE id = ?1").get(id)
    const rule = id => db.query("SELECT due, ticks, outcome FROM rule WHERE mission = ?1").get(id)
    const done = async (id, count, wait = 90_000) => {
      await until(() => passes(id).filter(pass => pass.ended).length >= count, `launch ${count}`, wait, fixture.signal)
        .catch(cause => { throw Error(`${JSON.stringify([passes(id), rule(id), mission(id)])}\n${lastToolError.slice(0, 600)}`, { cause }) })
      assert(passes(id).every(pass => pass.kind === "schedule" && (!pass.ended || pass.outcome === "completed")), JSON.stringify(passes(id)))
    }

    const every = 20_000
    const daily = await create("DAILY", { type: "every", every: "20 seconds" })
    assert.deepEqual([mission(daily).status, passes(daily).length], ["idle", 0])
    await done(daily, 2)
    const session = mission(daily).session
    const sent = () => db.query("SELECT count(*) AS n FROM attempt JOIN pass ON pass.id = pass WHERE mission = ?1 AND effect = 'daily-report' AND state = 'succeeded'").get(daily).n
    assert(sent() >= 2, "The same effect happens at each launch")
    console.log(`PASS a Mission launches by itself, ${passes(daily).length} times, and sends its report each time`)

    // Three launches come due while the server is stopped.
    await until(() => mission(daily).status === "idle", "the end of the launch", 60_000, fixture.signal)
    await backend.killServer()
    const before = passes(daily).length, { ticks: looks } = rule(daily)
    await delay(3 * every + 5_000, undefined, { signal: fixture.signal })
    const restarted = Date.now()
    backend = await backend.restart()
    await until(() => rule(daily).ticks > looks, "the late launch", 60_000, fixture.signal)
    const late = rule(daily)
    assert.deepEqual([late.ticks, late.outcome, passes(daily).length], [looks + 1, "fired", before + 1], "One launch for all those missed")
    assert(late.due > restarted, "The next one is ahead")
    await done(daily, before + 2)
    assert.equal(mission(daily).session, session, "Every launch uses the same conversation")
    console.log("PASS launches missed while the server was stopped happen once, without any window")

    workspace = (await backend.openWorkspace()).id
    const once = await create("ONCE", { type: "at", at: new Date(Date.now() + 15_000).toISOString() })
    await done(once, 1)
    await delay(7_000, undefined, { signal: fixture.signal })
    assert.deepEqual([mission(once).status, passes(once).length, rule(once).due], ["completed", 1, null])
    console.log("PASS a single launch happens once, then the Mission takes its result")

    const watched = path.join(fixture.root, "watched.txt")
    writeFileSync(watched, "one")
    const watch = await create("WATCH", { type: "every", every: "5 seconds" },
      { conditions: [{ kind: "files-changed", paths: ["watched.txt"] }] })
    await until(() => rule(watch).ticks >= 3, "three looks", 60_000, fixture.signal)
    assert.deepEqual([rule(watch).outcome, passes(watch).length], ["waiting", 0])
    writeFileSync(watched, "one and two")
    await done(watch, 1)
    const { ticks } = rule(watch)
    await until(() => rule(watch).ticks >= ticks + 3, "three more looks", 60_000, fixture.signal)
    assert.equal(passes(watch).length, 1, "One change, one launch")
    console.log("PASS a Mission that watches a file launches once per change")
  } finally {
    db.close()
  }
})
