import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect, Schema } from "effect"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
import { nextPassPlan } from "./runtime-schedule"
import type { MissionDocV3 } from "./schema"
import { createMockPluginHarness } from "./test-harness"

const brief = { title: "Review", objective: "Verify" }
const conflict = { data: { code: "conflict" } }
const stale = { data: { code: "revision-conflict" } }
const control = CODENOMAD_MISSIONS_V3_RPC.methods.control
const document = CODENOMAD_MISSIONS_V3_RPC.methods.document
const inventory = CODENOMAD_MISSIONS_V3_RPC.methods.inventory

for (const outcome of ["completed", "failed"]) {
  it(`retries only unconfirmed workers when a child ${outcome} during the first Stop`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      const read = async (missionID: string) => (await h.callRpc("get", { missionID })).mission
      const stop = async () => h.callRpc("control", {
        missionID: root.id, action: "stop", expectedRevision: (await read(root.id)).revision,
      })
      for (const key of ["first", "busy", "idle", "done"]) {
        const sessionID = `ses_${key}`
        h.sessions.set(sessionID, {
          id: sessionID, title: key, parentID: child.sessionID, projectID: child.projectID,
          time: { busy: DateTime.makeUnsafe(100), ...(key === "idle" ? { idle: DateTime.makeUnsafe(200) } : {}) },
        })
        await h.callTool("mission_task", { action: "create", key, status: "running", sessionID }, child.sessionID)
      }
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, "ses_done")
      const { command, interrupt } = h.ctx.session
      let failed = false
      let denials = 2
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => {
          if (input.sessionID !== child.sessionID || input.text !== "clear" || failed) return command(input)
          failed = true
          return Effect.promise(() => h.callTool("mission_report", { outcome, summary: "Settled" }, child.sessionID))
            .pipe(Effect.andThen(Effect.fail(new Error("clear refused"))))
        },
        interrupt: (input: Parameters<typeof interrupt>[0]) => input.sessionID === "ses_busy" && denials-- > 0
          ? Effect.fail(new Error("still busy")) : interrupt(input),
      })
      await assert.rejects(stop(), conflict)
      assert.equal((await read(child.id)).status, outcome)
      for (let attempt = 0; attempt < 2; attempt++) {
        await assert.rejects(stop(), conflict)
        assert.equal((await read(root.id)).status, "paused")
        assert.equal((await read(child.id)).status, outcome)
      }
      assert.equal((await stop()).mission.status, "stopped")
      const settled = await read(child.id)
      assert.deepEqual([settled.status, settled.runs.at(-1).status, settled.summary], [outcome, outcome, "Settled"])
      assert.deepEqual(settled.nodes.map((n: { status: string }) => n.status), ["cancelled", "cancelled", "cancelled", "completed"])
      assert.deepEqual(h.interruptedSessions, [root.sessionID, "ses_first", "ses_busy"])
    } finally { await h.dispose() }
  })
}

it("keeps a worker completion received while repairing a terminal child on the parent's retry", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const read = async (missionID: string) => (await h.callRpc("get", { missionID })).mission
    const stop = async () => h.callRpc("control", {
      missionID: root.id, action: "stop", expectedRevision: (await read(root.id)).revision,
    })
    const sessionID = "ses_worker"
    h.sessions.set(sessionID, {
      id: sessionID, title: "Work", projectID: child.projectID, parentID: child.sessionID, time: { busy: DateTime.makeUnsafe(100) },
    })
    await h.callTool("mission_task", { action: "create", key: "work", status: "running", sessionID }, child.sessionID)
    await h.callTool("mission_task", { action: "create", key: "next", blockedBy: ["work"] }, child.sessionID)
    const command = h.ctx.session.command
    let attempts = 0
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => {
        if (input.text !== "clear" || input.sessionID !== child.sessionID) return command(input)
        if (++attempts === 2) return Effect.fail(new Error("still refused"))
        const submit = () => h.callTool("mission_report", { outcome: "completed", summary: `Result ${attempts}` },
          attempts === 1 ? child.sessionID : sessionID)
        return Effect.promise(submit).pipe(Effect.andThen(attempts === 1 ? Effect.fail(new Error("refused")) : command(input)))
      },
    })
    await assert.rejects(stop(), conflict)
    assert.equal((await stop()).mission.status, "stopped")
    const current = await read(child.id)
    assert.deepEqual(current.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
    assert.equal(current.status, "completed")
    assert.deepEqual(h.interruptedSessions, [root.sessionID])
  } finally { await h.dispose() }
})

it("rechecks the assignment after reading activity and protects it against a competing owner", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const outside = await h.callRpc("create", brief)
    const sessionID = "ses_worker"
    h.sessions.set(sessionID, {
      id: sessionID, title: "Work", projectID: child.projectID, parentID: child.sessionID, time: { busy: DateTime.makeUnsafe(100) },
    })
    const task = { action: "create", key: "work", status: "running", sessionID }
    await h.callTool("mission_task", task, child.sessionID)
    const done = { outcome: "completed", summary: "Done" }
    await h.callTool("mission_report", done, child.sessionID)
    const get = h.ctx.session.get
    let raced = false
    Object.assign(h.ctx.session, {
      get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID !== sessionID || raced) return
        raced = true
        await assert.rejects(h.callTool("mission_task", task, outside.sessionID))
        await h.callTool("mission_report", done, sessionID)
      }))),
    })
    await h.callRpc("control", { missionID: root.id, action: "stop" })
    assert.ok(raced)
    assert.deepEqual(h.interruptedSessions, [root.sessionID])
    assert.equal((await h.callRpc("get", { missionID: child.id })).mission.nodes[0].status, "completed")
  } finally { await h.dispose() }
})

for (const other of ["coordinator", "assignment", "foreign parent", "foreign marker", "unknown activity"]) {
  it(`cannot interrupt a terminal child's worker without verified ownership and activity: ${other}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      const outside = await h.callRpc("create", brief)
      const sessionID = other === "coordinator" ? outside.sessionID : "ses_shared"
      if (other !== "unknown activity") h.sessions.set(sessionID, {
        id: sessionID, title: "Work", projectID: child.projectID, time: { busy: DateTime.makeUnsafe(100) },
        ...(other === "foreign parent" ? { parentID: outside.sessionID } : {}),
        ...(other === "foreign marker" ? { metadata: { "codenomad.mission": { missionID: outside.id } } } : {}),
      })
      const task = { action: "create", key: "work", status: "running", sessionID }
      await h.callTool("mission_task", task, child.sessionID)
      await h.callTool("mission_report", { outcome: "completed", summary: "Settled" }, child.sessionID)
      if (other === "assignment") await h.callTool("mission_task", task, outside.sessionID)
      await assert.rejects(h.callRpc("control", { missionID: root.id, action: "stop" }), conflict)
      assert.deepEqual(h.interruptedSessions, [root.sessionID])
      assert.equal((await h.callRpc("get", { missionID: outside.id })).mission.status, "running")
    } finally { await h.dispose() }
  })
}

for (const reporter of ["worker", "coordinator"]) {
  it(`honours a ${reporter} completion and its notification when it invalidates a conditional Stop`, async () => {
    let report: (() => Promise<void>) | undefined
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      beforeGoalRead: async () => {
        const run = report
        report = undefined
        await run?.()
      },
    })
    try {
      const parent = await h.callRpc("create", brief)
      const m = await h.callRpc("create", { ...brief, parentID: parent.id })
      if (reporter === "worker") {
        await h.callTool("mission_task", { action: "create", key: "first", status: "running", sessionID: "ses_worker" }, m.sessionID)
        await h.callTool("mission_task", { action: "create", key: "next", blockedBy: ["first"] }, m.sessionID)
      }
      const read = async () => (await h.callRpc("get", { missionID: m.id })).mission
      const expectedRevision = (await read()).revision
      const count = h.prompts.length
      report = async () => {
        await h.callTool("mission_report", { outcome: "completed", summary: "Done before Stop" },
          reporter === "worker" ? "ses_worker" : m.sessionID)
      }
      await assert.rejects(h.callRpc("control", { missionID: m.id, action: "stop", expectedRevision }), stale)
      const current = await read()
      assert.equal(current.revision, expectedRevision + 1)
      assert.equal(current.reports.at(-1)?.summary, "Done before Stop")
      assert.deepEqual(h.interruptedSessions, [])
      if (reporter === "worker") {
        assert.deepEqual(current.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
        assert.equal(current.status, "running")
        assert.equal(h.goals.get(m.sessionID)?.status, "active")
      } else {
        assert.equal(current.status, "completed")
        assert.equal(current.runs.at(-1)?.status, "completed")
        assert.equal((await h.callRpc("get", { missionID: parent.id })).mission.nodes[0].status, "completed")
      }
      assert.deepEqual(h.prompts.slice(count).map(p => p.sessionID), [reporter === "worker" ? m.sessionID : parent.sessionID])
      assert.match(h.prompts.at(-1)!.text, /Done before Stop/)
    } finally { await h.dispose() }
  })
}

for (const direct of [false, true]) {
  it(`archives child progress during the conditional Stop read exactly once (direct edit: ${direct})`, async () => {
    let submit: (() => Promise<void>) | undefined
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      beforeGoalRead: async () => {
        const run = submit
        submit = undefined
        await run?.()
      },
    })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      await h.callTool("mission_task", { action: "create", key: "work", status: "running" }, child.sessionID)
      const expectedRevision = (await h.callRpc("get", { missionID: root.id })).mission.revision
      submit = async () => {
        await h.callTool("mission_report", { taskKey: "work", outcome: "progress", summary: "Applied" }, child.sessionID)
        if (direct) await h.callTool("mission_task", { action: "update", key: "work", summary: "Edited" }, child.sessionID)
      }
      await h.callRpc("control", { missionID: root.id, action: "stop", expectedRevision })
      await h.callTool("mission_report", { taskKey: "work", outcome: "completed", summary: "Late" }, child.sessionID)
      const saved: MissionDocV3 = (await h.callRpc("get", { missionID: child.id })).mission
      const task = saved.nodes[0]!
      assert.deepEqual([task.status, task.summary], ["cancelled", direct ? "Edited" : "Applied"])
      assert.deepEqual(saved.reports.map(r => r.late), [false, true])
      assert.deepEqual(nextPassPlan(saved).reports.map(r => r.summary),
        direct ? ["Applied", "Edited", "Late"] : ["Applied", "Late"])
      assert.ok(task.updatedAt >= saved.reports[0]!.createdAt)
    } finally { await h.dispose() }
  })
}

it("keeps late progress as evidence without reopening a blocked task during or after Stop", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    const worker = "ses_worker"
    await h.callTool("mission_task", { action: "create", key: "work", sessionID: worker, status: "running" }, m.sessionID)
    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    await h.callTool("mission_report", { outcome: "blocked", summary: "Waiting" }, worker)
    const get = async () => (await h.callRpc("get", { missionID: m.id })).mission
    const stop = async () => h.callRpc("control", { missionID: m.id, action: "stop", expectedRevision: (await get()).revision })
    const interrupt = h.ctx.session.interrupt
    Object.assign(h.ctx.session, { interrupt: () => Effect.fail(new Error("refused")) })
    await assert.rejects(stop(), conflict)
    await h.callTool("mission_report", { outcome: "progress", summary: "Late worker" }, worker)
    const late = await h.callTool("mission_report", { taskKey: "work", outcome: "progress", summary: "Late coordinator" }, m.sessionID)
    assert.ok(!("pendingStopSessionIDs" in late.mission))
    const view = await h.callTool("mission_read", {}, m.sessionID)
    assert.ok(!("pendingStopSessionIDs" in view.mission) && !("pendingStopSessionIDs" in view.tree[0]))
    const pending = await get()
    assert.equal(pending.nodes[0].status, "blocked")
    assert.equal(pending.nodes[0].summary, "Waiting")
    assert.equal(pending.status, "paused")
    await assert.rejects(h.callTool("mission_task", { action: "update", key: "work", status: "running" }, m.sessionID))
    await assert.rejects(h.callRpc("create", { ...brief, parentID: m.id }), conflict)
    Object.assign(h.ctx.session, { interrupt })
    const result = await stop()
    assert.equal(result.mission.status, "stopped")
    await assert.rejects(h.callTool("mission_task", { action: "update", key: "work", status: "running" }, m.sessionID))
    await h.callTool("mission_report", { outcome: "progress", summary: "After Stop" }, worker)
    const stopped = await get()
    assert.equal(stopped.nodes[0].status, "blocked")
    assert.equal(stopped.status, "stopped")
    assert.deepEqual(stopped.reports.map((r: { summary: string }) => r.summary),
      ["Waiting", "Late worker", "Late coordinator", "After Stop"])
    assert.deepEqual(stopped.reports.map((r: { late?: boolean }) => r.late), [false, true, true, true])
    assert.deepEqual(h.interruptedSessions, [m.sessionID])
    assert.equal(h.prompts.length, 1)
  } finally { await h.dispose() }
})

it("keeps reports re-entering an admitted Stop during goal clearing as evidence only", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Work", projectID: m.projectID, parentID: m.sessionID })
    const { mission } = await h.callTool("mission_task", {
      action: "create", key: "work", sessionID: "ses_worker", status: "running",
    }, m.sessionID)
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.text !== "clear") return
        await h.callTool("mission_report", { outcome: "completed", summary: "Worker result" }, "ses_worker")
        await h.callTool("mission_report", { outcome: "completed", summary: "Coordinator result" }, m.sessionID)
      }))),
    })
    const { mission: stopped } = await h.callRpc("control", { missionID: m.id, action: "stop", expectedRevision: mission.revision })
    assert.equal(stopped.status, "stopped")
    assert.equal(stopped.nodes[0].status, "cancelled")
    assert.deepEqual(stopped.reports.map((r: { summary: string }) => r.summary), ["Worker result", "Coordinator result"])
    assert.equal(stopped.reports[0].late, true)
    assert.deepEqual(h.interruptedSessions, ["ses_worker", m.sessionID])
    assert.equal(h.prompts.length, 1)
  } finally { await h.dispose() }
})

it("records the coordinator's final report during interruption without settling the pass", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    const interrupt = h.ctx.session.interrupt
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) => interrupt(input).pipe(Effect.tap(() => Effect.promise(async () => {
        await h.callTool("mission_report", { outcome: "completed", summary: "Last evidence" }, m.sessionID)
      }))),
    })
    const { mission } = await h.callRpc("control", { missionID: m.id, action: "stop", expectedRevision: m.revision })
    assert.equal(mission.reports.at(-1)?.summary, "Last evidence")
    assert.equal(mission.status, "stopped")
    assert.equal(mission.runs.at(-1).status, "stopped")
    assert.equal(mission.summary, undefined)
  } finally { await h.dispose() }
})

it("refuses a tree resume before waking the parent when a descendant has an unfinished Stop", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const grand = await h.callRpc("create", { ...brief, parentID: child.id })
    const get = async () => h.callRpc("get", { missionID: root.id })
    await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
    const interrupt = h.ctx.session.interrupt
    Object.assign(h.ctx.session, { interrupt: () => Effect.fail(new Error("refused")) })
    await assert.rejects(h.callRpc("control", { missionID: grand.id, action: "stop" }), conflict)
    const before = await get()
    const calls = h.commands.length
    const resume = (expectedRevision: number) => h.callRpc("control", { missionID: root.id, action: "resume", expectedRevision })
    await assert.rejects(resume(before.mission.revision - 1), stale)
    await assert.rejects(resume(before.mission.revision), conflict)
    assert.deepEqual(h.commands.slice(calls), [])
    assert.equal(h.goals.get(root.sessionID)?.status, "paused")
    assert.deepEqual(await get(), before)
    Object.assign(h.ctx.session, { interrupt })
    await h.callRpc("control", { missionID: grand.id, action: "stop" })
    // The preflight remains valid until the last child resumes.
    const command = h.ctx.session.command
    let blocked = false
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID !== root.sessionID || input.text !== "resume") return
        await assert.rejects(h.callRpc("control", { missionID: child.id, action: "stop" }), conflict)
        blocked = true
      }))),
    })
    await resume((await get()).mission.revision)
    assert.equal(blocked, true)
    assert.equal(h.goals.get(root.sessionID)?.status, "active")
    assert.equal(h.goals.get(child.sessionID)?.status, "active")
    assert.equal((await h.callRpc("get", { missionID: grand.id })).mission.status, "stopped")
  } finally { await h.dispose() }
})

it("projects an unfinished Stop at the same revision in inventory and detail between failed scheduled passes", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id, start: true, schedules: [{
      id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" },
    }] })
    await h.callTool("mission_report", { outcome: "failed", summary: "Failed pass" }, child.sessionID)
    const interrupt = h.ctx.session.interrupt
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) =>
        input.sessionID === child.sessionID ? Effect.fail(new Error("refused")) : interrupt(input),
    })
    await assert.rejects(h.callRpc("control", { missionID: root.id, action: "stop" }), conflict)
    const commands = h.commands.length
    const tick = await h.callTool("codenomad_mission_tick", { missionID: child.id, scheduleID: "daily" }, child.sessionID)
    assert.equal(tick.outcome, "skipped")
    assert.equal(h.commands.length, commands)
    const summaries = async () => Schema.encodeSync(inventory.output)(
      await h.callRpc("inventory", { view: "summaries", offset: 0 }))
    const page = await summaries()
    for (const missionID of [child.id, root.id]) {
      const row = page.missions.find(r => r.id === missionID)!
      const panel = Schema.encodeSync(document.output)(await h.callRpc("document", { missionID, panel: true }))
      assert.equal(row.revision, panel.mission.revision)
      assert.equal(row.status, "paused")
      assert.equal(row.stopPending, true)
      assert.equal(row.stopPending, panel.mission.stopPending)
      assert.ok(!("pendingStopSessionIDs" in row))
      if (missionID === child.id) {
        assert.equal(row.scheduled, true)
        assert.equal(row.runs.at(-1)?.status, "failed")
      }
    }
    Object.assign(h.ctx.session, { interrupt })
    await h.callRpc("control", { missionID: root.id, action: "stop" })
    assert.ok((await summaries()).missions.every(r => r.status === "stopped" && !("stopPending" in r)))
  } finally { await h.dispose() }
})

for (const refused of ["worker", "coordinator", "both"]) {
  it(`repairs only the interruptions refused by ${refused} after a plugin reload`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      const worker = "ses_worker"
      h.sessions.set(worker, { id: worker, title: "Work", projectID: m.projectID, parentID: m.sessionID })
      const { mission } = await h.callTool("mission_task", {
        action: "create", key: "work", sessionID: worker, status: "running",
      }, m.sessionID)
      const denied = refused === "both" ? [worker, m.sessionID] : [refused === "worker" ? worker : m.sessionID]
      const interrupt = h.ctx.session.interrupt
      const attempts: string[] = []
      Object.assign(h.ctx.session, {
        interrupt: (input: Parameters<typeof interrupt>[0]) => {
          attempts.push(input.sessionID)
          return denied.includes(input.sessionID) ? Effect.fail(new Error("refused")) : interrupt(input)
        },
      })
      const request = { missionID: m.id, action: "stop", expectedRevision: mission.revision }
      await assert.rejects(h.callRpc("control", request), conflict)
      assert.deepEqual(attempts, [worker, m.sessionID])
      const read = { missionID: m.id }
      const { mission: pending } = await h.callRpc("get", read)
      const panel = Schema.encodeSync(document.output)(await h.callRpc("document", { ...read, panel: true }))
      assert.equal(panel.mission.stopPending, true)
      assert.ok(!("pendingStopSessionIDs" in panel.mission))
      assert.equal(pending.status, "paused")
      assert.equal(pending.runs.at(-1).status, "running")
      assert.equal(h.goals.get(m.sessionID), null)
      const reloaded = await createMockPluginHarness({ storageData: h.storageData, goals: h.goals, skipStartupReconcile: true })
      try {
        for (const [id, session] of h.sessions) reloaded.sessions.set(id, session)
        await assert.rejects(reloaded.callRpc("control", request), stale)
        for (const action of ["resume", "start", "pause"]) {
          await assert.rejects(reloaded.callRpc("control", { ...read, action, expectedRevision: pending.revision }), conflict)
        }
        assert.deepEqual(reloaded.interruptedSessions, [])
        const result = Schema.encodeSync(control.output)(await reloaded.callRpc("control", {
          ...request, expectedRevision: pending.revision,
        }))
        assert.deepEqual(reloaded.interruptedSessions, denied)
        assert.deepEqual(reloaded.commands, [])
        assert.equal(result.mission?.status, "stopped")
        const settled = Schema.encodeSync(document.output)(await reloaded.callRpc("document", { ...read, panel: true }))
        assert.ok(!("stopPending" in settled.mission))
        assert.equal(result.mission?.runs.at(-1)?.status, "stopped")
        assert.ok(result.mission!.revision > pending.revision)
        const snapshot = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.get.output)(await reloaded.callRpc("get", read))
        assert.deepEqual(result.mission, snapshot.mission)
        assert.ok(!("workerExecution" in snapshot.mission))
        await reloaded.callRpc("control", { ...read, action: "stop" })
        assert.deepEqual(reloaded.interruptedSessions, denied)
      } finally { await reloaded.dispose() }
    } finally { await h.dispose() }
  })
}

it("withholds the root receipt until the busy descendant is confirmed idle", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const grand = await h.callRpc("create", { ...brief, parentID: child.id })
    const other = await h.callRpc("create", { ...brief, parentID: root.id })
    const session = h.sessions.get(grand.sessionID)!
    session.time = { busy: DateTime.makeUnsafe(100) }
    const interrupt = h.ctx.session.interrupt
    let attempts = 0
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) => {
        if (input.sessionID !== grand.sessionID) return interrupt(input)
        attempts++
        return Effect.succeed({ interrupted: false })
      },
    })
    const get = async (missionID: string) => (await h.callRpc("get", { missionID })).mission
    const stop = (expectedRevision: number) => h.callRpc("control", { missionID: root.id, action: "stop", expectedRevision })
    await assert.rejects(stop((await get(root.id)).revision), conflict)
    for (const id of [root.id, child.id, grand.id]) assert.equal((await get(id)).status, "paused")
    assert.equal((await get(other.id)).status, "stopped")
    const pending = await get(root.id)
    const panel = Schema.encodeSync(document.output)(await h.callRpc("document", { missionID: root.id, panel: true }))
    assert.equal(panel.mission.stopPending, true, "only a descendant still needs repair")
    session.time.idle = DateTime.makeUnsafe(200)
    const result = await stop(pending.revision)
    assert.equal(attempts, 2)
    assert.deepEqual(h.interruptedSessions.sort(), [root.sessionID, child.sessionID, other.sessionID].sort())
    assert.deepEqual(result.mission, await get(root.id))
    assert.ok(result.mission.revision > pending.revision)
    for (const id of [root.id, child.id, grand.id]) assert.equal((await get(id)).status, "stopped")
  } finally { await h.dispose() }
})

it("keeps the parent's confirmed interrupt when a child goal could not be cleared", async () => {
  let unavailable: string | undefined
  const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalRead: id => id === unavailable })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const get = async () => (await h.callRpc("get", { missionID: root.id })).mission
    const stop = async () => h.callRpc("control", { missionID: root.id, action: "stop", expectedRevision: (await get()).revision })
    unavailable = child.sessionID
    await assert.rejects(stop(), conflict)
    assert.equal((await get()).status, "paused")
    assert.deepEqual(h.interruptedSessions, [root.sessionID])
    unavailable = undefined
    assert.equal((await stop()).mission.status, "stopped")
    assert.deepEqual(h.interruptedSessions, [root.sessionID, child.sessionID])
  } finally { await h.dispose() }
})

it("cancels a pending opening as soon as the root commits Stop, before reading descendant goals", async () => {
  let target = "", reads = 0, entered!: () => void, release!: () => void
  const waiting = new Promise<void>(resolve => { entered = resolve })
  const hold = new Promise<void>(resolve => { release = resolve })
  let delivered: number | undefined
  const h = await createMockPluginHarness({ skipStartupReconcile: true,
    failGoalRead: id => id === target && reads === 1,
    beforeGoalRead: async id => {
      if (id !== target || ++reads !== 2) return
      release()
      await new Promise(resolve => setImmediate(resolve))
      delivered = h.prompts.filter(p => p.sessionID === target).length
    } })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false })
    target = child.sessionID
    const prompt = h.ctx.session.prompt
    Object.assign(h.ctx.session, {
      prompt: (i: Parameters<typeof prompt>[0]) => Effect.promise(() => { entered(); return hold }).pipe(Effect.andThen(prompt(i))),
    })
    const launch = h.callRpc("control", { missionID: child.id, action: "start" })
    await waiting
    const stop = await h.callRpc("control", { missionID: root.id, action: "stop" })
    await launch
    assert.equal(stop.mission.status, "stopped")
    assert.equal(delivered, 0)
    assert.equal(h.prompts.some(p => p.sessionID === target), false)
  } finally { release(); await h.dispose() }
})

for (const message of ["opening", "pending prompt", "worker report"]) {
  it(`withholds a late ${message} from a running child while its parent's stop is pending`, async () => {
    let unavailable = "", failedRead = false, entered!: () => void, release!: () => void
    const waiting = new Promise<void>(resolve => { entered = resolve })
    const hold = new Promise<void>(resolve => { release = resolve })
    const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalRead: id => {
      if (id !== unavailable) return false
      failedRead = true
      return true
    } })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: message === "worker report",
        profiles: { coordinator: { agent: "build" } } })
      unavailable = child.sessionID
      const prompts = h.prompts.length
      let launch
      if (message !== "worker report") {
        const { get, prompt } = h.ctx.session
        const gate = Effect.promise(() => { entered(); return hold })
        Object.assign(h.ctx.session, {
          get: (i: Parameters<typeof get>[0]) => message === "opening" && failedRead && i.sessionID === child.sessionID
            ? gate.pipe(Effect.andThen(get(i))) : get(i),
          prompt: (i: Parameters<typeof prompt>[0]) => gate.pipe(Effect.andThen(prompt(i))),
        })
        launch = h.callRpc("control", { missionID: child.id, action: "start" })
        await waiting
      } else {
        await h.callTool("mission_task", { action: "create", key: "check", status: "running", sessionID: "ses_worker" }, child.sessionID)
      }
      const stop = () => h.callRpc("control", { missionID: root.id, action: "stop" })
      await assert.rejects(stop(), conflict)
      assert.ok((await h.callRpc("document", { missionID: root.id })).mission.pendingStopSessionIDs)
      assert.equal((await h.callRpc("document", { missionID: child.id })).mission.status, "running")
      release()
      if (launch) await launch
      else {
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, "ses_worker")
        assert.equal((await h.callRpc("document", { missionID: child.id })).mission.nodes[0].status, "completed")
      }
      assert.equal(h.prompts.length, prompts)
      unavailable = ""
      assert.equal((await stop()).mission.status, "stopped")
      assert.equal((await h.callRpc("document", { missionID: child.id })).mission.status, "stopped")
    } finally { release(); await h.dispose() }
  })
}

it("holds the tree through the last interrupt, allowing idle hooks and late worker evidence", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Work", projectID: root.projectID, parentID: root.sessionID })
    const { mission } = await h.callTool("mission_task", {
      action: "create", key: "work", sessionID: "ses_worker", status: "running",
    }, root.sessionID)
    const interrupt = h.ctx.session.interrupt
    const receipts: string[] = []
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) => interrupt(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID !== root.sessionID) return
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: root.sessionID, background: [] }))
        for (const action of ["start", "stop", "delete"]) {
          await h.callRpc("control", { missionID: child.id, action }).then(
            () => receipts.push("accepted"), error => receipts.push(error.data.code),
          )
        }
        await h.callTool("mission_report", { outcome: "completed", summary: "Late" }, "ses_worker")
      }))),
    })
    const result = await h.callRpc("control", { missionID: root.id, action: "stop", expectedRevision: mission.revision })
    assert.deepEqual(receipts, ["conflict", "conflict", "conflict"])
    assert.equal(result.mission.reports.at(-1).summary, "Late")
    assert.equal(result.mission.nodes.at(-1).status, "cancelled")
    assert.deepEqual(result.mission, (await h.callRpc("get", { missionID: root.id })).mission)
  } finally { await h.dispose() }
})
