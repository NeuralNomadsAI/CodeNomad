import assert from "node:assert/strict"
import { afterEach, beforeEach, describe, it } from "node:test"
import { Effect, Schema } from "effect"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
import { missionDocKey, projectTokenFor, stableToken, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const brief = { title: "Review", objective: "Verify the result" }
const { control, delete: remove } = CODENOMAD_MISSIONS_V3_RPC.methods
const stale = { type: "mission.error", code: "revision-conflict" }
const conflict = { type: "mission.error", code: "conflict" }

// callRpc invokes the registered handler directly. Decode the HTTP bridge's input first.
function send(h: MockHarness, input: {
  missionID: string; expectedRevision: number; action: string; graceful?: boolean; deleteManagedSessions?: boolean
}) {
  const { action, ...fields } = input
  return action === "delete"
    ? h.callRpc("delete", Schema.decodeUnknownSync(remove.input)({ deleteManagedSessions: true, ...fields, deleteSessions: false }))
    : h.callRpc("control", Schema.decodeUnknownSync(control.input)(input))
}

function refusal(request: Promise<unknown>) {
  return request.then(() => "accepted", error => ({ type: error.type, code: error.data?.code }))
}

describe("one-time Mission bridge controls", () => {
  let h: MockHarness
  beforeEach(async () => { h = await createMockPluginHarness({ skipStartupReconcile: true }) })
  afterEach(async () => { await h.dispose() })

  for (const graceful of [true, false]) {
    it(`pauses the goal and interrupts current work only on immediate pause (graceful: ${graceful})`, async () => {
      const m = await h.callRpc("create", brief)
      h.sessions.set("ses_worker", { id: "ses_worker", title: "Work", projectID: m.projectID, parentID: m.sessionID })
      const { mission } = await h.callTool("mission_task", {
        action: "create", key: "review", status: "running", sessionID: "ses_worker",
      }, m.sessionID)
      const result = await send(h, { missionID: m.id, expectedRevision: mission.revision, action: "pause", graceful })
      assert.equal(result.mission.status, "paused")
      assert.equal(h.goals.get(m.sessionID)?.status, "paused")
      const prompts = h.prompts.length
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, "ses_worker")
      assert.equal(h.prompts.length, prompts, "a late report woke the paused coordinator")
      assert.deepEqual(h.interruptedSessions.sort(), graceful ? [] : [m.sessionID, "ses_worker"].sort())
    })
  }

  for (const action of ["start", "pause", "stop", "resume", "delete"]) {
    it(`rejects stale ${action} before changing the tree or native sessions`, async () => {
      const root = await h.callRpc("create", { ...brief, start: action !== "start" })
      await h.callRpc("create", { ...brief, parentID: root.id, start: false })
      const missionID = root.id
      if (action === "resume" || action === "delete") {
        await h.callRpc("control", { missionID, action: action === "resume" ? "pause" : "stop" })
      }
      const { mission } = await h.callRpc("get", { missionID })
      const expectedRevision = mission.revision
      await h.callRpc("update", { missionID, expectedRevision, notes: "Later edit" })
      const snapshot = async () => ({
        docs: (await h.callRpc("list")).missions.map(({ mission: m }: { mission: MissionDocV3 }) => [m.title, m.status, m.revision]),
        commands: h.commands.length, prompts: h.prompts.length,
        interrupts: h.interruptedSessions.length, removals: h.removedSessions.length,
      })
      const before = await snapshot()
      const result = await refusal(send(h, { missionID, expectedRevision, action }))
      assert.deepEqual(await snapshot(), before)
      assert.deepEqual(result, stale)
    })
  }

  it("keeps a paused-pass start refusal and a stale update distinct from stale controls", async () => {
    const m = await h.callRpc("create", brief)
    const { mission } = await send(h, { missionID: m.id, expectedRevision: m.revision, action: "pause" })
    assert.ok(mission.revision > m.revision)
    assert.deepEqual(await refusal(send(h, { missionID: m.id, expectedRevision: mission.revision, action: "start" })), conflict)
    assert.deepEqual(await refusal(h.callRpc("update", { missionID: m.id, expectedRevision: m.revision, notes: "Stale" })), conflict)
  })

  it("reports a stale pause when a concurrent edit wins between the read and the write", async () => {
    const m = await h.callRpc("create", brief)
    const key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
    const get = h.ctx.storage.get
    Object.assign(h.ctx.storage, {
      get: (name: string) => get(name).pipe(Effect.tap(() => Effect.sync(() => {
        if (name !== key) return
        Object.assign(h.ctx.storage, { get })
        h.storageData.set(key, { ...m, revision: m.revision + 1, notes: "Later edit" })
      }))),
    })
    const result = await refusal(send(h, { missionID: m.id, expectedRevision: m.revision, action: "pause" }))
    const { mission } = await h.callRpc("get", { missionID: m.id })
    assert.equal(mission.notes, "Later edit")
    assert.equal(mission.status, "running")
    assert.deepEqual(h.interruptedSessions, [])
    assert.deepEqual(result, stale)
  })

  it("does not turn a task binding into deletion authority, even with a matching ID and native marker", async () => {
    const m = await h.callRpc("create", brief)
    const created = await h.callTool("mission_task", { action: "create", key: "review", role: "specialist" }, m.sessionID)
    const task = created.mission.nodes[0]
    const id = `ses_${stableToken(`${m.id}\0task\0${task.id}`, 26)}`
    const actor = { id, title: task.title, projectID: m.projectID, location: { directory: m.projectCanonical },
      metadata: { "codenomad.mission": { version: 1, missionID: m.id, kind: "actor", role: task.role } } }
    h.sessions.set(id, actor)
    Object.assign(h.ctx.session, { list: () => Effect.succeed({ data: [] }) })
    await h.callTool("mission_task", { action: "update", key: task.key, status: "completed", sessionID: id }, m.sessionID)
    const { mission } = await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID)
    await h.callRpc("control", Schema.decodeUnknownSync(control.input)({
      missionID: m.id, action: "delete", expectedRevision: mission.revision, deleteManagedSessions: true,
    }))
    assert.deepEqual(h.removedSessions, [])
    await assert.rejects(h.callRpc("get", { missionID: m.id }), { data: { code: "not-found" } })
  })

  for (const transition of ["root start", "child pause"]) {
    it(`rechecks delete after draining an in-flight ${transition}`, async () => {
      const root = await h.callRpc("create", { ...brief, start: false })
      const child = transition === "child pause" ? await h.callRpc("create", { ...brief, parentID: root.id }) : undefined
      const command = h.ctx.session.command
      let entered!: () => void
      const waiting = new Promise<void>(resolve => { entered = resolve })
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => Effect.promise(() => new Promise<void>(resolve => {
          entered()
          setImmediate(resolve)
        })).pipe(Effect.andThen(command(input))),
      })
      const pending = child
        ? send(h, { missionID: child.id, expectedRevision: child.revision, action: "pause", graceful: true })
        : send(h, { missionID: root.id, expectedRevision: root.revision, action: "start" })
      await waiting
      const { mission } = await h.callRpc("get", { missionID: root.id })
      const [, result] = await Promise.all([pending, refusal(
        send(h, { missionID: root.id, expectedRevision: mission.revision, action: "delete" }),
      )])
      const { mission: current } = await h.callRpc("get", { missionID: root.id })
      assert.ok(current.revision > mission.revision)
      if (child) assert.equal(current.nodes[0].status, "blocked")
      else assert.equal(current.status, "running")
      assert.deepEqual(h.interruptedSessions, [])
      assert.equal(h.prompts.length, 1)
      assert.deepEqual(result, stale)
    })
  }

  it("start recovers a failed coordinator in its own conversation and preserves the failed run", async () => {
    const m = await h.callRpc("create", brief)
    const { mission } = await h.callTool("mission_report", { outcome: "failed", summary: "Interrupted" }, m.sessionID)
    assert.equal(mission.status, "failed")
    const result = await send(h, { missionID: m.id, expectedRevision: mission.revision, action: "start" })
    const current: MissionDocV3 = result.mission
    assert.equal(current.status, "running")
    assert.deepEqual(current.runs.map(r => r.status), ["failed", "running"])
    assert.deepEqual(h.prompts.map(p => p.sessionID), [m.sessionID, m.sessionID])
    assert.equal(h.goals.get(m.sessionID)?.status, "active")
  })
})

// A v2 managed root has a task-derived ID, an explicit dispatch and a native actor marker.
// A v3 task's freely assigned sessionID alone establishes none of these.
const projectID = "prj_demo", projectCanonical = "/repo/demo", missionID = "msn_review"
const location = { directory: projectCanonical }
const coordinator = { sessionID: "ses_coordinator", title: brief.title, location }
const task = { id: "tsk_review", key: "review", title: "Review", brief: "Check", role: "specialist", blockedBy: [] }

for (const variant of [
  "managed", "stopped", "stopped shared", "stopped revoked", "stopped tied",
  "timestamp ID", "disabled", "reused", "shared", "unknown", "unrelated ID", "children",
  "foreign project", "moved", "other workspace", "subagent", "fork", "incomplete inventory", "failed inventory",
  "missing receipt", "tombstoned owner", "conflicting dispatch", "damaged journal", "changed marker", "shared during delete",
  "prepared", "automation", "archived child", "damaged sibling", "shared then removed",
]) {
  it(`managed cleanup keeps the coordinator and removes only an owned task root (${variant})`, async () => {
    const taskID = variant === "unrelated ID" ? "tsk_other" : task.id
    const seed = `${missionID}\0task\0${taskID}`
    const sessionID = variant === "timestamp ID" ? `ses_0123456789ab${stableToken(seed, 14)}` : `ses_${stableToken(seed, 26)}`
    const storageData = new Map<string, Schema.Json>()
    const prefix = `codenomad-missions/v2/${projectTokenFor(projectID, projectCanonical)}/${missionID}`
    const event = (type: string, fields: Record<string, Schema.Json>) => {
      const createdAt = storageData.size + 1, id = `evt_${createdAt}`
      storageData.set(`${prefix}/${id}`, { version: 1, id, type, missionID, projectID, createdAt, ...fields })
    }
    event("mission.created", { ...brief, projectCanonical, coordinator, template: "custom" })
    if (variant === "prepared") event("mission.prepared", { ...brief, projectCanonical, coordinator, template: "custom",
      requestID: "req_prepared", expectedRevision: 1, fingerprint: "a".repeat(64) })
    event("task.created", { task })
    event("task.dispatching", { taskKey: task.key, delivery: "queue", admissionID: "msg_review",
      actor: { sessionID, title: task.title, location, managed: variant !== "reused" } })
    if (variant !== "missing receipt") event("task.dispatched", { taskKey: task.key })
    if (variant === "conflicting dispatch") event("task.dispatching", { taskKey: task.key, delivery: "queue",
      admissionID: "msg_again", actor: { sessionID, title: task.title, location, managed: false } })
    if (variant === "damaged journal") storageData.set(`${prefix}/bad`, null)
    if (variant === "tombstoned owner") {
      const owner = "msn_prior", prior = prefix.replace(missionID, owner)
      storageData.set(`${prior}/evt_1`, { version: 1, missionID: owner, projectID, createdAt: 1, id: "evt_1",
        type: "mission.created", ...brief, projectCanonical, coordinator: { ...coordinator, sessionID }, template: "custom" })
      storageData.set(`${prior}/evt_2`, { version: 1, missionID: owner, projectID, createdAt: 2, id: "evt_2", type: "mission.deleted" })
    }
    event("task.reported", { report: { id: "rpt_review", sessionId: sessionID, taskKey: task.key, outcome: "completed", summary: "Done" } })
    const stopped = variant.startsWith("stopped")
    if (stopped) event("mission.control-requested", { action: "stop" })
    else event("mission.finished", { outcome: "completed", summary: "Done" })
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
    try {
      h.sessions.set(coordinator.sessionID, { id: coordinator.sessionID, title: brief.title, projectID })
      const metadata = { "codenomad.mission": { version: 1, missionID, kind: "actor", role: task.role } }
      const actor = {
        id: sessionID, title: task.title, projectID: variant === "foreign project" ? "prj_other" : projectID,
        location: variant === "moved" ? { directory: "/elsewhere" } : variant === "other workspace" ? { ...location, workspaceID: "other" } : location,
        metadata: variant === "unknown" ? {} : metadata,
        ...(variant === "subagent" ? { parentID: coordinator.sessionID } : {}),
        ...(variant === "fork" ? { fork: { sessionID: coordinator.sessionID } } : {}),
      }
      h.sessions.set(sessionID, actor)
      if (variant === "stopped tied" || variant === "stopped revoked") {
        const key = missionDocKey(projectTokenFor(projectID, projectCanonical), missionID)
        const doc = storageData.get(key) as Record<string, Schema.Json>
        const binding: Schema.Json = variant === "stopped tied" ? { history: 0, tied: true } : { retired: 0 }
        storageData.set(key, { ...doc, workerOrder: { [task.id]: binding } })
      }
      if (variant === "damaged sibling") storageData.set(`missions-v3/${projectTokenFor(projectID, projectCanonical)}/msn_unknown`, { sessionID })
      if (variant === "automation") h.automations.set("aut_owned", { id: "aut_owned", sessionID, name: "Other", trigger: {}, action: {} })
      if (variant === "children") h.sessions.set("ses_child", { id: "ses_child", parentID: sessionID, title: "Child", projectID })
      Object.assign(h.ctx.session, {
        list: ({ parentID, archived }: { parentID: string; archived?: boolean }) => {
          if (variant === "failed inventory") return Effect.fail(new Error("unavailable"))
          if (variant === "archived child" && archived) return Effect.succeed({ data: [{ id: "ses_archived", parentID }] })
          if (variant === "changed marker") actor.metadata = {}
          return Effect.succeed({ data: [...h.sessions.values()].filter(s => s.parentID === parentID),
            ...(variant === "incomplete inventory" ? { cursor: { next: "more" } } : {}) })
        },
      })
      if (variant === "shared" || variant === "stopped shared" || variant === "shared during delete" || variant === "shared then removed") {
        const other = await h.callRpc("create", { ...brief, start: false })
        const share = () => h.callTool("mission_task", { action: "create", key: "other", sessionID }, other.sessionID)
        if (variant !== "shared during delete") {
          await share()
          if (variant === "shared then removed") await h.callRpc("delete", { missionID: other.id, deleteSessions: false })
        } else {
          const interrupt = h.ctx.session.interrupt
          Object.assign(h.ctx.session, {
            interrupt: (input: Parameters<typeof interrupt>[0]) => Effect.promise(share).pipe(Effect.andThen(interrupt(input))),
          })
        }
      }
      const { mission } = await h.callRpc("get", { missionID })
      assert.deepEqual([mission.status, mission.sessionID, mission.nodes[0]?.sessionID], [stopped ? "stopped" : "completed", coordinator.sessionID, sessionID])
      await send(h, { missionID, expectedRevision: mission.revision, action: "delete", deleteManagedSessions: variant !== "disabled" })
      await assert.rejects(h.callRpc("get", { missionID }), { data: { code: "not-found" } })
      assert.ok(h.sessions.has(coordinator.sessionID))
      assert.deepEqual(h.removedSessions, ["managed", "stopped", "timestamp ID", "prepared"].includes(variant) ? [sessionID] : [])
    } finally { await h.dispose() }
  })
}
