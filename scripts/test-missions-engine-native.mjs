// The Rust Missions engine against a real OpenCode: the server is killed again and again, around deliveries and at
// random moments. Each stop of the agent must still get exactly one turn, and an agent that works with the Mission tools
// must still do each step once.
import assert from "node:assert/strict"
import { Database } from "bun:sqlite"
import { mkdirSync, readFileSync } from "node:fs"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const model = { providerID: "fixture", id: "fixture" }
const schema = readFileSync(path.join(import.meta.dirname, "../crates/codenomad-missions/src/schema.sql"), "utf8")
const calls = new Map()
let killOnSend = 0
let backend, killTask, dead = false, sends = 0, sendKills = 0
const kill = () => {
  if (dead || !backend) return false
  dead = true
  killTask = backend.killServer()
  killTask.catch(() => {})
  return true
}

// An agent that decides from the Mission alone, as one that lost the answer to its last call must.
const work = `const m = await tools.missions.read({})
if (!m.steps.length) {
  await tools.missions.plan({ set: [
    { key: "review", title: "Review", role: "r", brief: "b", stage: "review", blocked_by: ["fix"] },
    { key: "fix", title: "Fix", role: "r", brief: "b", stage: "fix" },
  ] })
  return "OK planned"
}
const at = state => m.steps.find(step => step.state === state)?.key
if (at("running")) return "OK " + (await tools.missions.report({ step: at("running"), state: "succeeded", summary: "Done" })).state
if (at("ready")) return "OK " + (await tools.missions.start({ step: at("ready") })).state
return "OK " + (await tools.missions.finish({ outcome: "completed", summary: "Done" })).status`
let toolCalls = 0, toolErrors = 0, lastToolError = ""

await withCodenomadRs({
  cli: process.argv[2],
  deferBackend: true,
  prepare: () => ({ update: "disable", snapshots: false }),
  observeNativeRequest(method, route) {
    if (method !== "POST" || !route.endsWith("/synthetic")) return
    sends++
    if (killOnSend > 0 && kill()) { killOnSend--; sendKills++ }
  },
  async respond(request, _kind, response) {
    const mode = request.stream && request.tools?.length && /MODE_(\w+?)_END/.exec(JSON.stringify(request.messages))?.[1]
    if (!mode) return { role: "assistant", content: "Title" }
    calls.set(mode, (calls.get(mode) ?? 0) + 1)
    if (mode === "FAIL") {
      response.writeHead(400, { "content-type": "application/json" })
      response.end('{"error":{"message":"fixture failure","type":"fixture_error"}}')
      return
    }
    if (mode === "WORK") {
      const last = request.messages.at(-1)
      const result = last.role === "tool" ? JSON.stringify(last.content) : ""
      if (result.includes("OK ")) return { role: "assistant", content: "Turn done" }
      // The server is down or its tools are not back yet: try again.
      if (result) { toolErrors++; lastToolError = result; await delay(500) }
      return { role: "assistant", tool_calls: [{ index: 0, id: `call_${++toolCalls}`, type: "function",
        function: { name: "execute", arguments: JSON.stringify({ code: work }) } }] }
    }
    if (mode === "STOP") await new Promise(resolve => response.once("close", resolve))
    else await delay(400)
    return { role: "assistant", content: `Turn ${calls.get(mode)}` }
  },
}, async fixture => {
  const data = path.join(fixture.root, "identity.data")
  mkdirSync(data, { recursive: true })
  const db = new Database(path.join(data, "missions.sqlite"), { create: true })
  try {
  db.exec("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000")
  db.exec("BEGIN IMMEDIATE"); db.exec(schema); db.exec("COMMIT")
  backend = await fixture.startBackend()
  assert.equal(backend.data, data)
  await backend.openWorkspace()
  const start = async mode => {
    const now = Date.now()
    db.query(`INSERT INTO mission (id, project, title, objective, notes, playbook, profiles, directory, status, created, updated)
      VALUES (?1, 'p', ?1, ?2, '', '', ?3, ?4, 'running', ?5, ?5)`)
      .run(`msn_${mode}`, `MODE_${mode}_END`, JSON.stringify({ coordinator: { model } }), fixture.root, now)
    db.query("INSERT INTO pass (id, mission, number, trigger_kind, started) VALUES (?1, ?2, 1, 'manual', ?3)")
      .run(`run_${mode}`, `msn_${mode}`, now)
    const session = () => db.query("SELECT session FROM mission WHERE id = ?1").get(`msn_${mode}`).session
    return mode === "KILL" ? session : await until(session, "the conversation", 30_000, fixture.signal)
  }
  const paused = mode => db.query("SELECT paused FROM pass WHERE id = ?1").get(`run_${mode}`).paused
  const turns = async sessionID => (await (await fixture.fetchNative(
    `/api/session/${sessionID}/message?type=synthetic&limit=100&order=asc`)).json()).data
  const restart = async () => {
    await killTask
    killTask = undefined
    backend = await backend.restart()
    await backend.openWorkspace()
    dead = false
  }

  const killed = await start("KILL")
  killOnSend = 2
  let kills = 0
  const end = Date.now() + 240_000
  while (!paused("KILL")) {
    assert(Date.now() < end, "The Mission never reached its fifth turn")
    await delay(1_000 + Math.random() * 5_000, undefined, { signal: fixture.signal })
    if (!dead && kills < 8 && kill()) kills++
    if (dead) await restart()
  }
  if (dead) await restart()
  killOnSend = 0
  const delivered = await turns(killed())
  const sessions = (await (await fixture.fetchNative("/api/session?limit=100")).json()).data
  assert.equal(sessions.filter(session => session.title === "msn_KILL").length, 1, "One conversation per launch")
  const unconfirmed = db.query("SELECT count(*) AS n FROM turn WHERE pass = 'run_KILL' AND sent IS NULL").get().n
  assert.equal(paused("KILL"), "stalled")
  assert.equal(sendKills, 2, "Expected both in-flight send kills to fire")
  assert.equal(new Set(delivered.map(turn => turn.id)).size, delivered.length)
  // A turn whose answer was lost stays unconfirmed and does not count as stalled.
  assert(unconfirmed <= sendKills + kills, `${unconfirmed} unconfirmed after ${sendKills + kills} kills`)
  assert(delivered.length >= 5 && delivered.length <= 5 + unconfirmed, `${delivered.length} turns (${unconfirmed} unconfirmed)`)
  assert.equal(calls.get("KILL"), delivered.length, "One model call per turn")
  assert.equal(delivered.filter(turn => turn.text.includes("MODE_KILL_END")).length, 1, "One opening")
  assert.deepEqual(delivered.map(turn => turn.metadata?.missionID), delivered.map(() => "msn_KILL"))
  console.log(`PASS ${kills} random kills and ${sendKills} during a send: ${sends} sends, ${delivered.length} turns, none lost or repeated`)

  await start("WORK")
  const status = () => db.query("SELECT status FROM mission WHERE id = 'msn_WORK'").get().status
  kills = 0
  const workEnd = Date.now() + 240_000
  while (status() === "running") {
    assert(Date.now() < workEnd, `The Mission never ended: ${toolCalls} calls, ${toolErrors} errors, ${lastToolError.slice(0, 600)}`)
    await delay(500 + Math.random() * 6_000, undefined, { signal: fixture.signal })
    if (status() === "running" && kills < 5 && kill()) { kills++; await restart() }
  }
  assert.equal(status(), "completed")
  assert.deepEqual(db.query("SELECT step, number, state FROM attempt ORDER BY id").all().map(row => Object.values(row)),
    [["fix", 1, "succeeded"], ["review", 1, "succeeded"]])
  await delay(1_000)
  const ended = calls.get("WORK")
  await delay(7_000, undefined, { signal: fixture.signal })
  assert.equal(calls.get("WORK"), ended, "A finished Mission gets no turn")
  console.log(`PASS a Mission planned, done and ended with its tools across ${kills} kills: ${toolCalls} calls, ${toolErrors} retried`)

  const interrupted = await start("STOP")
  await until(() => calls.get("STOP"), "the model call", 15_000, fixture.signal)
  await fixture.client.session.interrupt({ sessionID: interrupted })
  const failed = await start("FAIL")
  await until(() => paused("STOP") && paused("FAIL"), "both pauses", 30_000, fixture.signal)
  assert.deepEqual([paused("STOP"), paused("FAIL")], ["interrupted", "failed"])
  assert.deepEqual([(await turns(interrupted)).length, (await turns(failed)).length], [1, 1])
  console.log("PASS an interrupted or failed agent pauses its Mission and gets no other turn")
  } finally {
    killOnSend = 0
    try {
      await killTask
    } finally {
      db.close()
    }
  }
})
