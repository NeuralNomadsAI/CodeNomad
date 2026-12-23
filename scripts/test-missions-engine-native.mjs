// The Rust Missions engine against a real OpenCode: the server is killed again and again, around deliveries and at
// random moments. Missions start and are controlled through the routes of the application. Each stop of the agent must
// still get exactly one turn, and an agent that works with the Mission tools must still do each step once.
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
// A parent that leaves its only step to a sub-Mission, and ends its turn while that one runs.
const parent = `const m = await tools.missions.read({})
const step = m.steps[0]
if (!step) {
  await tools.missions.plan({ set: [{ key: "part", title: "PART", brief: "MODE_PART_END", playbook: "custom" }] })
  await tools.missions.start({ step: "part" })
  return "OK started"
}
if (step.state === "running") return "OK waiting"
return "OK " + (await tools.missions.finish({ outcome: "completed", summary: step.attempt.summary })).status`
const codes = { WORK: work, CLOSED: work, PARENT: parent, SHARE: `return "OK " + (await tools.missions.finish({ outcome: "completed", summary: "S" })).status`, PART: `return "OK " + (await tools.missions.finish({ outcome: "completed", summary: "RESULT" })).status` }
let killedCall = false, toolCalls = 0, toolErrors = 0, lastToolError = ""

await withCodenomadRs({
  cli: process.argv[2],
  deferBackend: true,
  missions: true,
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
    if (["PART", "SHARE"].includes(mode) && calls.get(mode) === 1) {
      await new Promise(resolve => response.once("close", resolve))
      return { role: "assistant", content: "" }
    }
    if (codes[mode]) {
      const last = request.messages.at(-1)
      const result = last.role === "tool" ? JSON.stringify(last.content) : ""
      if (result.includes("OK ")) return { role: "assistant", content: "Turn done" }
      // The server is down or its tools are not back yet: try again.
      if (result) { toolErrors++; lastToolError = result; await delay(500) }
      // This call finds no server.
      if (mode === "WORK" && !killedCall && toolCalls >= 2) killedCall = kill()
      return { role: "assistant", tool_calls: [{ index: 0, id: `call_${++toolCalls}`, type: "function",
        function: { name: "execute", arguments: JSON.stringify({ code: codes[mode] }) } }] }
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
  let workspace = (await backend.openWorkspace()).id
  const ids = {}
  const call = async (method, route, body) => {
    const reply = await backend.fetch(`/api/workspaces/${workspace}/missions${route}`, {
      method, headers: { "content-type": "application/json" }, ...(body ? { body: JSON.stringify(body) } : {}),
    })
    const answer = await reply.text()
    assert(reply.ok, `${method} ${route}: ${reply.status} ${answer}`)
    return JSON.parse(answer)
  }
  const start = async (mode, title = mode, session) => {
    const body = { title, objective: `MODE_${mode}_END`, profiles: { coordinator: { model } }, start: true, requestId: `req-${title}`,
      ...(session && { coordinatorSessionId: session }) }
    const created = await call("POST", "", body)
    ids[title] = created.missionID
    return created.coordinatorSessionId
  }
  const read = async mode => (await call("GET", `/v3/${ids[mode]}`)).mission
  const control = async (mode, action) => {
    const { revision } = await read(mode)
    return call("POST", `/${ids[mode]}/control`, { requestId: `${action}-${mode}`, action, expectedRevision: revision })
  }
  const paused = mode => db.query("SELECT paused FROM pass WHERE mission = ?1").get(ids[mode]).paused
  const turns = async sessionID => (await (await fixture.fetchNative(
    `/api/session/${sessionID}/message?type=synthetic&limit=100&order=asc`)).json()).data ?? [] // Not created yet.
  const restart = async () => {
    await killTask
    killTask = undefined
    backend = await backend.restart()
    workspace = (await backend.openWorkspace()).id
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
  const delivered = await turns(killed)
  const sessions = (await (await fixture.fetchNative("/api/session?limit=100")).json()).data
  assert.equal(sessions.filter(session => session.title === "KILL").length, 1, "One conversation per launch")
  const unconfirmed = db.query("SELECT count(*) AS n FROM turn WHERE sent IS NULL").get().n
  assert.equal(paused("KILL"), "stalled")
  assert.equal(sendKills, 2, "Expected both in-flight send kills to fire")
  assert.equal(new Set(delivered.map(turn => turn.id)).size, delivered.length)
  // A turn whose answer was lost stays unconfirmed and does not count as stalled.
  assert(unconfirmed <= sendKills + kills, `${unconfirmed} unconfirmed after ${sendKills + kills} kills`)
  assert(delivered.length >= 5 && delivered.length <= 5 + unconfirmed, `${delivered.length} turns (${unconfirmed} unconfirmed)`)
  assert.equal(calls.get("KILL"), delivered.length, "One model call per turn")
  assert.equal(delivered.filter(turn => turn.text.includes("you coordinate it")).length, 1, "One opening")
  assert.deepEqual(delivered.map(turn => turn.metadata?.missionID), delivered.map(() => ids.KILL))
  console.log(`PASS ${kills} random kills and ${sendKills} during a send: ${sends} sends, ${delivered.length} turns, none lost or repeated`)

  const worked = await start("WORK")
  const status = () => db.query("SELECT status FROM mission WHERE id = ?1").get(ids.WORK).status
  kills = 0
  const workEnd = Date.now() + 240_000
  while (status() === "running") {
    assert(Date.now() < workEnd, `The Mission never ended: ${toolCalls} calls, ${toolErrors} errors, ${lastToolError.slice(0, 600)}`)
    await delay(500 + Math.random() * 6_000, undefined, { signal: fixture.signal })
    if (status() === "running" && kills < 5 && kill()) kills++
    if (dead) await restart()
  }
  assert(killedCall && toolErrors > 0, `A call without a server: ${killedCall}, ${toolErrors} errors`)
  assert.equal(status(), "completed")
  assert.deepEqual(db.query("SELECT step, number, state FROM attempt ORDER BY id").all().map(row => Object.values(row)),
    [["fix", 1, "succeeded"], ["review", 1, "succeeded"]])
  await delay(1_000)
  const ended = calls.get("WORK")
  await delay(7_000, undefined, { signal: fixture.signal })
  assert.equal(calls.get("WORK"), ended, "A finished Mission gets no turn")
  const instructions = async sessionID => (await (await fixture.fetchNative(
    `/api/experimental/session/${sessionID}/instructions/entries`)).json()).data.map(entry => entry.key)
  assert(!(await instructions(worked)).includes("missions"), "A finished Mission leaves its conversation")
  assert((await instructions(killed)).includes("missions"), "A paused Mission keeps its instructions")
  const done = await read("WORK")
  assert.deepEqual([done.status, done.nodes.map(node => [node.key, node.status, node.stage])],
    ["completed", [["review", "completed", "review"], ["fix", "completed", "fix"]]])
  console.log(`PASS a Mission planned, done and ended with its tools across ${kills} kills: ${toolCalls} calls, ${toolErrors} retried`)

  const interrupted = await start("STOP")
  await until(() => calls.get("STOP"), "the model call", 15_000, fixture.signal)
  await fixture.client.session.interrupt({ sessionID: interrupted })
  const failed = await start("FAIL")
  await until(() => paused("STOP"), "the pause", 30_000, fixture.signal)
  assert.equal(paused("STOP"), "interrupted")
  await until(async () => (await turns(failed)).length === 2, "the turn after a failure", 120_000, fixture.signal)
  assert(!paused("FAIL"), "A failed turn is tried again")
  assert.equal((await turns(interrupted)).length, 1)
  console.log("PASS an interrupted agent pauses its Mission, a failed one gets another turn later")

  await control("STOP", "resume")
  await until(() => calls.get("STOP") === 2, "the turn after the resume", 30_000, fixture.signal)
  const { mission } = await control("STOP", "pause")
  assert.equal(mission.runState, "paused")
  const active = async () => (await (await fixture.fetchNative("/api/session/active")).json()).data
  await until(async () => !(interrupted in await active()), "the interruption", 15_000, fixture.signal)
  await delay(7_000, undefined, { signal: fixture.signal })
  assert.deepEqual([paused("STOP"), calls.get("STOP")], ["user", 2])
  await call("DELETE", `/${ids.STOP}`, { requestId: "delete-STOP", expectedRevision: (await read("STOP")).revision, deleteManagedSessions: true })
  assert.equal((await fixture.fetchNative(`/api/session/${interrupted}`)).status, 404)
  const { missions } = await call("GET", "/v3")
  assert.deepEqual(missions.map(item => item.mission.title).sort(), ["FAIL", "KILL", "WORK"])
  console.log("PASS the application resumes, pauses and deletes a Mission with its conversation")

  // The server dies between the pause of the parent and the interruption of its part.
  const above = await start("PARENT")
  await until(() => calls.get("PART"), "the sub-Mission", 60_000, fixture.signal)
  const part = db.query("SELECT id, session FROM mission WHERE parent = ?1").get(ids.PARENT)
  await until(async () => !(above in await active()), "the end of the parent's turn", 30_000, fixture.signal)
  await delay(7_000, undefined, { signal: fixture.signal })
  assert.equal((await turns(above)).length, 1, "A parent that waits gets no turn")
  await control("PARENT", "pause")
  kill()
  await restart()
  await until(async () => !(part.session in await active()), "the interruption of the part", 30_000, fixture.signal)
  assert.equal(db.query("SELECT paused FROM pass WHERE mission = ?1").get(part.id).paused, "parent")
  await control("PARENT", "resume")
  const statusOf = id => db.query("SELECT status FROM mission WHERE id = ?1").get(id).status
  await until(() => statusOf(ids.PARENT) === "completed", "the result of the parent", 90_000, fixture.signal)
  assert.equal(statusOf(part.id), "completed")
  const told = await read("PARENT")
  assert.deepEqual([told.summary, told.nodes[0].status, told.nodes[0].childMissionID, told.nodes[0].sessionID],
    ["RESULT", "completed", part.id, part.session])
  const parentTurns = (await turns(above)).length
  assert(parentTurns <= 3, `${parentTurns} turns for the parent`)
  assert.equal((await turns(part.session)).length, 2)
  console.log("PASS a sub-Mission pauses and resumes with its parent, then gives it its result")

  // The second one waits while the first works, and touches nothing of it.
  const shared = await start("SHARE", "ONE")
  await until(() => calls.get("SHARE"), "the work of the first Mission", 30_000, fixture.signal)
  await start("SHARE", "TWO", shared)
  await control("TWO", "pause")
  await control("TWO", "resume")
  await delay(7_000, undefined, { signal: fixture.signal })
  assert(shared in await active(), "Pausing the Mission that waits leaves the other at work")
  assert.equal((await turns(shared)).length, 1, "One Mission at a time")
  await control("ONE", "pause")
  await until(() => statusOf(ids.TWO) === "completed", "the end of the second Mission", 60_000, fixture.signal)
  assert.deepEqual([statusOf(ids.ONE), paused("ONE")], ["paused", "user"])
  assert((await instructions(shared)).includes("missions"), "The first Mission is still open")
  await control("ONE", "resume")
  await until(() => statusOf(ids.ONE) === "completed", "the end of the first Mission", 60_000, fixture.signal)
  assert.deepEqual((await turns(shared)).map(turn => turn.metadata?.missionID), [ids.ONE, ids.TWO, ids.ONE])
  console.log("PASS two Missions take turns in one conversation")

  await start("CLOSED")
  await until(() => calls.get("CLOSED"), "the model call", 30_000, fixture.signal)
  await backend.killServer()
  backend = await backend.restart()
  await until(() => statusOf(ids.CLOSED) === "completed", "the end without any window", 120_000, fixture.signal)
  console.log("PASS a Mission goes on after a restart that opens no project")
  } finally {
    killOnSend = 0
    try {
      await killTask
    } finally {
      db.close()
    }
  }
})
