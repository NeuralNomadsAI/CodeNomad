// Isolated real-OpenCode E2E test for missions-v3:
// 1. Loads missionsV3Plugin() directly in an isolated OpenCode service (zero CodeNomad bridge).
// 2. Verifies one-shot v2 -> v3 migration from legacy kv rows on boot.
// 3. Exercises codenomad.missions RPCs: playbooks, create (root + child sub-Mission), list (with rollups),
//    get (full subtree), update (optimistic revision check), control (cascading pause/resume/stop), delete.
// Usage: bun scripts/test-missions-v3-native.mjs <absolute-opencode-cli>
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { createHash, randomUUID } from "node:crypto"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import { DatabaseSync } from "node:sqlite"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { setTimeout as delay } from "node:timers/promises"
import { OpenCode } from "@opencode/client"
import { Service } from "@opencode/client/service"
import { temporaryFixtureRoot } from "./native-fixture-root.mjs"
import { fixtureEnvironment, fixtureParent } from "./native-product-fixture.mjs"
import { fixtureChildPid, spawnFixtureChild, stopFixtureChild } from "./native-fixture-guards.mjs"

const cli = process.argv[2]
assert(cli && path.isAbsolute(cli), "Pass absolute OpenCode CLI path")

const pluginEntry = path.resolve("packages/opencode-plugins/src/missions-v3/plugin.ts")
const root = temporaryFixtureRoot(path.join(await fixtureParent(), "missions-v3-native-"))
const projectDir = path.join(root, "repo")
await mkdir(projectDir, { recursive: true })
await writeFile(path.join(projectDir, "calendar-input.txt"), "unchanged")

const password = randomUUID()
const dbPath = path.join(root, "fixture.db")
const env = await fixtureEnvironment(root, {
  OPENCODE_CONFIG_DIR: path.join(root, "config"),
  OPENCODE_DB: dbPath,
  OPENCODE_CONFIG_PROJECT_DISABLE: "1",
  OPENCODE_DISABLE_MODELS_FETCH: "1",
  OPENCODE_DISABLE_FFF: "1",
  OPENCODE_SERVER_PASSWORD: password,
})
const linkedDir = path.join(root, "linked")
const git = (...args) => execFileSync("git", args, { cwd: projectDir, env, windowsHide: true })
git("init", "--quiet", "--template=")
git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "add", "calendar-input.txt")
git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "--quiet", "-m", "Fixture")
git("worktree", "add", "--quiet", "--detach", linkedDir)

const pluginDir = path.join(env.OPENCODE_CONFIG_DIR, "plugins", "codenomad-missions")
await mkdir(pluginDir, { recursive: true })
await writeFile(path.join(pluginDir, "package.json"), JSON.stringify({
  name: "codenomad-missions-v3-e2e-shim",
  type: "module",
  exports: { ".": "./index.ts" },
  opencode: { server: "./index.ts" },
}), "utf8")
await writeFile(path.join(pluginDir, "index.ts"), `
import { missionsV3Plugin } from ${JSON.stringify(pathToFileURL(pluginEntry).href)}
export default missionsV3Plugin()
`, "utf8")

env.OPENCODE_CONFIG_CONTENT = JSON.stringify({
  automations: true,
  plugins: [pluginDir],
})

async function startDaemon(label, cwd = projectDir) {
  let output = "", spawnError
  const child = spawnFixtureChild(cli, ["serve", "--service", "--hostname", "127.0.0.1", "--port", "0", "--print-logs"], {
    cwd,
    env,
    fixtureRoot: root,
    windowsHide: true,
  })
  const stopped = new Promise(resolve => child.once("close", resolve))
  child.on("error", err => { spawnError = err })
  child.stdout.on("data", d => { output += d })
  child.stderr.on("data", d => { output += d })
  const deadline = Date.now() + 30_000
  while (!/http:\/\/127\.0\.0\.1:\d+/.test(output)) {
    if (spawnError) throw spawnError
    if (child.exitCode !== null || Date.now() > deadline) throw new Error(`${label} failed:\n${output.slice(-2000)}`)
    await delay(25)
  }
  const file = path.join(env.XDG_STATE_HOME, "opencode/service.json")
  const pid = await fixtureChildPid(child)
  assert(Number.isSafeInteger(pid), `${label} did not report its PID`)
  let endpoint
  while (!endpoint && Date.now() < deadline) {
    try {
      if (JSON.parse(await readFile(file, "utf8")).pid === pid) endpoint = await Service.discover({ file })
    } catch {}
    if (!endpoint) await delay(25)
  }
  assert(endpoint, `${label} did not register isolated service.json`)
  const headers = Service.headers(endpoint)
  const client = OpenCode.make({ baseUrl: endpoint.url, headers })
  const rpc = async (method, input = {}) => {
    const url = new URL(`/api/rpc/codenomad.missions/${method}`, endpoint.url)
    url.searchParams.set("location[directory]", cwd)
    const response = await fetch(url, {
      method: "POST",
      headers: { "content-type": "application/json", ...headers },
      body: JSON.stringify({ input }),
    })
    const text = await response.text()
    return { status: response.status, body: text ? JSON.parse(text) : null }
  }
  const openapi = async () => {
    const response = await fetch(new URL("/openapi.json", endpoint.url), { headers })
    assert(response.ok, `OpenAPI response: ${response.status}`)
    return response.json()
  }
  return { child, stopped, client, rpc, openapi, stop: async () => { await stopFixtureChild(child, stopped) } }
}

const location = { directory: projectDir }
let daemon
try {
  // Boot 1: initialize schema and resolve exact projectID + canonical, then seed legacy v2 kv rows.
  daemon = await startDaemon("boot-1")
  const resolved = await daemon.client.location.get({ location })
  const projectID = resolved.project.id
  const projectCanonical = resolved.project.canonical
  const token = createHash("sha256").update(`${projectID}\0${projectCanonical}`).digest("hex").slice(0, 24)

  const deadline = Date.now() + 15_000
  let activePlugin
  while (Date.now() < deadline) {
    activePlugin = (await daemon.client.plugin.list({ location })).data.find(p => p.id === "codenomad.missions")
    if (activePlugin?.state.status === "failed") throw new Error(JSON.stringify(activePlugin))
    if (activePlugin?.state.status === "active") break
    await delay(50)
  }
  assert.equal(activePlugin?.state.status, "active", "missions-v3 plugin must activate")
  const coordinator = await daemon.client.session.create({ location, title: "Legacy Mission Coordinator" })

  // Stop daemon 1, seed legacy v2 doc + remove _migrated marker, restart daemon 2 to verify one-shot migration.
  await daemon.stop()
  daemon = undefined
  await delay(300)
  {
    const db = new DatabaseSync(dbPath)
    db.exec("PRAGMA busy_timeout=5000")
    try {
      const marker = db.prepare("SELECT key FROM kv WHERE key LIKE '%:missions-v3/%/_migrated' LIMIT 1").get()
      assert(marker && typeof marker.key === "string", "Boot 1 must write missions-v3 _migrated marker")
      const prefix = marker.key.slice(0, marker.key.indexOf(":missions-v3/") + 1)
      db.prepare("DELETE FROM kv WHERE key LIKE ?").run(`${prefix}missions-v3/%`)
      const now = Date.now()
      const legacyDoc = {
        id: "msn_legacy_admin_1",
        state: "running",
        revision: 3,
        createdAt: now - 10_000,
        configuration: {
          title: "Legacy Admin Mission",
          objective: "Coordinate legacy career workers",
          template: "custom",
          launch: {
            timing: { kind: "immediate" },
          },
        },
        oneTime: { coordinatorSessionID: coordinator.id },
      }
      const put = db.prepare("INSERT OR REPLACE INTO kv (key, value, time_created, time_updated) VALUES (?, ?, ?, ?)")
      put.run(`${prefix}codenomad-missions/documents-v1/project/${token}/missions/msn_legacy_admin_1`, JSON.stringify(legacyDoc), now, now)
      put.run(`${prefix}codenomad-missions/calendar-v1/${token}/cal_legacy_admin`, JSON.stringify({
        version: 1,
        launched: { automationID: "aut_legacy_admin", missionID: legacyDoc.id, run: 1, at: now - 5_000, outcome: "completed" },
        coordinatorSessionID: coordinator.id,
      }), now, now)
      const carrier = `ses_cn_schedule_calendar_${createHash("sha256").update(`${projectID}\0${projectDir}`).digest("hex").slice(0, 24)}`
      const insert = db.prepare(`INSERT INTO automation
        (id, project_id, session_id, directory, name, trigger, tz, action, next_due_at, time_created, time_updated)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`)
      insert.run("aut_legacy_admin", projectID, carrier, projectDir, legacyDoc.configuration.title,
          JSON.stringify({ type: "cron", cron: "0 9 * * *", tz: "Europe/Paris" }), "Europe/Paris",
          JSON.stringify({
            type: "code", code: "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
            args: {
              calendar: "cal_legacy_admin", title: legacyDoc.configuration.title,
              when: [{ kind: "files-changed", paths: ["calendar-input.txt"] }],
            },
          }), now + 86_400_000, now, now)
      put.run(`${prefix}codenomad-missions/documents-v1/project/${token}/tombstones`, JSON.stringify({
        entries: [{ id: "msn_deleted_launch" }],
      }), now, now)
      put.run(`${prefix}codenomad-missions/calendar-v1/${token}/cal_deleted_launch`, JSON.stringify({
        version: 1, launched: { automationID: "aut_legacy_deleted", missionID: "msn_deleted_launch", run: 1, at: now - 5_000, outcome: "removed" },
      }), now, now)
      insert.run("aut_legacy_deleted", projectID, carrier, projectDir, "Surviving Calendar",
        JSON.stringify({ type: "cron", cron: "0 10 * * *", tz: "Europe/Paris" }), "Europe/Paris",
        JSON.stringify({
          type: "code", code: "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
          args: {
            calendar: "cal_deleted_launch", title: "Surviving Calendar",
            when: [{ kind: "repository-activity", provider: "github", host: "github.com", repository: "fixture/synthetic", event: "pull-request-created" }],
          },
        }), now + 86_400_000, now, now)
    } finally {
      db.close()
    }
  }

  // Boot 2: plugin loads, migrates legacy doc, and serves full recursive RPC lifecycle.
  daemon = await startDaemon("boot-2", linkedDir)
  const linked = { directory: linkedDir }
  const linkedProject = (await daemon.client.location.get({ location: linked })).project
  assert.equal(linkedProject.id, projectID)
  const deadline2 = Date.now() + 15_000
  while (Date.now() < deadline2) {
    const p = (await daemon.client.plugin.list({ location: linked })).data.find(item => item.id === "codenomad.missions")
    if (p?.state.status === "failed") throw new Error(JSON.stringify(p))
    if (p?.state.status === "active") break
    await delay(50)
  }

  // 1. Verify migrated legacy Mission appears cleanly with its cron schedule.
  const afterBoot = await daemon.rpc("list", {})
  assert.equal(afterBoot.status, 200, JSON.stringify(afterBoot.body))
  const migrated = afterBoot.body.output.missions.find(m => m.mission.id === "msn_legacy_admin_1")
  assert(migrated, "Legacy v2 mission must be migrated on startup")
  assert.equal(migrated.mission.title, "Legacy Admin Mission")
  assert.equal(migrated.mission.schedules.length, 1)
  assert.equal(migrated.mission.schedules[0].id, "cal:cal_legacy_admin")
  assert.deepEqual(migrated.mission.schedules[0].trigger, { type: "cron", cron: "0 9 * * *", tz: "Europe/Paris" })
  assert.equal(migrated.mission.status, "idle")
  const calendars = await daemon.rpc("inventory", { view: "calendars", offset: 0 })
  assert.equal(calendars.status, 200, JSON.stringify(calendars.body))
  const calendar = calendars.body.output.missions.find(m => m.id === migrated.mission.id)
  assert.deepEqual(calendar.schedules[0].trigger, migrated.mission.schedules[0].trigger)
  assert(!("nodes" in calendar || "reports" in calendar))
  const surviving = afterBoot.body.output.missions.find(m => m.mission.schedules[0]?.id === "cal:cal_deleted_launch")
  assert(surviving && surviving.mission.id !== "msn_deleted_launch")
  assert.equal(surviving.mission.schedules[0].conditions[0].event, "pull-request-opened")
  assert(!afterBoot.body.output.missions.some(m => m.mission.id === "msn_deleted_launch"))
  let replacement
  let survivingRule
  while (Date.now() < deadline2) {
    const listed = await daemon.client.experimental.automation.list({ directory: projectDir })
    replacement = listed.find(({ action }) => action.type === "code"
      && action.args?.missionID === migrated.mission.id
      && action.args?.scheduleID === "cal:cal_legacy_admin")
    survivingRule = listed.find(({ action }) => action.type === "code" && action.args?.missionID === surviving.mission.id)
    if (replacement && survivingRule) break
    await delay(50)
  }
  assert(replacement, "OpenCode must arm the converted rule without CodeNomad running")
  assert.equal(replacement.status, "active")
  assert.equal(replacement.sessionID, coordinator.id)
  assert.deepEqual(replacement.trigger, migrated.mission.schedules[0].trigger)
  assert(survivingRule?.sessionID, "The calendar whose last Mission was deleted must get a new coordinator")
  assert.equal(survivingRule.status, "active")
  assert.equal(path.normalize(survivingRule.directory), path.normalize(projectDir))
  const api = await daemon.openapi()
  if (api.paths["/api/experimental/automation/{automationID}/run"]?.post) {
    const ticked = await daemon.client.experimental.automation.run({ automationID: replacement.id })
    assert.equal(ticked.lastOutcome, "fired", ticked.lastOutput)
    const afterTick = await daemon.rpc("get", { missionID: migrated.mission.id })
    assert.equal(afterTick.body.output.mission.schedules[0].lastOutcome, "waiting")
    console.log("PASS: OpenCode executed the converted rule without CodeNomad")
  }
  console.log("PASS: one-shot v2 -> v3 migration loaded cleanly in real OpenCode")

  // 2. Playbooks RPC.
  const pb = await daemon.rpc("playbooks", {})
  assert.equal(pb.status, 200)
  assert(pb.body.output.playbooks.length >= 5)

  // 3. Create root Mission + recursive child sub-Mission (start: false so no LLM call needed).
  const rootRes = await daemon.rpc("create", {
    title: "Career Command Center",
    objective: "Supervise all career sub-missions",
    template: "custom",
    start: false,
  })
  assert.equal(rootRes.status, 200, JSON.stringify(rootRes.body))
  const rootMission = rootRes.body.output
  assert.equal(rootMission.parentID, null)
  assert.equal(rootMission.rootID, rootMission.id)

  const childRes = await daemon.rpc("create", {
    parentID: rootMission.id,
    title: "Daily Job Scan",
    objective: "Scan postings and report to Command Center",
    template: "custom",
    start: false,
  })
  assert.equal(childRes.status, 200, JSON.stringify(childRes.body))
  const childMission = childRes.body.output
  assert.equal(childMission.parentID, rootMission.id)
  assert.equal(childMission.rootID, rootMission.id)
  assert.equal(childMission.autoReport, true)

  // 4. Get full subtree + rollup.
  const treeRes = await daemon.rpc("get", { missionID: rootMission.id })
  assert.equal(treeRes.status, 200, JSON.stringify(treeRes.body))
  assert.equal(treeRes.body.output.tree.length, 2)
  assert.equal(treeRes.body.output.rollup.totalMissions, 2)
  assert(treeRes.body.output.mission.nodes.some(n => n.kind === "mission" && n.childMissionID === childMission.id))
  const directory = await daemon.rpc("inventory", { view: "summaries", offset: 0 })
  assert.equal(directory.status, 200, JSON.stringify(directory.body))
  const row = directory.body.output.missions.find(m => m.id === rootMission.id)
  assert.equal(row.taskCount, treeRes.body.output.mission.nodes.length)
  assert(!("nodes" in row || "reports" in row))
  const detail = await daemon.rpc("document", { missionID: rootMission.id })
  assert.equal(detail.status, 200, JSON.stringify(detail.body))
  assert(!("tree" in detail.body.output))
  assert.equal(detail.body.output.mission.nodes[0].childMissionID, childMission.id)
  console.log("PASS: recursive root -> child sub-Mission tree and rollup verified")

  // 5. Update with optimistic revision check + stale revision rejection.
  const updRes = await daemon.rpc("update", {
    missionID: childMission.id,
    expectedRevision: childMission.revision,
    title: "Weekly scan",
    template: "delivery",
    profiles: { coordinator: { agent: "build" } },
    schedules: [{ id: "weekly", kind: "mission", name: "Weekly", enabled: true, trigger: { type: "every", every: "7 days" } }],
    scheduleEnabled: true,
    notes: "Updated focus",
  })
  assert.equal(updRes.status, 200, JSON.stringify(updRes.body))
  assert.equal(updRes.body.output.notes, "Updated focus")
  assert.equal(updRes.body.output.sessionID, childMission.sessionID)
  assert.equal(updRes.body.output.status, "idle")
  assert.ok(updRes.body.output.schedules[0].automationID)
  assert.equal(updRes.body.output.profiles.coordinator.agent, "build")
  const updatedRoot = await daemon.rpc("document", { missionID: rootMission.id })
  assert.equal(updatedRoot.body.output.mission.nodes[0].title, "Weekly scan")
  console.log("PASS: edited schedule, coordinator profile and parent plan on the original Mission")
  const staleRes = await daemon.rpc("update", {
    missionID: childMission.id,
    expectedRevision: childMission.revision,
    notes: "Stale write",
  })
  assert(staleRes.status >= 400 || staleRes.body?.error, "Stale revision must be rejected")

  // 6. Cascading pause -> stop -> delete on root cascades to child sub-Mission.
  const pauseRes = await daemon.rpc("control", { missionID: rootMission.id, action: "pause" })
  assert.equal(pauseRes.status, 200, JSON.stringify(pauseRes.body))
  assert(pauseRes.body.output.affectedIDs.includes(rootMission.id))
  assert(pauseRes.body.output.affectedIDs.includes(childMission.id))

  const delRes = await daemon.rpc("delete", { missionID: rootMission.id, deleteSessions: true })
  assert.equal(delRes.status, 200, JSON.stringify(delRes.body))
  assert(delRes.body.output.affectedIDs.includes(rootMission.id))
  assert(delRes.body.output.affectedIDs.includes(childMission.id))

  const afterDel = await daemon.rpc("list", {})
  assert(!afterDel.body.output.missions.some(m => m.mission.id === rootMission.id || m.mission.id === childMission.id))
  console.log("PASS: cascading control + delete verified in real OpenCode")
} finally {
  if (daemon) await daemon.stop().catch(() => {})
}
