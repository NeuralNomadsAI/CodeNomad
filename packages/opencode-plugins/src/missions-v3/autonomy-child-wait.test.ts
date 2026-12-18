import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import type { MissionDocV3 } from "./schema"
import { createMockPluginHarness, tickArgs, waitUntil } from "./test-harness"
import { calendarRule, setup } from "./test-autonomy"

it("detaching a child releases the wait, and inactivity pauses rather than stranding the coordinator", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    const child = await create(root.id)
    await idle(root.sessionID)
    await h.callRpc("update", { missionID: child.id, parentID: null })
    assert.equal((await read(root.id)).autonomy.turns, 1)
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: root.sessionID, reason: "inactivity" })
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.autonomy?.phase === "interrupted"))
    assert.equal((await read(root.id)).status, "paused")
  } finally { await h.dispose() }
})

it("waits without polling across three levels and never wakes a stopped parent", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    const middle = await create(root.id)
    const leaf = await create(middle.id)
    const waiting = await h.callTool("mission_report", { outcome: "progress", summary: "Delegated", waitForChildren: true }, root.sessionID)
    assert.equal(waiting.waitingForChildren, true)
    await idle(middle.sessionID)
    for (let i = 0; i < 60; i++) await idle(root.sessionID)
    assert.equal(h.prompts.length, 3)
    assert.equal((await read(root.id)).autonomy.phase, "children")
    await assert.rejects(h.callTool("mission_report", { outcome: "completed", summary: "early" }, root.sessionID))
    await h.callTool("mission_report", { outcome: "completed", summary: "done" }, leaf.sessionID)
    assert.equal(h.prompts.length, 4)
    assert.equal(h.prompts.at(-1)?.sessionID, middle.sessionID)
    await h.callTool("mission_report", { outcome: "completed", summary: "done" }, middle.sessionID)
    assert.equal(h.prompts.length, 5)
    assert.equal(h.prompts.at(-1)?.sessionID, root.sessionID)
    const second = await create(root.id)
    await idle(root.sessionID)
    await h.callRpc("control", { missionID: root.id, action: "stop" })
    await assert.rejects(h.callTool("mission_report", { outcome: "completed", summary: "late" }, second.sessionID))
    assert.equal(h.prompts.length, 6)
  } finally { await h.dispose() }
})

it("interrupting a waiting root pauses the independent child and grandchild too", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    const child = await create(root.id)
    const leaf = await create(child.id)
    await idle(root.sessionID)
    await idle(child.sessionID)
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: root.sessionID, reason: "user" })
    await waitUntil(() => h.interruptedSessions.includes(leaf.sessionID))
    for (const m of [root, child, leaf]) assert.equal((await read(m.id)).status, "paused")
    assert.equal(h.prompts.length, 3)
  } finally { await h.dispose() }
})

for (const fault of ["none", "parent", "goal", "old idle"]) {
  it(`goal-order: an adopted one-shot publishes its paused pass before waking the parent (${fault})`, async () => {
    let now = 1_760_000_000_000, childKey = "", parentKey = "", failures = 0
    const sid = "ses_adopted"
    const { h, create, read } = await setup({
      now: () => now,
      failStorageGet: key => {
        if (fault !== "parent" || key !== parentKey || failures >= 2
          || (h.storageData.get(childKey) as any)?.goal?.status !== "paused") return false
        failures++
        return true
      },
      failGoalRead: id => {
        if (fault !== "goal" || id !== sid || !childKey || failures) return false
        failures++
        return true
      },
    })
    try {
      const p = await create()
      h.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const once = { ...calendarRule, trigger: { type: "at", at: "in 1 minute" } }
      const c = await h.callRpc("create", { parentID: p.id, title: "Native", objective: "Check", sessionID: sid, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      now += 60_000
      h.automations.delete(id)
      const pass = await h.callTool("codenomad_mission_tick", args, sid, id)
      assert.equal(pass.outcome, "fired")
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID)
      assert.equal(wait.waitingForChildren, true)
      const visible: string[][] = [], { synthetic } = h.ctx.session
      Object.assign(h.ctx.session, { synthetic: (input: Parameters<typeof synthetic>[0]) => {
        const child = h.storageData.get(childKey) as any, parent = h.storageData.get(parentKey) as any
        visible.push([input.sessionID, child.runs.at(-1).status, parent.nodes[0].status])
        return synthetic(input)
      } })
      const active = h.goals.get(sid)!, old = fault === "old idle"
      h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now + (old ? -1 : 1)) }
      now += 2
      const paused = { ...active, status: "paused" as const, reason: "No progress", updatedAt: now }
      childKey = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
      parentKey = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      await h.emitGoalChanged(sid, paused)
      const saved = await read(c.id), run = saved.runs.at(-1)
      const status = old ? "running" : "failed"
      assert.deepEqual([run.id, run.status, run.summary, saved.launches], [pass.runID, status, old ? undefined : paused.reason, 1])
      assert.deepEqual(visible, [[p.sessionID, status, status]])
      assert.equal(failures, fault === "parent" ? 2 : fault === "goal" ? 1 : 0)
      await h.emitGoalChanged(sid, paused)
      assert.equal((await read(p.id)).autonomy.turns, 1)
      assert.equal(visible.length, 1)
      assert.equal(h.commands.filter(cmd => cmd.text === "clear").length, old ? 0 : 1)
      if (!old) await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
    } finally { await h.dispose() }
  })
}

for (const failures of [0, 1, 2]) {
  it(`publication: a native pause without a wait survives a failed goal snapshot read (${failures})`, async () => {
    let key = "", reads = 0
    const { h, create, read, idle } = await setup({
      failStorageGet: k => k === key && ++reads > 1 && reads <= 1 + failures,
    })
    try {
      const p = await create()
      const sid = "ses_adopted"
      h.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const child = await h.callRpc("create", { parentID: p.id, title: "Native", objective: "Check", sessionID: sid })
      await idle(p.sessionID)
      assert.equal((await read(p.id)).autonomy.phase, "children")
      assert.equal((await read(child.id)).goal.childWait, undefined)
      const commands = h.commands.length, prompts = h.prompts.length
      const goal = h.goals.get(sid)!
      const paused = { ...goal, status: "paused" as const, reason: "Paused by the user", updatedAt: goal.updatedAt + 1 }
      key = [...h.storageData.keys()].find(k => k.endsWith(`/${child.id}`))!
      await h.emitGoalChanged(sid, paused)
      key = ""
      assert.equal((await read(child.id)).goal.status, failures === 2 ? "active" : "paused")
      if (failures === 2) assert.equal(reads, 3)
      assert.equal(h.prompts.length, prompts + Number(failures < 2))
      await h.emitGoalChanged(sid, paused)
      assert.deepEqual(h.prompts.slice(prompts).map(p => p.sessionID), [p.sessionID])
      assert.equal(h.commands.length, commands)
    } finally { await h.dispose() }
  })
}

for (const level of ["root", "nested"]) for (const failures of [0, 1, 2]) {
  it(`publication: exhausted coordinator scans after a child leave a resumable parent (${level}, ${failures})`, async () => {
    let parentKey = "", childID = "", attempts = 0
    const { h, create, read, idle } = await setup({ failStorageScan: () => {
      if (!parentKey) return false
      const parent = h.storageData.get(parentKey) as MissionDocV3
      return parent.status === "running" && parent.nodes.some(n =>
        n.kind === "mission" && n.childMissionID === childID && n.status === "completed") && ++attempts <= failures
    } })
    try {
      const p = await create(level === "nested" ? (await create()).id : undefined)
      const child = await create(p.id)
      await idle(p.sessionID)
      assert.equal((await read(p.id)).autonomy.phase, "children")
      childID = child.id
      parentKey = [...h.storageData.keys()].find(key => key.endsWith(`/${p.id}`))!
      const prompts = h.prompts.length
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
      parentKey = ""
      const saved = await read(p.id)
      assert.equal(attempts, failures === 0 ? 1 : 2)
      assert.deepEqual([saved.status, saved.autonomy.phase, saved.autonomy.turns],
        failures === 2 ? ["paused", "blocked", 0] : ["running", "working", 1])
      assert.equal(h.prompts.length, prompts + Number(failures < 2))
      if (failures === 2) {
        // The asynchronous pause cascade still holds the subtree on return.
        await setImmediate()
        await h.callRpc("control", { missionID: p.id, action: "resume" })
        assert.equal(h.prompts.length, prompts + 1)
      }
      await h.emitToolSuccess(child.sessionID)
      await setImmediate()
      assert.deepEqual(h.prompts.slice(prompts).map(p => p.sessionID), [p.sessionID])
      const after = await read(p.id)
      assert.deepEqual([after.status, after.autonomy.phase, after.runs.at(-1).id], ["running", "working", p.runs.at(-1).id])
    } finally { await h.dispose() }
  })
}

it("a native child paused without a report releases its waiting parent", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    h.sessions.set("ses_native", { id: "ses_native", title: "Native", projectID: "prj_demo" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Native", objective: "Check", sessionID: "ses_native" })
    await idle(root.sessionID)
    assert.equal((await read(root.id)).autonomy.phase, "children")
    await h.emitGoalChanged(child.sessionID, { ...h.goals.get(child.sessionID)!, status: "paused", reason: "Stopped by the user" })
    assert.equal((await read(root.id)).autonomy.turns, 1)
  } finally { await h.dispose() }
})

it("projection: startup releases a waiting parent when its adopted child was paused offline", async () => {
  const { h, create, read, idle } = await setup()
  const p = await create()
  const sid = "ses_offline"
  h.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
  const child = await h.callRpc("create", { parentID: p.id, title: "Native", objective: "Check", sessionID: sid })
  await idle(p.sessionID)
  assert.equal((await read(p.id)).autonomy.phase, "children")
  assert.equal((await read(child.id)).goal.childWait, undefined)
  await h.dispose()
  const active = h.goals.get(sid)!
  h.goals.set(sid, { ...active, status: "paused", reason: "Paused by the user", updatedAt: active.updatedAt + 1 })
  const next = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, goals: h.goals })
  try {
    await waitUntil(() => next.prompts.length > 0, 600)
    assert.deepEqual(next.prompts.map(row => row.sessionID), [p.sessionID])
    assert.equal(next.commands.length, 0)
    assert.equal(next.goals.get(sid)?.status, "paused")
  } finally { await next.dispose() }
})

it("quiet children release a waiting parent without forwarding the report", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    const child = await h.callRpc("create", { parentID: root.id, title: "Quiet", objective: "Check", autoReport: false })
    for (let i = 0; i < 10; i++) await idle(root.sessionID)
    assert.equal(h.prompts.length, 2)
    await h.callTool("mission_report", { outcome: "completed", summary: "Private" }, child.sessionID)
    assert.equal((await read(root.id)).nodes[0].status, "completed")
    assert.equal((await read(root.id)).nodes[0].summary, undefined)
    assert.equal(h.prompts.length, 3)
    assert.equal(h.prompts.at(-1)?.sessionID, root.sessionID)
    assert.ok(!h.prompts.at(-1)?.text.includes("Private"))
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, root.sessionID)
    assert.equal((await read(root.id)).status, "completed")
  } finally { await h.dispose() }
})

it("a failed Automation registration never puts the parent into an indefinite wait", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, failAutomation: true })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    await h.callRpc("create", { parentID: root.id, title: "Periodic", objective: "Check", schedules: [
      { id: "s", enabled: true, name: "Job", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: root.sessionID, background: [] }))
    assert.equal(h.automations.size, 0)
    assert.equal((await h.callRpc("document", { missionID: root.id })).mission.autonomy.turns, 1)
  } finally { await h.dispose() }
})

it("a second Location recovers missed idle work but leaves an owned background job alone", async () => {
  const h = await createMockPluginHarness({ autonomous: true, now: Date.now, skipStartupReconcile: true })
  try {
    const first = await h.callRpc("create", { title: "Shell", objective: "Check" })
    const second = await h.callRpc("create", { title: "Idle", objective: "Check" })
    const sessionID = first.sessionID
    await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [{ kind: "shell", sessionID }] }))
    for (const s of h.sessions.values()) s.time = { idle: DateTime.makeUnsafe(Date.now() + 1) }
    const other = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, now: Date.now })
    try {
      await waitUntil(() => other.prompts.length > 0)
      assert.deepEqual(other.prompts.map(p => p.sessionID), [second.sessionID])
      await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
      assert.equal(h.prompts.length, 3)
      assert.equal(h.prompts.at(-1)?.sessionID, sessionID)
    } finally { await other.dispose() }
  } finally { await h.dispose() }
})

it("keeps a scheduled pass open without a Goal until its report and resets the next pass", async () => {
  const { h, read, idle } = await setup()
  try {
    const root = await h.callRpc("create", { title: "Parent", objective: "Wait for scheduled result" })
    const m = await h.callRpc("create", { parentID: root.id, title: "Periodic", objective: "Check", schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
    for (let i = 0; i < 10; i++) await idle(root.sessionID)
    assert.equal((await read(root.id)).autonomy.phase, "children")
    assert.equal(h.automations.size, 1)
    assert.equal((await tick()).outcome, "fired")
    await idle(m.sessionID)
    assert.equal((await tick()).outcome, "skipped")
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID)
    assert.equal((await read(m.id)).status, "idle")
    assert.equal((await read(root.id)).autonomy.turns, 1)
    assert.equal((await tick()).outcome, "fired")
    assert.equal((await read(m.id)).autonomy.turns, 0)
    assert.equal(h.commands.length, 0)
  } finally { await h.dispose() }
})

it("a blocked coordinator interrupts its assigned workers", async () => {
  const { h, create, read } = await setup()
  try {
    const m = await create()
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Worker", projectID: m.projectID, parentID: m.sessionID })
    await h.callTool("mission_task", { action: "create", key: "t", status: "running", sessionID: "ses_worker" }, m.sessionID)
    await h.callTool("mission_report", { outcome: "blocked", summary: "Need access" }, m.sessionID)
    assert.equal((await read(m.id)).status, "paused")
    assert.ok(h.interruptedSessions.includes("ses_worker"))
  } finally { await h.dispose() }
})

it("the owning Location can interrupt a pass started by another plugin instance before its first step", async () => {
  const { h, create, read } = await setup()
  const other = await createMockPluginHarness({ autonomous: true, storageData: h.storageData,
    skipStartupReconcile: true, now: () => Date.now() })
  try {
    const m = await create()
    await other.emitSessionEvent("session.execution.interrupted", { sessionID: m.sessionID, reason: "user" })
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.autonomy?.phase === "interrupted"))
    assert.equal((await read(m.id)).status, "paused")
  } finally { await other.dispose(); await h.dispose() }
})

for (const outcome of ["waiting", "unread"]) {
  it(`invariants: a one-shot without a launch preserves a completed dependency (${outcome})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now,
      runGit: async () => {
        if (outcome === "unread") throw new Error("offline")
        return "a".repeat(40)
      } })
    try {
      const brief = { title: "Work", objective: "Check" }
      const p = await h.callRpc("create", brief)
      const c = await h.callRpc("create", { ...brief, parentID: p.id, start: true, schedules: [
        { ...calendarRule, trigger: { type: "at", at: "in 1 minute" }, conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] },
      ] })
      const read = async () => (await h.callRpc("document", { missionID: p.id })).mission
      const key = (await read()).nodes[0].key
      await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [key] }, p.sessionID)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      const before = await read()
      assert.deepEqual(before.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
      now += 60_000
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: c.id, scheduleID: calendarRule.id }, c.sessionID)
      assert.equal((await tick()).outcome, outcome)
      assert.equal((await tick()).reason, "already-consumed")
      const after = await read()
      assert.deepEqual(after.nodes, before.nodes)
      assert.equal(after.autonomy.turns, 1)
      assert.equal((await h.callRpc("document", { missionID: c.id })).mission.launches, 1)
    } finally { await h.dispose() }
  })
}

for (const failure of ["first read", "update read", "none"]) {
  it(`invariants: a committed autonomous interruption releases its waiting Goal parent once (${failure})`, async () => {
    let parentKey = "", childKey = "", reads = 0, injected = false
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
      failStorageGet: key => {
        if (key !== parentKey || (h.storageData.get(childKey) as any)?.status !== "paused") return false
        reads++
        if (reads !== (failure === "first read" ? 1 : failure === "update read" ? 2 : 0)) return false
        injected = true
        return true
      } })
    try {
      const sid = "ses_adopted"
      const brief = { title: "Work", objective: "Check" }
      h.sessions.set(sid, { id: sid, title: "Parent", projectID: "prj_demo" })
      const p = await h.callRpc("create", { ...brief, sessionID: sid })
      const c = await h.callRpc("create", { ...brief, parentID: p.id })
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
      assert.equal(wait.waitingForChildren, true)
      parentKey = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      childKey = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
      await h.emitUserInterrupt(c.sessionID)
      const resumes = () => h.commands.filter(cmd => cmd.sessionID === sid && cmd.text === "resume").length
      await waitUntil(() => resumes() === 1, 650)
      await h.emitUserInterrupt(c.sessionID)
      await setImmediate()
      assert.equal((h.storageData.get(childKey) as any).autonomy.phase, "interrupted")
      assert.equal((h.storageData.get(parentKey) as any).nodes[0].status, "blocked")
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.equal(injected, failure !== "none")
      assert.equal(resumes(), 1)
    } finally { await h.dispose() }
  })
}

it("a baseline-only one-shot tick releases the waiting parent", async () => {
  let now = Date.parse("2030-01-01T00:00:00Z") - 1
  const h = await createMockPluginHarness({ autonomous: true, now: () => now, skipStartupReconcile: true, runGit: async () => "a".repeat(40) })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Once", objective: "Check", schedules: [
      { id: "once", enabled: true, name: "Once", kind: "mission", trigger: { type: "at", at: "2030-01-01T00:00:00Z" },
        conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] },
    ] })
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: root.sessionID, background: [] }))
    const fire = () => h.callTool("codenomad_mission_tick", { missionID: child.id, scheduleID: "once" }, child.sessionID)
    assert.equal((await fire()).reason, "not-due")
    now++
    const tick = await fire()
    assert.equal(tick.outcome, "waiting")
    const result = (await h.callRpc("document", { missionID: root.id })).mission
    assert.equal(result.nodes[0].status, "failed")
    assert.equal(result.autonomy.turns, 1)
  } finally { await h.dispose() }
})

it("failed one-shot delivery wakes the parent and a rejected resume keeps its subtree paused", async () => {
  let refuse = false
  let now = Date.parse("2030-01-01T00:00:00Z") - 1
  const h = await createMockPluginHarness({ autonomous: true, now: () => now, skipStartupReconcile: true, failPrompt: () => refuse })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { parentID: root.id, title: "One shot", objective: "Check", schedules: [
      { id: "once", enabled: true, name: "Once", kind: "mission", trigger: { type: "at", at: "2030-01-01T00:00:00Z" } },
    ] })
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: root.sessionID, background: [] }))
    refuse = true
    const fire = () => h.callTool("codenomad_mission_tick", { missionID: child.id, scheduleID: "once" }, child.sessionID)
    assert.equal((await fire()).reason, "not-due")
    now++
    const tick = await fire()
    assert.equal(tick.outcome, "failed")
    const after = (await h.callRpc("document", { missionID: root.id })).mission
    assert.equal(after.nodes[0].status, "failed")
    assert.equal(after.autonomy.turns, 1)
    refuse = false
    const other = await h.callRpc("create", { parentID: root.id, title: "Other", objective: "Check" })
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: other.sessionID, reason: "user" })
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.id === root.id && (d as any).nodes[1]?.status === "blocked"))
    await h.callRpc("control", { missionID: root.id, action: "pause" })
    refuse = true
    await assert.rejects(h.callRpc("control", { missionID: root.id, action: "resume" }))
    assert.equal((await h.callRpc("document", { missionID: child.id })).mission.status, "paused")
    assert.equal((await h.callRpc("document", { missionID: other.id })).mission.status, "paused")
  } finally { await h.dispose() }
})

for (const timing of ["before reload", "after reload", "child first"]) for (const outcome of ["failed", "interrupted", "succeeded"] as const) {
  it(`settles the coordinator outcome before releasing a restored child wait (${timing}, ${outcome})`, async () => {
    let time = Date.now(), accepted: string | undefined
    const now = () => ++time
    const { h } = await setup({ now })
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
    const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: id })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(
      Effect.tap(() => Effect.sync(() => { accepted = i.id })), Effect.andThen(Effect.never)) })
    const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
    const session = h.sessions.get(sessionID)!
    const finish = () => {
      session.time!.idle = DateTime.makeUnsafe(now())
      session.outcome = outcome
    }
    try {
      await waitUntil(() => !!accepted)
      session.time = { busy: DateTime.makeUnsafe(now()) }
      await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sessionID)
      assert.equal(stored().autonomy.phase, "children")
    } finally { await h.dispose() }
    await tick
    if (timing === "before reload") finish()
    const next = await createMockPluginHarness({ autonomous: true, now, sessions: h.sessions,
      storageData: h.storageData, deliveredMessageID: accepted })
    try {
      await waitUntil(() => !stored().pendingInstruction)
      await setImmediate()
      if (timing !== "before reload") finish()
      if (timing === "after reload") await next.emitSessionIdle(sessionID, outcome)
      if (timing !== "child first" && outcome !== "succeeded") await waitUntil(() => stored().status !== "running", 500)
      if (stored().status === "running") await next.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
      await setImmediate()
      assert.equal(stored().status, outcome === "failed" ? "idle" : outcome === "interrupted" ? "paused" : "running")
      assert.equal(stored().runs[0].status, outcome === "failed" ? "failed" : "running")
      assert.equal(next.prompts.filter(p => p.sessionID === sessionID).length, outcome === "succeeded" ? 1 : 0)
      if (outcome === "failed") assert.equal((await next.callTool("codenomad_mission_tick",
        { missionID: id, scheduleID: calendarRule.id }, sessionID)).outcome, "fired")
    } finally { await next.dispose() }
  })
}

for (const recognized of [false, true]) {
  it(`restores a paused branch after unloading during the Resume Goal read (recognized: ${recognized})`, async () => {
    let entered = false, resuming = false, now = Date.now()
    const { h } = await setup({ now: () => ++now, failGoalRead: () => {
      if (!resuming) return false
      entered = true
      return "hang"
    } })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const parent = await h.callRpc("create", { title: "Parent", objective: "Verify", schedules: [rule] })
    const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: parent.id, start: true, schedules: [calendarRule] })
    const stored = (id: string) => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
      (recognized ? Effect.asVoid(prompt(input)) : Effect.void).pipe(Effect.tap(() => Effect.sync(() => { entered = true })), Effect.andThen(Effect.never)) })
    const tick = h.callTool("codenomad_mission_tick", { missionID: parent.id, scheduleID: rule.id }, parent.sessionID)
    await waitUntil(() => entered)
    await h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
    await tick
    const before = structuredClone(stored(parent.id)), pausedChild = structuredClone(stored(child.id))
    const receipt = before.pendingInstruction
    assert.ok(receipt)
    if (recognized) Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: receipt.messageID }]) })
    entered = false
    resuming = true
    const resume = h.callRpc("control", { missionID: parent.id, action: "resume" })
    try { await waitUntil(() => entered) } finally { await h.dispose() }
    await assert.rejects(resume, { data: { code: "conflict" } })
    const next = await createMockPluginHarness({ autonomous: true, now: () => ++now, storageData: h.storageData, sessions: h.sessions,
      deliveredMessageID: recognized ? receipt.messageID : undefined })
    try {
      await setImmediate()
      assert.equal(stored(parent.id).status, "paused")
      assert.deepEqual(stored(parent.id).autonomy, before.autonomy)
      assert.deepEqual(stored(parent.id).pendingInstruction, receipt)
      assert.deepEqual(stored(parent.id).runs, before.runs)
      assert.equal(stored(parent.id).gracefulPause, true)
      assert.deepEqual(stored(child.id), pausedChild)
      assert.equal(next.automations.size, 0)
      assert.equal(next.prompts.length, 0)
      const { prompt: send } = next.ctx.session
      const ids: Array<string | undefined> = []
      Object.assign(next.ctx.session, { prompt: (input: Parameters<typeof send>[0]) => {
        if (input.sessionID === parent.sessionID) ids.push(input.id)
        return send(input)
      } })
      await next.callRpc("control", { missionID: parent.id, action: "resume" })
      assert.deepEqual(ids, recognized ? [] : [receipt.messageID])
      assert.deepEqual(next.prompts.map(p => p.sessionID), recognized ? [child.sessionID] : [parent.sessionID, child.sessionID])
      assert.equal(stored(parent.id).pendingInstruction, undefined)
      assert.equal(stored(child.id).status, "running")
      assert.equal(next.automations.size, 2)
    } finally { await next.dispose() }
  })
}

it("disposing the plugin mid-resume restores the paused parent without mutating descendants or leaking Automations", async () => {
  let hangResume = false
  let entered = false
  const h = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    failPrompt: () => {
      if (!hangResume) return false
      entered = true
      return "hang"
    },
  })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check", start: true, schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const child = await h.callRpc("create", { parentID: root.id, title: "Child", objective: "Check" })
    await h.callRpc("control", { missionID: root.id, action: "pause" })
    assert.equal(h.automations.size, 0)
    hangResume = true
    const resuming = h.callRpc("control", { missionID: root.id, action: "resume" })
    await waitUntil(() => entered)
    await h.dispose()
    await resuming
    const storedRoot = [...h.storageData.values()].find(d => (d as any)?.id === root.id) as any
    const storedChild = [...h.storageData.values()].find(d => (d as any)?.id === child.id) as any
    assert.equal(storedRoot.status, "paused")
    assert.equal(storedRoot.autonomy.phase, "interrupted")
    assert.equal(storedChild.status, "paused")
    assert.equal(storedChild.autonomy.phase, "interrupted")
    assert.equal(h.automations.size, 0)
  } finally { await h.dispose() }
})
