import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect, type Schema } from "effect"
import { missionDocKey, missionMigratedKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, tickArgs, waitUntil, type MockHarness } from "./test-harness"

const projectID = "prj_demo", projectCanonical = "/repo/demo"
const worker = "ses_worker"
const brief = { title: "Verify", objective: "Check ownership" }
const done = { outcome: "completed", summary: "Done" }
const conflict = { data: { code: "conflict" } }
const read = async (h: MockHarness, missionID: string) => (await h.callRpc("get", { missionID })).mission
const control = async (h: MockHarness, missionID: string, action: string) =>
  h.callRpc("control", { missionID, action, expectedRevision: (await read(h, missionID)).revision })

function journals() {
  const storageData = new Map<string, Schema.Json>()
  const mission = (name: string, parent?: string) => {
    const missionID = `msn_${name}`, sessionID = `ses_${name}`
    const event = (type: string, fields: Record<string, Schema.Json>) => {
      const createdAt = storageData.size + 1, id = `evt_${createdAt}`
      const key = `codenomad-missions/v2/${projectTokenFor(projectID, projectCanonical)}/${missionID}/${id}`
      storageData.set(key, { version: 1, id, type, createdAt, missionID, projectID, ...fields })
    }
    event("mission.created", {
      ...brief, title: name, projectCanonical, template: "custom",
      coordinator: { sessionID, location: { directory: projectCanonical } },
      ...(parent ? { preparedBy: { missionID: `msn_${parent}`, coordinatorSessionID: `ses_${parent}` } } : {}),
    })
    return event
  }
  return { storageData, mission }
}

async function reload(h: MockHarness) {
  const next = await createMockPluginHarness({ storageData: h.storageData, goals: h.goals, skipStartupReconcile: true })
  for (const [id, info] of h.sessions) next.sessions.set(id, info)
  return next
}

function stoppedReuse(other?: "active" | "stopped", late = false) {
  const { storageData, mission } = journals()
  const event = mission("review")
  for (const key of ["gate", "alpha", "beta"]) {
    event("task.created", { task: { key, title: key, blockedBy: key === "alpha" ? ["gate"] : [] } })
  }
  for (const taskKey of ["beta", "gate", "alpha"]) {
    const sessionID = taskKey === "gate" ? "ses_gate" : worker
    event("task.dispatching", { taskKey, actor: { sessionID } })
    if (taskKey !== "alpha") event("task.reported", { report: { taskKey, sessionId: sessionID, ...done } })
  }
  event("mission.control-requested", { action: "stop" })
  if (late) event("task.reported", { report: { taskKey: "alpha", sessionId: worker, ...done, late: true } })
  if (other) {
    const next = mission("other")
    next("task.created", { task: { key: "next", title: "Next" } })
    next("task.dispatching", { taskKey: "next", actor: { sessionID: worker } })
    if (other === "stopped") next("mission.control-requested", { action: "stop" })
  }
  return storageData
}

for (const outcome of ["blocked", "completed"]) for (const edit of ["earlier", "last", "summary", "reassigned", "last moved"]) {
  it(`partial Stop group keeps dispatch order after editing ${edit} (${outcome})`, async () => {
    const { storageData, mission } = journals()
    const event = mission("review"), missionID = "msn_review"
    const token = projectTokenFor(projectID, projectCanonical)
    const key = missionDocKey(token, missionID)
    for (const key of outcome === "blocked" && edit !== "last" ? ["earlier", "last"] : ["last", "earlier"]) {
      event("task.created", { task: { key, title: key } })
    }
    event("task.dispatching", { taskKey: "earlier", actor: { sessionID: worker } })
    event("task.reported", { report: { taskKey: "earlier", sessionId: worker, outcome, summary: "Before" } })
    event("task.dispatching", { taskKey: "last", actor: { sessionID: worker } })
    event("mission.control-requested", { action: "stop" })
    const original = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
    try {
      // Earlier conversion retained the running status and had no assignment ranks.
      const { workerExecution: _, workerOrder: _orders, ...doc } = storageData.get(key) as unknown as MissionDocV3
      const nodes = doc.nodes.map(n => {
        const old = n.key === "last" ? { ...n, status: "running" } : n
        if (n.key !== (edit.startsWith("last") ? "last" : "earlier")) return old
        return { ...old, title: "Renamed", brief: "Edited", updatedAt: 200,
          ...(edit === "summary" ? { summary: "Edited result", summaryStatus: outcome } : {}),
          ...(edit === "reassigned" || edit === "last moved" ? { sessionID: "ses_other" } : {}) }
      })
      storageData.set(key, { ...doc, nodes, revision: 2, updatedAt: 200, reports: doc.reports.map(({ late: _late, ...r }) => r) } as Schema.Json)
      storageData.set(missionMigratedKey(token), { version: 3, migratedAt: 100, missionIDs: [missionID] })
      storageData.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 100, missionIDs: [] })
    } finally { await original.dispose() }
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
    try {
      const before = await read(h, missionID) as MissionDocV3
      const edited = before.nodes.find(n => n.title === "Renamed")!
      assert.deepEqual([edited.brief, edited.updatedAt], ["Edited", 200])
      const earlier = before.nodes.find(n => n.key === "earlier")!
      assert.deepEqual([earlier.status, earlier.summary, earlier.sessionID],
        [outcome, edit === "summary" ? "Edited result" : "Before", edit === "reassigned" ? "ses_other" : worker])
      if (edit === "last") {
        // A rename and a same-session redispatch can leave the same running node.
        // While stopped, the dispatch still accepts evidence only.
        assert.equal(edited.status, "running")
        const { report } = await h.callTool("mission_report", done, worker)
        assert.deepEqual([report.nodeKey, report.late, h.prompts.length], ["last", true, 0])
        assert.deepEqual((await read(h, missionID)).nodes, before.nodes)
      }
      h.sessions.set("ses_review", { id: "ses_review", title: "Review", projectID })
      const { mission: started } = await control(h, missionID, "start")
      assert.equal(started.status, "running")
      const next = await reload(h)
      try {
        if (edit === "last moved") {
          await assert.rejects(next.callTool("mission_report", done, worker), /ambiguous/i)
          assert.deepEqual((await read(next, missionID)).nodes, before.nodes)
          assert.equal(next.prompts.length, 0)
          return
        }
        const { report } = await next.callTool("mission_report", { outcome: "failed", summary: "Late" }, worker)
        assert.deepEqual([report.nodeKey, report.late], ["last", edit !== "last"])
        await assert.rejects(next.callTool("mission_report", { ...done, taskKey: "earlier" }, worker), /assigned task/)
        const saved = await read(next, missionID) as MissionDocV3
        if (edit === "last") {
          assert.deepEqual(saved.nodes.find(n => n.key === "earlier"), earlier)
          assert.equal(saved.nodes.find(n => n.key === "last")?.summary, "Late")
          assert.deepEqual(next.prompts.map(p => p.sessionID), ["ses_review"])
          return
        }
        assert.deepEqual(saved.nodes, before.nodes)
        assert.deepEqual(saved.reports, [...before.reports, report])
        assert.equal(next.prompts.length, 0)
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

for (const explicit of [false, true]) for (const repair of [false, true]) {
  it(`V2 stopped order follows dispatch across cancellation and reload (explicit: ${explicit}, repair: ${repair})`, async () => {
    const storageData = stoppedReuse(undefined, repair)
    const missionID = "msn_review"
    if (repair) {
      const token = projectTokenFor(projectID, projectCanonical)
      const key = missionDocKey(token, missionID)
      const original = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
      try {
        // The earlier converter copied the late result and kept no execution ranks.
        const { workerExecution: _, workerOrder: _order, ...doc } = storageData.get(key) as unknown as MissionDocV3
        const reports = doc.reports.map(({ late: _late, ...r }) => r)
        const last = reports.at(-1)!
        const nodes = doc.nodes.map(n => n.key === "alpha"
          ? { ...n, status: "completed", summary: last.summary, updatedAt: last.createdAt } : n)
        storageData.set(key, { ...doc, nodes, reports } as Schema.Json)
        storageData.set(missionMigratedKey(token), { version: 3, migratedAt: 100, missionIDs: [missionID] })
        storageData.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 100, missionIDs: [] })
      } finally { await original.dispose() }
    }
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
    try {
      const before = await read(h, missionID)
      assert.deepEqual(before.nodes.map((n: { status: string }) => n.status), ["completed", "cancelled", "completed"])
      if (repair) assert.deepEqual([before.reports.at(-1).late, before.nodes[1].summary], [true, undefined])
      const { report } = await h.callTool("mission_report", { ...done, ...(explicit ? { missionID, taskKey: "alpha" } : {}) }, worker)
      assert.deepEqual([report.nodeKey, report.late], ["alpha", true])
      const next = await reload(h)
      try {
        await assert.rejects(next.callTool("mission_report", { ...done, taskKey: "beta" }, worker), /assigned task/)
        const again = await next.callTool("mission_report", { ...done, summary: "More" }, worker)
        assert.deepEqual([again.report.nodeKey, again.report.late], ["alpha", true])
        const after = await read(next, missionID)
        assert.deepEqual(after.nodes, before.nodes)
        assert.deepEqual(after.reports, [...before.reports, report, again.report])
        assert.equal(h.prompts.length + next.prompts.length, 0)
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

for (const other of ["active", "stopped"] as const) {
  it(`V2 stopped order stays local beside another ${other} Mission`, async () => {
    const h = await createMockPluginHarness({ storageData: stoppedReuse(other), skipStartupReconcile: true })
    try {
      const before = await read(h, "msn_review")
      if (other === "active") {
        await assert.rejects(h.callTool("mission_report", { ...done, missionID: "msn_review", taskKey: "alpha" }, worker), /assigned Mission/)
        assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, "next")
      } else {
        await assert.rejects(h.callTool("mission_report", done, worker), /ambiguous/i)
      }
      assert.deepEqual(await read(h, "msn_review"), before)
    } finally { await h.dispose() }
  })
}

for (const outcome of ["completed", "failed"]) {
  it(`keeps progress after a ${outcome} V2 finish without a run receipt as evidence`, async () => {
    const { storageData, mission } = journals()
    const event = mission("review")
    event("task.created", { task: { key: "work", title: "Work" } })
    event("task.dispatching", { taskKey: "work", actor: { sessionID: worker } })
    event("task.reported", { report: { taskKey: "work", sessionId: worker, outcome, summary: "Task result" } })
    event("mission.finished", { outcome, summary: "Mission result" })
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
    try {
      const before = await read(h, "msn_review")
      assert.deepEqual([before.status, before.runs], [outcome, []])
      const { report } = await h.callTool("mission_report", { outcome: "progress", summary: "Late update" }, worker)
      const saved = await read(h, "msn_review")
      assert.deepEqual(saved.nodes, before.nodes)
      assert.equal(report.late, true)
      assert.deepEqual(saved.reports, [...before.reports, report])
      assert.deepEqual([saved.status, saved.summary, saved.runs, h.prompts.length], [outcome, "Mission result", [], 0])
    } finally { await h.dispose() }
  })
}

for (const scheduled of [false, true]) {
  it(`applies task progress before any pass (scheduled: ${scheduled})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const schedules = scheduled ? [{ id: "daily", name: "Daily", enabled: true, kind: "mission",
        trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }] : []
      const m = await h.callRpc("create", { ...brief, start: false, schedules })
      await h.callTool("mission_task", { action: "create", key: "work", sessionID: worker }, m.sessionID)
      const { report } = await h.callTool("mission_report", { outcome: "progress", summary: "Preparing" }, worker)
      const saved = await read(h, m.id)
      assert.deepEqual([saved.status, saved.runs, report.late], [scheduled ? "idle" : "draft", [], false])
      assert.deepEqual([saved.nodes[0].status, saved.nodes[0].summary], ["running", "Preparing"])
    } finally { await h.dispose() }
  })
}

for (const source of ["V3", "V2 journal"]) {
  for (const explicit of [true, false]) {
    it(`routes a late result to the open task of a settled ${source} without order (explicit: ${explicit})`, async () => {
      const { storageData, mission } = journals()
      const id = "msn_review"
      const key = missionDocKey(projectTokenFor(projectID, projectCanonical), id)
      if (source === "V2 journal") {
        const event = mission("review")
        for (const key of ["A", "B"]) event("task.created", { task: { key, title: key } })
        for (const taskKey of ["B", "A"]) {
          event("task.dispatching", { taskKey, actor: { sessionID: worker } })
          event("task.reported", { report: { taskKey, sessionId: worker, ...done, outcome: taskKey === "A" ? "blocked" : "completed" } })
        }
        event("mission.finished", done)
      } else {
        storageData.set(key, {
          version: 3, projectID, projectCanonical, id, rootID: id, parentID: null, sessionID: "ses_review",
          ...brief, template: "custom", status: "completed", autoReport: false, revision: 7, createdAt: 1, updatedAt: 7,
          schedules: [], reports: [], runs: [{ id: "run_old", trigger: "manual", startedAt: 1, endedAt: 7, status: "completed" }],
          nodes: ["A", "B"].map(key => ({
            kind: "task", id: `nod_${key}`, key, title: key, brief: "", role: "worker", sessionID: worker, blockedBy: [],
            status: key === "A" ? "blocked" : "completed", createdAt: 2, updatedAt: 5,
          })),
        })
      }
      const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
      try {
        const before = await read(h, id)
        assert.deepEqual([before.status, before.workerOrder, before.workerExecution], ["completed", undefined, undefined])
        assert.deepEqual(before.nodes.map((n: { status: string }) => n.status), ["blocked", "completed"])
        const late = { outcome: "failed", summary: "Late" }
        const result = await h.callTool("mission_report", { ...late, ...(explicit ? { taskKey: "A" } : {}) }, worker)
        assert.equal(result.report.nodeKey, "A")
        const saved = await read(h, id)
        assert.equal(saved.nodes[0].status, "failed")
        assert.deepEqual(saved.nodes[1], before.nodes[1])
        const next = await reload(h)
        try {
          assert.equal((await next.callTool("mission_report", late, worker)).report.nodeKey, "A")
          assert.deepEqual((await read(next, id)).nodes[1], before.nodes[1])
        } finally { await next.dispose() }
      } finally { await h.dispose() }
    })
  }
}

async function sharedCoordinator(current = "running", old = "finished", admitted = false) {
  const sessionID = "ses_shared", missionID = "msn_current", oldID = "msn_old"
  const token = projectTokenFor(projectID, projectCanonical)
  const prefix = `codenomad-missions/documents-v1/project/${token}/missions/`
  const storageData = new Map<string, Schema.Json>()
  for (const id of [oldID, missionID]) {
    storageData.set(prefix + id, {
      id, projectID, projectCanonical, state: id === oldID ? old : current,
      ...(admitted && id === missionID ? { pending: { admittedAt: 500, coordinatorSessionID: sessionID }, launchedCount: 1 } : {}),
      configuration: {
        title: id, objective: brief.objective, coordinatorSessionID: sessionID,
        launch: { timing: { kind: "cron", expression: "0 9 * * *", zone: "UTC" }, ends: { maxLaunches: 1 } },
      },
    })
  }
  const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
  const saved = (id = missionID) => storageData.get(missionDocKey(token, id)) as unknown as MissionDocV3
  const tick = () => h.callTool("codenomad_mission_tick", { missionID, scheduleID: saved().schedules[0]!.id }, sessionID)
  h.sessions.set(sessionID, { id: sessionID, title: "Shared", projectID })
  return { h, sessionID, missionID, oldID, saved, tick, oldKey: missionDocKey(token, oldID) }
}

for (const action of ["graceful", "pause", "stop", "resume"]) {
  for (const nested of [false, true]) {
    it(`refuses ${action} before any effects when a migrated ${nested ? "child" : "root"} shares a live coordinator`, async () => {
      const resuming = action === "resume"
      const { h, missionID, sessionID, oldID, saved } = await sharedCoordinator(resuming ? "paused" : "running", "paused", true)
      try {
        assert.deepEqual([saved().status, saved(oldID).status, saved().runs.at(-1)?.status],
          [resuming ? "paused" : "running", "paused", "running"])
        const root = nested ? await h.callRpc("create", brief) : undefined
        if (root) {
          if (resuming) await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
          await h.callRpc("update", { missionID, parentID: root.id })
        }
        h.goals.set(sessionID, {
          id: "shared", status: resuming ? "paused" : "active", objective: brief.objective,
          updatedAt: 501, rounds: 0, maxRounds: 20, boot: "boot_1",
        })
        const target = root?.id ?? missionID
        const before = structuredClone(h.storageData)
        const goals = structuredClone(h.goals)
        const counts = () => [h.commands.length, h.prompts.length, h.interruptedSessions.length,
          h.deletedAutomations.length, h.automations.size, h.rpcEvents.length]
        const initial = counts()
        await assert.rejects(h.callRpc("control", {
          missionID: target, action: action === "graceful" ? "pause" : action, graceful: action === "graceful",
          expectedRevision: (await read(h, target)).revision,
        }), conflict)
        assert.deepEqual(counts(), initial)
        assert.deepEqual(h.goals, goals)
        assert.deepEqual(h.storageData, before)
      } finally { await h.dispose() }
    })
  }
}

it("allows graceful pause, resume and stop with a historical migrated coordinator", async () => {
  const { h, missionID, oldID, saved } = await sharedCoordinator("running", "finished", true)
  try {
    const old = saved(oldID)
    await h.callRpc("control", { missionID, action: "pause", graceful: true })
    assert.equal(saved().status, "paused")
    assert.equal((await control(h, missionID, "resume")).mission.status, "running")
    assert.equal((await control(h, missionID, "stop")).mission.status, "stopped")
    assert.deepEqual(saved(oldID), old)
  } finally { await h.dispose() }
})

for (const end of ["complete", "clear"]) {
  for (const change of ["none", "rename old", "delete old", "session deleted", "owner changed", "start refused"]) {
    it(`confirms only the current migrated coordinator's last pass (${end}, ${change})`, async () => {
      const { h, sessionID, oldID, saved, tick } = await sharedCoordinator()
      try {
        const old = await read(h, oldID)
        assert.deepEqual([old.sessionID, old.status, saved().launchLimit], [sessionID, "completed", 1])
        assert.equal((await tick()).outcome, "fired")
        const goal = h.goals.get(sessionID)!
        const session = h.sessions.get(sessionID)!
        const busy = DateTime.makeUnsafe(goal.updatedAt + 1)
        session.time = { busy }
        h.goals.set(sessionID, end === "clear" ? null : { ...goal, status: "complete", updatedAt: goal.updatedAt + 2 })
        await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
        if (change === "rename old") await h.callRpc("update", { missionID: oldID, title: "Archived" })
        if (change === "delete old") await h.callRpc("delete", { missionID: oldID })
        if (change === "session deleted") await h.emitSessionDeleted(sessionID)
        if (change === "owner changed") session.metadata = { "codenomad.mission": { missionID: oldID } }
        if (change === "start refused") {
          const other = await reload(h)
          try {
            await assert.rejects(control(other, oldID, "start"), conflict)
            assert.deepEqual(await read(other, oldID), old)
            assert.equal(other.commands.length + other.prompts.length, 0)
          } finally { await other.dispose() }
        }
        assert.equal(saved().status, "running")
        session.time = { busy, idle: DateTime.makeUnsafe(goal.updatedAt + 3) }
        await h.emitSessionIdle(sessionID)
        const lost = change === "session deleted" || change === "owner changed"
        if (lost) await new Promise(resolve => setTimeout(resolve, 100))
        else await waitUntil(() => saved().status === "completed", 500)
        const expected = lost ? "running" : "completed"
        assert.deepEqual([saved().status, saved().runs.at(-1)?.status], [expected, expected])
        assert.equal(h.automations.size, 0)
        assert.deepEqual(h.removedSessions, [])
        assert.deepEqual(h.interruptedSessions, [])
      } finally { await h.dispose() }
    })
  }
}

it("admits only one of two simultaneous Starts and still routes reports and Stop to the winner", async () => {
  const { h, sessionID, missionID, oldID } = await sharedCoordinator("finished")
  const other = await reload(h)
  try {
    const results = await Promise.allSettled([control(h, missionID, "start"), control(other, oldID, "start")])
    assert.equal(results.filter(result => result.status === "fulfilled").length, 1)
    const [winner, loser] = results[0].status === "fulfilled" ? [missionID, oldID] : [oldID, missionID]
    assert.equal(h.prompts.length + other.prompts.length, 1)
    const report = await h.callTool("mission_report", { outcome: "progress", summary: "Working" }, sessionID)
    assert.equal(report.mission.id, winner)
    assert.equal((await control(h, winner, "stop")).mission.status, "stopped")
    assert.equal((await control(other, loser, "start")).mission.status, "running")
  } finally { await other.dispose(); await h.dispose() }
})

it("rejects a scheduled admission with another live coordinator without consuming the launch", async () => {
  const { h, saved, tick } = await sharedCoordinator("running", "paused")
  try {
    const before = saved()
    await assert.rejects(tick, /coordinator|ambiguous/i)
    assert.deepEqual(saved(), before)
    assert.equal(h.commands.length + h.prompts.length, 0)
  } finally { await h.dispose() }
})

it("refuses a shared Start from mission_manage while the owner is paused and after it resumes", async () => {
  const { h, sessionID, missionID, oldID, tick } = await sharedCoordinator()
  try {
    await tick()
    await h.callRpc("control", { missionID, action: "pause", graceful: true })
    for (const status of ["paused", "running"]) {
      if (status === "running") await control(h, missionID, "resume")
      const before = h.commands.length
      await assert.rejects(h.callTool("mission_manage", {
        action: "control", missionID: oldID, controlAction: "start",
      }, sessionID), /coordinator/i)
      assert.equal(h.commands.length, before)
      assert.equal((await read(h, missionID)).status, status)
    }
    assert.equal((await control(h, missionID, "stop")).mission.status, "stopped")
  } finally { await h.dispose() }
})

for (const when of ["renewal", "closing read"]) {
  it(`rejects another instance's live coordinator claim during ${when}`, async () => {
    const { h, sessionID, saved, tick, oldID, oldKey } = await sharedCoordinator()
    try {
      await tick()
      const session = h.sessions.get(sessionID)!
      const historical = h.storageData.get(oldKey)!
      const goal = h.goals.get(sessionID)!
      const busy = DateTime.makeUnsafe(goal.updatedAt + 1)
      session.time = { busy }
      h.goals.set(sessionID, { ...goal, status: "paused", reason: "No progress" })
      const idle = () => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
      await idle()
      session.time = { busy, idle: DateTime.makeUnsafe(goal.updatedAt + 2) }
      let reads = 0, injected = false
      const get = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (input.sessionID !== sessionID || ++reads !== (when === "renewal" ? 1 : 2)) return
          // A separate writer has committed the competing claim before its local emission.
          const claim = { ...saved(oldID), status: "running", runs: [{ ...saved().runs.at(-1), id: "run_other" }] }
          h.storageData.set(oldKey, JSON.parse(JSON.stringify(claim)))
          h.goals.set(sessionID, { ...goal, status: "complete", updatedAt: goal.updatedAt + 4 })
          if (when === "renewal") {
            session.time = { busy: DateTime.makeUnsafe(goal.updatedAt + 3) }
            await idle()
            session.time.idle = DateTime.makeUnsafe(goal.updatedAt + 5)
          }
          injected = true
        }))),
      })
      await h.emitSessionIdle(sessionID)
      await waitUntil(() => injected, 500)
      await new Promise(resolve => setTimeout(resolve, 100))
      assert.deepEqual([saved().status, saved().runs.at(-1)?.status, saved(oldID).status], ["running", "running", "running"])
      h.storageData.set(oldKey, historical)
      await h.emitSessionIdle(sessionID)
      await new Promise(resolve => setTimeout(resolve, 100))
      assert.equal(saved().status, "running")
    } finally { await h.dispose() }
  })
}

for (const action of ["pause", "stop"]) {
  it(`interrupts a coordinator executing its own tasks only once during ${action}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      for (const key of ["first", "second"]) {
        await h.callTool("mission_task", { action: "create", key, sessionID: m.sessionID, status: "running" }, m.sessionID)
      }
      const { mission } = await control(h, m.id, action)
      assert.equal(mission.status, action === "pause" ? "paused" : "stopped")
      assert.deepEqual(h.interruptedSessions, [m.sessionID])
      assert.deepEqual(mission.nodes.map((n: { status: string }) => n.status), Array(2).fill(action === "pause" ? "running" : "cancelled"))
    } finally { await h.dispose() }
  })
}

it("settles a completed child's own remaining task without interrupting an unrelated coordinator", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const other = await h.callRpc("create", brief)
    const task = { action: "create", key: "work", sessionID: child.sessionID, status: "running" }
    await h.callTool("mission_task", task, child.sessionID)
    await h.callTool("mission_report", done, child.sessionID)
    h.sessions.get(child.sessionID)!.time = { busy: DateTime.makeUnsafe(100) }
    await h.callTool("mission_task", task, other.sessionID)
    await assert.rejects(control(h, root.id, "stop"), conflict)
    assert.deepEqual(h.interruptedSessions, [root.sessionID])
    await h.callTool("mission_task", { action: "update", key: task.key, status: "cancelled" }, other.sessionID)
    await control(h, root.id, "stop")
    assert.deepEqual(h.interruptedSessions, [root.sessionID, child.sessionID])
    const settled = await read(h, child.id)
    assert.equal(settled.status, "completed")
    assert.equal(settled.nodes[0].status, "cancelled")
  } finally { await h.dispose() }
})

const registrationCases = ["first", "sibling", "rename", "rename after dispatch", "resume", "resume relative"]
for (const edit of registrationCases) for (const native of [false, true]) {
  it(`moves the coordinator for a due tick during registration (${edit}, native: ${native})`, async () => {
    const { storageData, mission } = journals()
    mission("root")
    mission("middle", "root")
    let now = Date.UTC(2026, 11, 12, 14)
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true, now: () => now })
    let entered!: () => void, release!: () => void
    const created = new Promise<void>(resolve => { entered = resolve })
    const wait = new Promise<void>(resolve => { release = resolve })
    try {
      const m = await read(h, "msn_middle")
      h.sessions.set(m.sessionID, { id: m.sessionID, title: "Middle", projectID, parentID: "ses_root" })
      const rule = { id: "once", name: "Once", kind: "mission", enabled: true,
        trigger: { type: "at", at: edit === "resume relative" ? "in 1 minute" : new Date(now + 60_000).toISOString() } }
      const sibling = { ...rule, id: "later", name: "Later", trigger: { type: "every", every: "1 day" } }
      const update = (schedules: unknown[]) => h.callRpc("update", { missionID: m.id, schedules })
      const initial = await update([edit === "first" ? sibling : rule])
      await h.callTool("mission_report", done, m.sessionID)
      const resume = edit.startsWith("resume")
      if (resume) await control(h, m.id, "pause")
      const api = h.ctx.experimental.automation, create = api.create
      Object.assign(api, { create: (args: Parameters<typeof create>[0]) => {
        Object.assign(api, { create })
        return create(args).pipe(Effect.tap(() => Effect.promise(() => { entered(); return wait })))
      } })
      const rename = edit.startsWith("rename")
      const pending = resume ? control(h, m.id, "resume") : update(rename ? [{ ...rule, name: "New" }] : [rule, sibling])
      await created
      now += 60_000
      const origin = [...h.automations.values()].find(a => a.name === (rename ? "New" : "Once"))!.id
      const args = tickArgs(h, origin)
      if (edit === "rename after dispatch") h.automations.delete(origin)
      const tick = (id?: string) =>
        h.callTool("codenomad_mission_tick", id ? { missionID: m.id, scheduleID: rule.id } : args, m.sessionID, id)
      const stale = native && rename ? tick(initial.schedules[0].automationID) : undefined
      const due = tick(native ? origin : undefined).catch(error => ({ outcome: error.message }))
      await setImmediate()
      release()
      await pending
      if (stale) assert.equal((await stale).outcome, "skipped")
      assert.equal((await due).outcome, "fired")
      const moved = await read(h, m.id)
      assert.notEqual(moved.sessionID, m.sessionID)
      assert.equal(moved.schedules[0].lastTickAt, now)
      assert.equal(h.prompts.filter(p => p.sessionID === moved.sessionID).length, 1)
    } finally { release(); await h.dispose() }
  })
}

const moveCases = ["none", "session", "child", "parent", "running", "registration", "other session"]
for (const date of ["absolute", "relative"]) for (const native of [false, true]) for (const lost of moveCases) {
  it(`consumes a due ${date} one-shot once when moving its coordinator (native: ${native}, receipt: ${lost})`, async () => {
    const { storageData, mission } = journals()
    mission("root")
    mission("middle", "root")
    if (lost === "child") mission("child", "middle")
    let now = Date.UTC(2026, 11, 12, 14)
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true, now: () => now })
    try {
      const m = await read(h, "msn_middle")
      h.sessions.set(m.sessionID, { id: m.sessionID, title: "Middle", projectID, parentID: "ses_root" })
      const at = date === "absolute" ? new Date(now + 60_000).toISOString() : "in 1 minute"
      const rule = { id: "once", name: "Once", kind: "mission", enabled: true, trigger: { type: "at", at } }
      const sibling = { ...rule, id: "later", trigger: { type: "every", every: "1 day" } }
      const schedules = lost === "registration" || lost === "other session" ? [rule, sibling] : [rule]
      await h.callRpc("update", { missionID: m.id, schedules })
      await h.callTool("mission_report", done, m.sessionID)
      const idle = await read(h, m.id)
      const old = idle.schedules[0].automationID
      assert.ok(old)
      const args = tickArgs(h, old)
      const tick = (sid: string, origin?: string) =>
        h.callTool("codenomad_mission_tick", origin ? { missionID: m.id, scheduleID: rule.id } : args, sid, origin)
      now += 60_000
      if (native) assert.equal((await tick(m.sessionID, "aut_obsolete")).outcome, "skipped")
      const { set } = h.ctx.storage
      let injected = false
      Object.assign(h.ctx.storage, { set: (key: string, value: Schema.Json) => {
        const doc = value as unknown as MissionDocV3
        const target = lost === "child" ? "msn_child" : lost === "parent" || lost === "running" ? "msn_root" : m.id
        if (injected || lost === "none" || !key.endsWith(`/${target}`)
          || (lost === "running" && !doc.nodes.some(n => n.kind === "mission" && n.childMissionID === m.id && n.status === "running"))
          || (lost === "registration" && !doc.schedules[1]?.automationID)) return set(key, value)
        injected = true
        if (lost === "other session") return set(key, value).pipe(Effect.andThen(
          set(key, { ...doc, sessionID: "ses_other" } as Schema.Json),
        ))
        return set(key, value).pipe(Effect.andThen(Effect.fail(new Error("lost receipt"))))
      } })
      const result = await tick(m.sessionID, native ? old : undefined)
      assert.equal(injected, lost !== "none")
      const moved = await read(h, m.id)
      if (lost === "other session") {
        assert.equal(result.outcome, "skipped")
        assert.equal(moved.sessionID, "ses_other")
        assert.ok(!h.prompts.some(p => p.sessionID === "ses_other"))
        assert.equal(moved.launches, idle.launches)
        assert.equal(moved.schedules[0].lastTickAt, undefined)
        return
      }
      assert.equal(result.outcome, "fired")
      assert.notEqual(moved.sessionID, m.sessionID)
      assert.equal((await read(h, "msn_root")).nodes[0].sessionID, moved.sessionID)
      if (lost === "child") {
        const child = h.storageData.get(missionDocKey(projectTokenFor(projectID, projectCanonical), "msn_child"))
        assert.equal((child as unknown as MissionDocV3).nativeParentSessionID, m.sessionID)
      }
      assert.equal(moved.schedules[0].lastTickAt, now)
      assert.equal(moved.schedules[0].automationID, undefined)
      assert.equal(h.automations.size, schedules.length - 1)
      await h.callTool("mission_report", done, moved.sessionID)
      now += 60_000
      await assert.rejects(tick(m.sessionID, old), /owning Mission session/)
      assert.equal((await tick(moved.sessionID, native ? old : undefined)).outcome, "skipped")
      assert.equal((await read(h, m.id)).launches, idle.launches + 1)
      assert.equal(h.automations.size, schedules.length - 1)
    } finally { await h.dispose() }
  })
}

for (const foreign of [false, true]) for (const native of [false, true]) {
  it(`preserves the original parent of a migrated grandchild when a tick replaces its coordinator (foreign: ${foreign}, native: ${native})`, async () => {
    const { storageData, mission } = journals()
    mission("root")
    mission("middle", "root")
    mission("child", "middle")
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
    try {
      const middle = await read(h, "msn_middle")
      const child = await read(h, "msn_child")
      assert.equal(child.parentID, middle.id)
      for (const [id, parentID] of [["ses_root", undefined], ["ses_middle", "ses_root"], ["ses_child", "ses_middle"]] as const) {
        h.sessions.set(id, { id, title: id, projectID, parentID })
      }
      const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }
      await h.callRpc("update", { missionID: middle.id, schedules: [daily] })
      await h.callTool("mission_report", done, middle.sessionID)
      const idle = await read(h, middle.id)
      assert.equal(idle.status, "idle")
      const origin = native ? idle.schedules[0].automationID : undefined
      const args = origin ? { missionID: middle.id, scheduleID: daily.id } : tickArgs(h, idle.schedules[0].automationID)
      const result = await h.callTool("codenomad_mission_tick", args, middle.sessionID, origin)
      assert.equal(result.outcome, "fired")
      const replacement = (await read(h, middle.id)).sessionID
      assert.notEqual(replacement, middle.sessionID)
      const next = await reload(h)
      try {
        if (foreign) {
          next.sessions.get(child.sessionID)!.parentID = replacement
          await assert.rejects(control(next, "msn_root", "stop"), conflict)
          assert.ok(!next.interruptedSessions.includes(child.sessionID))
          next.sessions.get(child.sessionID)!.parentID = middle.sessionID
        }
        await control(next, "msn_root", "stop")
        for (const id of ["msn_root", middle.id, child.id]) assert.equal((await read(next, id)).status, "stopped")
        assert.deepEqual(next.interruptedSessions.sort(), ["ses_root", replacement, child.sessionID].sort())
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

for (const retry of [false, true]) {
  it(`retains the executing migrated worker across cancellation and reload (refusal: ${retry})`, async () => {
    const { storageData, mission } = journals()
    for (const name of ["old", "work"]) {
      const event = mission(name)
      event("task.created", { task: { key: name, title: name } })
      event("task.dispatching", { taskKey: name, actor: { sessionID: worker } })
      if (name === "old") {
        event("task.reported", { report: { taskKey: name, sessionId: worker, ...done } })
        event("mission.finished", done)
      }
    }
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
    try {
      for (const id of ["ses_work", worker]) h.sessions.set(id, { id, title: id, projectID })
      const old = await read(h, "msn_old")
      assert.equal((await h.callTool("mission_read", {}, worker)).mission.id, "msn_work")
      if (retry) {
        const interrupt = h.ctx.session.interrupt
        Object.assign(h.ctx.session, {
          interrupt: (input: Parameters<typeof interrupt>[0]) =>
            input.sessionID === worker ? Effect.fail(new Error("refused")) : interrupt(input),
        })
        await assert.rejects(control(h, "msn_work", "stop"), conflict)
      } else await control(h, "msn_work", "stop")
      const next = await reload(h)
      try {
        if (retry) assert.equal((await control(next, "msn_work", "stop")).mission.status, "stopped")
        assert.deepEqual(next.interruptedSessions, retry ? [worker] : [])
        assert.equal((await next.callTool("mission_report", done, worker)).report.nodeKey, "work")
        assert.equal((await read(next, "msn_work")).nodes[0].status, "cancelled")
        assert.deepEqual(await read(next, "msn_old"), old)
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

for (const start of ["update", "progress", "queued reports"]) {
  it(`attributes late results by execution rather than preassignment (${start})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      h.sessions.set(worker, { id: worker, title: "Work", projectID })
      const task = (action: string, key: string, fields = {}) => h.callTool("mission_task", { action, key, ...fields }, m.sessionID)
      await task("create", "first")
      await task("create", "second", { sessionID: worker, blockedBy: ["first"] })
      await task("update", "first", { sessionID: worker, status: "running" })
      await h.callTool("mission_report", { ...done, taskKey: "first" }, m.sessionID)
      if (start === "queued reports") {
        await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
        const command = h.ctx.session.command
        Object.assign(h.ctx.session, {
          command: (input: Parameters<typeof command>[0]) => input.text !== "resume" ? command(input)
            : Effect.promise(async () => {
              await h.callTool("mission_report", { outcome: "progress", summary: "Started" }, worker)
              await h.callTool("mission_report", done, worker)
            }).pipe(Effect.andThen(command(input))),
        })
        const before = h.prompts.length
        await control(h, m.id, "resume")
        const current = await read(h, m.id)
        assert.equal(current.nodes[1].status, "completed")
        assert.equal(h.prompts.length - before, 2)
        assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, "second")
        return
      }
      if (start === "update") await task("update", "second", { status: "running" })
      else await h.callTool("mission_report", { outcome: "progress", summary: "Started" }, worker)
      await control(h, m.id, "stop")
      for (const fields of [{}, { taskKey: "second" }]) {
        assert.equal((await h.callTool("mission_report", { ...done, ...fields }, worker)).report.nodeKey, "second")
      }
      assert.deepEqual((await read(h, m.id)).nodes.map((n: { status: string }) => n.status), ["completed", "cancelled"])
    } finally { await h.dispose() }
  })
}

for (const parent of [null, "msn_other"]) {
  for (const native of ["original", "foreign"]) {
    it(`checks the ${native} native parent after moving a migrated child to ${parent}`, async () => {
      const { storageData, mission } = journals()
      mission("root")
      mission("other")
      mission("child", "root")
      const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
      try {
        const child = await read(h, "msn_child")
        assert.equal(child.parentID, "msn_root")
        h.sessions.set(child.sessionID, {
          id: child.sessionID, title: "Child", projectID, parentID: native === "original" ? "ses_root" : "ses_other",
        })
        await h.callRpc("update", { missionID: child.id, parentID: parent, expectedRevision: child.revision })
        const next = await reload(h)
        try {
          if (native === "original") {
            assert.equal((await control(next, child.id, "pause")).mission.status, "paused")
            assert.equal((await control(next, child.id, "stop")).mission.status, "stopped")
            assert.deepEqual(next.interruptedSessions, [child.sessionID, child.sessionID])
          } else {
            for (const action of ["pause", "stop"]) await assert.rejects(control(next, child.id, action), conflict)
            assert.deepEqual(next.interruptedSessions, [])
          }
        } finally { await next.dispose() }
      } finally { await h.dispose() }
    })
  }
}

it("recognizes the retained coordinator's marker after deletion, adoption and reload", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const original = await h.callRpc("create", brief)
    const sessionID = original.sessionID
    const marker = h.sessions.get(sessionID)!.metadata
    assert.ok(marker)
    await h.callRpc("delete", { missionID: original.id, deleteSessions: false })
    const adopted = await h.callRpc("create", { ...brief, sessionID })
    const next = await reload(h)
    try {
      assert.equal((await control(next, adopted.id, "pause")).mission.status, "paused")
      const session = next.sessions.get(sessionID)!
      session.metadata = { "codenomad.mission": { missionID: "msn_foreign" } }
      await assert.rejects(control(next, adopted.id, "stop"), conflict)
      assert.deepEqual(next.interruptedSessions, [sessionID])
      session.metadata = marker
      assert.equal((await control(next, adopted.id, "stop")).mission.status, "stopped")
      assert.deepEqual(next.interruptedSessions, [sessionID, sessionID])
    } finally { await next.dispose() }
  } finally { await h.dispose() }
})

it("does not adopt another conversation presenting a retained coordinator's marker", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    await h.callRpc("delete", { missionID: m.id, deleteSessions: false })
    h.sessions.set(worker, { ...h.sessions.get(m.sessionID)!, id: worker })
    await assert.rejects(h.callRpc("create", { ...brief, sessionID: worker }), conflict)
    assert.ok(!h.interruptedSessions.includes(worker))
  } finally { await h.dispose() }
})
