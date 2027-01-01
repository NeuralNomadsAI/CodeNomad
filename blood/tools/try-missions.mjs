// The record of the Missions, both ways: the Rust server writes Missions in every state and is killed, the Blood server
// reads that record, goes on and is killed, then the Rust server reads it and ends them. A private OpenCode and a
// scripted model on this machine; nothing of the user's is read.
// Both servers must give the same answers about the same record, and no turn may be lost or sent twice.
// Usage, with the Bun of scripts/setup-opencode-bun.ps1 after `bun install --frozen-lockfile --ignore-scripts`:
//   RUNE_SERVER_EXE=<codenomad-rs> BLOOD_SERVER_EXE=<blood server> CODENOMAD_NATIVE_CLI_ROOT=<private OpenCode install>
//   bun blood/tools/try-missions.mjs <opencode executable> [folder for the record and the answers]
// Without BLOOD_SERVER_EXE it stops once the record and the answers of the Rust server are saved.
import assert from "node:assert/strict"
import { Database } from "bun:sqlite"
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "../../scripts/codenomad-rs-native.mjs"

const [cli, save] = process.argv.slice(2)
const { RUNE_SERVER_EXE: rust, BLOOD_SERVER_EXE: blood } = process.env
assert(rust, "Set RUNE_SERVER_EXE")
// The harness starts one executable: each server takes that place in turn, while none runs.
const place = mkdtempSync(path.join(tmpdir(), "cn-server-"))
const executable = path.join(place, "server.exe")
const use = async server => {
  // Windows keeps the file of a killed process for a moment.
  for (let left = 40; ; left--) try { return copyFileSync(server, executable) } catch (error) { if (!left) throw error; await delay(250) }
}
await use(rust)
process.env.RUNE_SERVER_EXE = executable

const model = { providerID: "fixture", id: "fixture" }
const schema = readFileSync(path.join(import.meta.dirname, "../../crates/codenomad-missions/src/schema.sql"), "utf8")
const WORDS = "Été à Zürich — 日本語 🚀 \"quoted\" \\ back\tslash\n\nsecond paragraph <b>&amp;</b> \u2028 end"
const NAME = [...WORDS].slice(0, 20).join("")

// An agent that decides from the Mission alone. `HOLD` keeps its turn open until `release`.
const codes = {
  STEPS: `const m = await tools.missions.read({})
const set = (...steps) => tools.missions.plan({ set: steps.map(step => ({ role: "builder", brief: ${JSON.stringify(WORDS)}, ...step })) })
if (!m.steps.length) {
  await set({ key: "a", title: "Étape A", stage: "build", round: 1 }, { key: "b", title: "B", stage: "build", round: 1, blocked_by: ["a"] },
    { key: "c", title: "C" }, { key: "d", title: "D", stage: "build", round: 2, blocked_by: ["b"] })
  await tools.missions.plan({ retire: ["c"], set: [{ key: "a", title: "Étape A, changed" }], reason: "No longer useful" })
  await tools.missions.start({ step: "a" })
  await tools.missions.report({ step: "a", state: "succeeded", verdict: "pass", summary: ${JSON.stringify(WORDS)},
    evidence: ["cargo test", "https://example.com/?a=1&b=é"], artifact: { count: 3, ratio: 0.1, big: 9007199254740991, none: null, list: [1, "deux", { deep: true }], empty: {} } })
  await tools.missions.start({ step: "b", effect: "publish" })
  await tools.missions.report({ step: "b", state: "unconfirmed", summary: "No answer" })
  await tools.missions.report({ step: "b", state: "failed", summary: "It did not happen" })
  for (const more of [2, 3, 4]) {
    await tools.missions.start({ step: "b", effect: "publish" })
    await tools.missions.report({ step: "b", state: "failed", summary: "Failed again " + more })
  }
  await tools.missions.start({ step: "b", effect: "publish" })
  return "HOLD"
}
const at = state => m.steps.find(step => step.state === state)?.key
if (at("running")) return "OK " + (await tools.missions.report({ step: at("running"), state: "succeeded", summary: "Done" })).state
if (at("ready")) return "OK " + (await tools.missions.start({ step: at("ready") })).state
return "OK " + (await tools.missions.finish({ outcome: "completed", summary: "All done" })).status`,
  PARENT: `const m = await tools.missions.read({})
const step = m.steps[0]
if (!step) {
  await tools.missions.plan({ set: [{ key: "part", title: "PART", brief: "MODE_PART_END", playbook: "custom" }] })
  await tools.missions.start({ step: "part" })
  return "OK started"
}
if (step.state === "running") return "OK waiting"
return "OK " + (await tools.missions.finish({ outcome: "completed", summary: step.attempt.summary })).status`,
  PART: `const m = await tools.missions.read({})
if (!m.steps.length) { await tools.missions.plan({ set: [{ key: "x", title: "X", role: "r", brief: "b" }] }); return "HOLD" }
return "OK " + (await tools.missions.finish({ outcome: "failed", summary: "RESULT" })).status`,
  DONE: `return "OK " + (await tools.missions.finish({ outcome: "completed", summary: ${JSON.stringify(WORDS)} })).status`,
  BROKEN: `return "OK " + (await tools.missions.finish({ outcome: "failed", summary: "Nothing worked" })).status`,
  AGAIN: `return "OK " + (await tools.missions.finish({ outcome: "completed", summary: "Found again" })).status`,
  LOST: `return "OK " + (await tools.missions.finish({ outcome: "completed", summary: "Found again" })).status`,
}
codes.NEXT = codes.STEPS
const calls = new Map()
const sends = new Map()
let backend, frozen = false, killOnSend = false, killing, toolCalls = 0, lastToolError = ""
const released = Promise.withResolvers()
const wait = response => Promise.race([released.promise, new Promise(resolve => response.once("close", resolve))])

try { await withCodenomadRs({
  cli, deferBackend: true, missions: true,
  prepare: () => ({ update: "disable", snapshots: false }),
  // A frozen server can read, but learns nothing of the conversations and changes nothing: the record stays as it is.
  rejectNativeRequest: (method, route) => frozen && (method !== "GET" || /\/(message|history|context)/.test(route)),
  observeNativeRequest(method, route) {
    if (method !== "POST" || !route.endsWith("/synthetic")) return
    sends.set(route, (sends.get(route) ?? 0) + 1)
    if (killOnSend) { killOnSend = false; killing = backend.killServer() }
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
    if (["PAUSED", "INTERRUPTED", "STOPPED", "LOST"].includes(mode)) await wait(response)
    if (codes[mode]) {
      const last = request.messages.at(-1)
      const result = last.role === "tool" ? JSON.stringify(last.content) : ""
      if (result.includes("HOLD")) await wait(response)
      if (/OK |HOLD/.test(result)) return { role: "assistant", content: "Turn done" }
      if (result) { lastToolError = result; await delay(500) }
      return { role: "assistant", tool_calls: [{ index: 0, id: `call_${++toolCalls}`, type: "function",
        function: { name: "execute", arguments: JSON.stringify({ code: codes[mode] }) } }] }
    }
    return { role: "assistant", content: `Turn ${calls.get(mode)}` }
  },
}, async fixture => {
  const data = path.join(fixture.root, "identity.data")
  mkdirSync(data, { recursive: true })
  const db = new Database(path.join(data, "missions.sqlite"), { create: true })
  try {
    db.exec("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000")
    db.exec("BEGIN IMMEDIATE"); db.exec(schema); db.exec("COMMIT")
    let workspace
    const start = async server => {
      await use(server)
      process.env.CODENOMAD_FIXTURE_SERVER = server === blood ? path.join(import.meta.dirname, "fixture-server.mjs") : ""
      backend = backend ? await backend.restart() : await fixture.startBackend()
      assert.equal(backend.data, data)
      workspace = (await backend.openWorkspace()).id
    }
    const ask = async (method, route, body) => {
      const reply = await backend.fetch(route.startsWith("/api") ? route : `/api/workspaces/${workspace}/missions${route}`, {
        method, headers: { "content-type": "application/json" }, ...(body ? { body: JSON.stringify(body) } : {}) })
      const answer = await reply.text()
      return { status: reply.status, body: answer.startsWith("{") || answer.startsWith("[") ? JSON.parse(answer) : answer }
    }
    const call = async (...of) => {
      const { status, body } = await ask(...of)
      assert(status < 300, `${of[0]} ${of[1]}: ${status} ${JSON.stringify(body)}`)
      return body
    }
    const wanted = (check, label, ms = 60_000) => until(check, label, ms, fixture.signal)
      .catch(cause => { throw Error(`${label}\n${lastToolError.slice(0, 800)}\n${backend.backendLog().slice(-3000)}`, { cause }) })
    const ids = {}
    const create = async (mode, more = {}) => {
      const body = { title: mode, objective: `MODE_${mode}_END`, profiles: { coordinator: { model } }, start: true, requestId: `req-${mode}`, ...more }
      ids[mode] = (await call("POST", "", body)).missionID
    }
    const read = async mode => (await call("GET", `/v3/${ids[mode]}`)).mission
    const control = async (mode, action) => call("POST", `/${ids[mode]}/control`,
      { requestId: `${action}-${mode}`, action, expectedRevision: (await read(mode)).revision })
    const one = (sql, ...of) => db.query(sql).get(...of)
    const statusOf = mode => one("SELECT status FROM mission WHERE id = ?1", ids[mode]).status
    const paused = mode => one("SELECT paused FROM pass WHERE mission = ?1 ORDER BY number DESC", ids[mode])?.paused
    const sessionOf = mode => one("SELECT session FROM mission WHERE id = ?1", ids[mode]).session

    // ---- The Rust server writes.
    await start(rust)
    ids.DRAFT = (await call("POST", "/v3", { title: NAME, objective: WORDS.repeat(40), notes: WORDS, template: "debug", start: false,
      profiles: { coordinator: { agent: "build", model: { ...model, variant: "high" } }, roles: { "diagnostician": { model } } } })).id
    await call("PATCH", `/v3/${ids.DRAFT}`, { notes: "Changed", profileChoices: { coordinator: { model }, roles: {} } })
    for (const mode of ["DONE", "BROKEN", "STEPS", "PARENT", "PAUSED", "INTERRUPTED", "STOPPED", "FAIL", "STALLED"]) await create(mode)
    await create("GONE", { start: false })
    await call("DELETE", `/v3/${ids.GONE}`)
    await wanted(() => calls.get("PAUSED"), "the turn to pause"); await control("PAUSED", "pause")
    await wanted(() => calls.get("STOPPED"), "the turn to stop"); await control("STOPPED", "stop")
    await wanted(() => calls.get("INTERRUPTED"), "the turn to interrupt")
    await fixture.client.session.interrupt({ sessionID: sessionOf("INTERRUPTED") })
    const calendar = async (title, trigger, more = {}) => {
      await call("POST", "/calendars", { paused: false, configuration: { title, objective: `MODE_${title}_END`, profiles: { coordinator: { model } },
        schedules: [{ id: `rule-${title}`, enabled: true, name: NAME, kind: "mission", trigger, ...more }] } })
      ids[title] = one("SELECT id FROM mission WHERE title = ?1", title).id
    }
    await calendar("CRON", { type: "cron", cron: `30 ${(new Date().getUTCHours() + 12) % 24} * * *`, tz: "Europe/Paris" })
    await calendar("ONCE", { type: "at", at: new Date(Date.now() + 86_400_000).toISOString() })
    await calendar("DAILY", { type: "every", every: "1 day" })
    await control("DAILY", "start")
    writeFileSync(path.join(fixture.root, "watched.txt"), "one")
    await calendar("WATCH", { type: "every", every: "5 seconds" }, { conditions: [{ kind: "files-changed", paths: ["watched.txt"] }] })
    await wanted(() => one("SELECT ticks FROM rule WHERE mission = ?1", ids.WATCH).ticks >= 2, "two looks")
    // Kept with what it saw, for a day that is not the one of this run.
    await call("PATCH", `/v3/${ids.WATCH}`, { scheduleEnabled: false })
    await wanted(() => statusOf("DONE") === "completed" && statusOf("BROKEN") === "failed", "the ends")
    await wanted(() => one("SELECT count(*) AS n FROM attempt WHERE step = 'b'").n === 5, "the fifth attempt")
    await wanted(() => calls.get("PART") >= 2, "the sub-Mission at work")
    await wanted(() => paused("INTERRUPTED") && paused("STALLED"), "the pauses", 180_000)
    await wanted(() => calls.get("FAIL") >= 2, "a turn after a failure", 120_000)
    await delay(3_500)
    killOnSend = true
    await create("LOST")
    await wanted(() => killing !== undefined, "the send that kills the server")
    await killing
    ids.PART = one("SELECT id FROM mission WHERE parent = ?1", ids.PARENT).id
    const modes = Object.keys(ids).filter(mode => mode !== "GONE")
    console.log(`PASS ${modes.length} Missions written by the Rust server, killed during a send:`,
      Object.fromEntries(modes.map(mode => [mode, [statusOf(mode), paused(mode)].filter(Boolean).join(" ")])))

    // ---- What a server says of a record it cannot change.
    const tables = () => db.query("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name").all().map(row => row.name)
    const dump = () => JSON.stringify([one("PRAGMA user_version"), db.query("SELECT type, name, sql FROM sqlite_schema ORDER BY name").all(),
      tables().map(name => [name, db.query(`SELECT * FROM "${name}" ORDER BY 1, 2`).all()])], null, 1)
    const quoted = value => value === null ? "NULL" : typeof value === "number" ? String(value) : `'${value.replaceAll("'", "''")}'`
    /// The record as statements that make it again.
    const sql = () => [
      ...db.query("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL AND type IN ('table', 'index') ORDER BY type = 'index'").all().map(row => `${row.sql.replaceAll("\r\n", "\n")};`),
      "PRAGMA foreign_keys = OFF;",
      ...tables().flatMap(name => db.query(`SELECT * FROM "${name}" ORDER BY 1, 2`).all().map(row => `INSERT INTO "${name}" VALUES (${Object.values(row).map(quoted).join(", ")});`)),
      ...db.query("SELECT sql FROM sqlite_schema WHERE type = 'trigger'").all().map(row => `${row.sql.replaceAll("\r\n", "\n")};`),
      `PRAGMA user_version = ${one("PRAGMA user_version").user_version};`, ""].join("\n")
    const answers = async server => {
      const before = dump()
      frozen = true
      await start(server)
      const out = {}
      const note = async (method, route, body) => {
        const answer = await ask(method, route, body)
        // The time of the reading.
        if (Math.abs(Date.now() - answer.body?.observedAt) < 60_000) answer.body.observedAt = "now"
        out[`${method} ${route}${body ? ` ${JSON.stringify(body)}` : ""}`] = answer
      }
      let said
      await wanted(async () => (said = await ask("GET", "/v3")).status === 200, "the record").catch(error => { throw Error(JSON.stringify(said), { cause: error }) })
      for (const route of ["/api/missions/playbooks", "/api/missions/v3/playbooks", "/v3", "/v3/summaries", "/calendars"]) await note("GET", route)
      for (const source of ["summaries", "cleanups"]) await note("POST", "/panel-page", { source, initial: true })
      for (const { id } of db.query("SELECT id FROM mission ORDER BY created, id").all()) {
        for (const tail of ["", "/map", "/text?field=objective", "/text?field=notes", "/text?field=summary"]) await note("GET", `/v3/${id}${tail}`)
        for (const field of ["objective", "notes", "summary"]) await note("GET", `/${id}/content?kind=mission&field=${field}`)
        for (const source of ["mission", "task-marks", "activity"]) await note("POST", "/panel-page", { source, missionID: id })
        const { nodes, reports } = (await ask("GET", `/v3/${id}`)).body.mission
        for (const { key } of nodes) {
          const step = encodeURIComponent(key)
          for (const field of ["brief", "assignment", "reports"]) {
            await note("GET", `/v3/${id}/text?field=${field}&step=${step}`)
            await note("GET", `/${id}/content?kind=task&field=${field}&taskKey=${step}`)
          }
          await note("POST", "/panel-page", { source: "tasks", missionID: id, task: { missionID: id, key, taskKey: key } })
        }
        for (const report of reports) for (const field of ["summary", "evidence", "artifact", "next"]) {
          await note("GET", `/v3/${id}/text?field=${field}&result=${report.id}`)
          await note("GET", `/${id}/content?kind=report&field=${field}&reportId=${report.id}`)
        }
        await note("POST", "/panel-page", { source: "tasks", missionID: id })
      }
      await backend.killServer()
      frozen = false
      const now = dump().split("\n"), then = before.split("\n")
      assert(now.join() === then.join(), `Reading changed the record: ${now.filter((line, i) => line !== then[i]).slice(0, 8).join("\n").slice(0, 1500)}`)
      return out
    }
    const kept = (name, value) => { if (save) { mkdirSync(save, { recursive: true }); writeFileSync(path.join(save, name), value) } }
    const same = async label => {
      const [a, b] = [await answers(rust), await answers(blood)]
      kept(`${label}-rust.json`, JSON.stringify(a, null, 1)); kept(`${label}-blood.json`, JSON.stringify(b, null, 1))
      const differ = [...new Set([...Object.keys(a), ...Object.keys(b)])].filter(key => !Bun.deepEquals(a[key], b[key], true))
      assert.equal(differ.length, 0, `${differ.length} of ${Object.keys(a).length} answers differ: ${differ.slice(0, 20).join("\n")}`)
      console.log(`PASS ${label}: ${Object.keys(a).length} answers, the same from both servers`)
    }
    kept("root.txt", fixture.root)
    kept("record.sql", sql())
    const sessions = {}
    for (const { session } of db.query("SELECT DISTINCT session FROM mission WHERE session IS NOT NULL").all()) {
      sessions[`/api/session/${session}`] = JSON.stringify((await (await fixture.fetchNative(`/api/session/${session}`)).json()).data)
    }
    kept("sessions.json", JSON.stringify(sessions, null, 1))
    if (!blood) {
      const said = await answers(rust)
      kept("rust.json", JSON.stringify(said, null, 1))
      const refused = Object.entries(said).filter(([, { status }]) => status !== 200)
      console.log(`PASS ${Object.keys(said).length} answers of the Rust server, ${refused.length} of them refusals:`,
        [...new Set(refused.map(([, { status, body }]) => `${status} ${JSON.stringify(body)}`))].slice(0, 12))
      released.resolve()
      return
    }
    await same("written-by-rust")

    /// Every turn sent is in its conversation once, and nothing is there that the record does not know.
    const once = async label => {
      let count = 0
      for (const { session } of db.query("SELECT DISTINCT session FROM turn").all()) {
        const there = ((await (await fixture.fetchNative(`/api/session/${session}/message?type=synthetic&limit=100&order=asc`)).json()).data ?? []).map(turn => turn.id)
        const rows = db.query("SELECT message, sent FROM turn WHERE session = ?1").all(session)
        assert.equal(new Set(there).size, there.length, `A turn twice in ${session}`)
        assert.deepEqual(there.filter(id => !rows.some(row => row.message === id)), [], `Unknown turns in ${session}`)
        assert.deepEqual(rows.filter(row => row.sent && !there.includes(row.message)), [], `Lost turns in ${session}`)
        count += there.length
      }
      console.log(`PASS ${label}: ${count} turns, each in its conversation once`)
    }
    const died = async mode => {
      killing = undefined
      killOnSend = true
      await create(mode)
      await wanted(() => killing !== undefined, "the send that kills the server")
      await killing
    }
    const attempts = mode => db.query(`SELECT step, number, effect, state, verdict, summary, evidence, artifact FROM attempt
      WHERE pass IN (SELECT id FROM pass WHERE mission = ?1) ORDER BY id`).all(ids[mode])
    const passes = mode => one("SELECT count(*) AS n FROM pass WHERE mission = ?1", ids[mode]).n

    // ---- The Blood server goes on, and is killed during a send too.
    await start(blood)
    released.resolve()
    await wanted(() => ["LOST", "STEPS", "PARENT"].every(mode => statusOf(mode) === "completed"), "the ends after Blood took over", 180_000)
    assert.equal(statusOf("PART"), "failed")
    await create("NEXT")
    await call("PATCH", `/v3/${ids.DRAFT}`, { notes: `${WORDS} again` })
    for (const mode of ["PAUSED", "INTERRUPTED"]) { const before = calls.get(mode); await control(mode, "resume"); await wanted(() => calls.get(mode) > before, `a turn for ${mode}`) }
    const launches = passes("WATCH")
    await call("PATCH", `/v3/${ids.WATCH}`, { scheduleEnabled: true })
    writeFileSync(path.join(fixture.root, "watched.txt"), "two")
    await wanted(() => passes("WATCH") === launches + 1, "the launch of the calendar")
    await delay(12_000)
    assert.equal(passes("WATCH"), launches + 1, "One launch per change")
    await control("WATCH", "pause")
    await call("DELETE", `/v3/${ids.BROKEN}`)
    delete ids.BROKEN
    await wanted(() => statusOf("NEXT") === "completed", "a Mission of the Blood server alone", 120_000)
    assert.deepEqual(attempts("NEXT"), attempts("STEPS"))
    await died("AGAIN")
    await once("after the Blood server")
    await same("continued-by-blood")

    // ---- The Rust server takes its record back and ends what is left.
    await start(rust)
    await wanted(() => statusOf("AGAIN") === "completed", "the turn the Blood server lost")
    for (const mode of ["PAUSED", "INTERRUPTED", "STALLED", "FAIL", "DAILY", "WATCH"]) await control(mode, "stop")
    await delay(7_000)
    await once("after the Rust server")
    await backend.killServer()
    await same("ended-by-rust")  } finally {
    released.resolve()
    db.close()
  }
}) } finally { rmSync(place, { recursive: true, force: true }) }
