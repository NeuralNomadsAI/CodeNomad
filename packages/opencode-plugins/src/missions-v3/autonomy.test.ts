import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, waitUntil } from "./test-harness"

const setup = async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  const create = (parentID?: string) => h.callRpc("create", { title: "Test", objective: "Verify", parentID })
  const read = async (id: string) => (await h.callRpc("document", { missionID: id })).mission
  const idle = (sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
  return { h, create, read, idle }
}

it("continues past 50 advancing turns, then stops repeated activity without a native goal", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const m = await create()
    for (let i = 0; i < 60; i++) {
      await h.callTool("mission_task", { action: "create", key: `unit-${i}`, status: "completed", summary: `verified ${i}` }, m.sessionID)
      await idle(m.sessionID)
    }
    assert.equal((await read(m.id)).autonomy.turns, 60)
    assert.equal(h.commands.length, 0)
    for (let i = 0; i < 7; i++) {
      if (i < 5) await h.callTool("mission_report", { outcome: "progress", summary: `Checking again ${i}` }, m.sessionID)
      await idle(m.sessionID)
    }
    assert.equal((await read(m.id)).autonomy.phase, "stalled")
    assert.equal((await read(m.id)).status, "paused")
    assert.equal(h.prompts.length, 65)
  } finally { await h.dispose() }
})

it("charges a child once against its root budget and pauses both", async () => {
  const { h, create, read } = await setup()
  try {
    const root = await h.callRpc("create", { title: "Budget", objective: "Check", tokenBudget: 100, start: true,
      schedules: [{ id: "s", enabled: true, name: "Job", kind: "mission", trigger: { type: "every", every: "1 hour" } }] })
    h.sessions.set("ses_adopted", { id: "ses_adopted", title: "Adopted", projectID: "prj_demo" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Child", objective: "Check", sessionID: "ses_adopted" })
    await h.callTool("mission_task", { action: "create", key: "t", status: "running", sessionID: "ses_worker" }, root.sessionID)
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: child.sessionID, system: [] }))
    await h.emitSessionEvent("session.step.ended", { sessionID: child.sessionID, cost: 0.1,
      tokens: { input: 80, output: 20, reasoning: 0, cache: { read: 0, write: 0 } } })
    await waitUntil(() => h.interruptedSessions.includes(child.sessionID))
    const result = await read(root.id)
    assert.equal(result.autonomy.tokens, 100)
    assert.equal(result.autonomy.phase, "budget")
    assert.ok(h.interruptedSessions.includes("ses_worker"))
    assert.equal(h.automations.size, 0)
    assert.equal((await read(child.id)).status, "paused")
  } finally { await h.dispose() }
})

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

it("accounts for the reporting step after the pass closes without reopening it", async () => {
  const { h, read } = await setup()
  try {
    const m = await h.callRpc("create", { title: "Budget", objective: "Check", tokenBudget: 10 })
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: m.sessionID, system: [] }))
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID)
    await h.emitSessionEvent("session.step.ended", { sessionID: m.sessionID, cost: 0.1,
      tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.autonomy?.tokens === 10))
    const done = await read(m.id)
    assert.equal(done.status, "completed")
    assert.equal(done.autonomy.phase, "finished")
    assert.equal(done.autonomy.cost, 0.1)
  } finally { await h.dispose() }
})

it("restores a quota retry despite an earlier background wait but never restarts a user-paused Mission", async () => {
  const now = Date.now()
  const h = await createMockPluginHarness({ autonomous: true, now: () => now, skipStartupReconcile: true })
  const first = await h.callRpc("create", { title: "Quota", objective: "Check" })
  const second = await h.callRpc("create", { title: "Stopped", objective: "Check" })
  try {
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: first.sessionID, background: [{ sessionID: first.sessionID, kind: "shell" }] }))
    await h.emitSessionEvent("session.execution.failed", { sessionID: first.sessionID, error: { status: 429 } })
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: second.sessionID, reason: "user" })
    await waitUntil(() => h.rpcEvents.filter(e => (e.data as any).missionID === second.id).length > 1)
    assert.equal((await h.callRpc("document", { missionID: first.id })).mission.autonomy.phase, "quota")
  } finally { await h.dispose() }
  // Expire the deadline without moving this process's boot time past the background notice.
  for (const doc of h.storageData.values()) {
    if ((doc as any)?.id === first.id) (doc as any).autonomy.retryAt = now - 1
  }
  const restored = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, now: () => now })
  try {
    await waitUntil(() => restored.prompts.length > 0)
    assert.deepEqual(restored.prompts.map(p => p.sessionID), [first.sessionID])
    assert.equal((await restored.callRpc("document", { missionID: second.id })).mission.status, "paused")
  } finally { await restored.dispose() }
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

it("a baseline-only one-shot tick releases the waiting parent", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, runGit: async () => "a".repeat(40) })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Once", objective: "Check", schedules: [
      { id: "once", enabled: true, name: "Once", kind: "mission", trigger: { type: "at", at: "2030-01-01T00:00:00Z" },
        conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] },
    ] })
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: root.sessionID, background: [] }))
    const tick = await h.callTool("codenomad_mission_tick", { missionID: child.id, scheduleID: "once" }, child.sessionID)
    assert.equal(tick.outcome, "waiting")
    const result = (await h.callRpc("document", { missionID: root.id })).mission
    assert.equal(result.nodes[0].status, "failed")
    assert.equal(result.autonomy.turns, 1)
  } finally { await h.dispose() }
})

it("failed one-shot delivery wakes the parent and a rejected resume keeps its subtree paused", async () => {
  let refuse = false
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, failPrompt: () => refuse })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { parentID: root.id, title: "One shot", objective: "Check", schedules: [
      { id: "once", enabled: true, name: "Once", kind: "mission", trigger: { type: "at", at: "2030-01-01T00:00:00Z" } },
    ] })
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: root.sessionID, background: [] }))
    refuse = true
    const tick = await h.callTool("codenomad_mission_tick", { missionID: child.id, scheduleID: "once" }, child.sessionID)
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

it("a stalled scheduled pass fails the run, keeps schedules active, notifies its parent and runs the next tick", async () => {
  const { h, read, idle } = await setup()
  try {
    const root = await h.callRpc("create", { title: "Parent", objective: "Watch scheduled child" })
    const m = await h.callRpc("create", { parentID: root.id, title: "Periodic", objective: "Check", schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
    await idle(root.sessionID)
    assert.equal((await read(root.id)).autonomy.phase, "children")
    assert.equal((await tick()).outcome, "fired")
    await h.callTool("mission_task", { action: "create", key: "w", status: "running", sessionID: "ses_worker" }, m.sessionID)
    for (let i = 0; i < 6; i++) await idle(m.sessionID)
    const afterStall = await read(m.id)
    assert.equal(afterStall.status, "idle")
    assert.equal(afterStall.autonomy.phase, "stalled")
    assert.equal(afterStall.runs.at(-1).status, "failed")
    assert.ok(afterStall.runs.at(-1).endedAt)
    assert.ok(afterStall.runs.at(-1).summary)
    assert.equal(h.automations.size, 1)
    assert.ok(h.interruptedSessions.includes("ses_worker"))
    assert.equal(afterStall.nodes[0].status, "cancelled")
    const parentAfter = await read(root.id)
    assert.equal(parentAfter.nodes[0].status, "failed")
    assert.equal(parentAfter.autonomy.turns, 1)
    assert.equal((await tick()).outcome, "fired")
    const nextPass = await read(m.id)
    assert.equal(nextPass.status, "running")
    assert.equal(nextPass.autonomy.stalls, 0)
    assert.equal(nextPass.autonomy.turns, 0)
    assert.equal(nextPass.runs.length, 2)
    await h.callTool("mission_report", { outcome: "completed", summary: "Pass 2 ok" }, m.sessionID)
    assert.equal((await read(m.id)).status, "idle")
    assert.equal((await read(m.id)).runs.at(-1).status, "completed")
  } finally { await h.dispose() }
})

it("provider errors, exhausted quota retries, inactivity and undelivered continuations fail scheduled passes without pausing future launches", async () => {
  let refuseSynthetic = false
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, failSynthetic: () => refuseSynthetic })
  const read = async (id: string) => (await h.callRpc("document", { missionID: id })).mission
  const idle = (sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
  try {
    const m = await h.callRpc("create", { title: "Periodic", objective: "Check", schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    // 1. Provider rejection (non-429)
    assert.equal((await tick()).outcome, "fired")
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 400, type: "invalid_request_error", message: "Bad prompt" } })
    await waitUntil(() => stored()?.status === "idle")
    let doc = await read(m.id)
    assert.equal(doc.autonomy.phase, "error")
    assert.equal(doc.runs.at(-1).status, "failed")
    assert.equal(doc.runs.at(-1).summary, "Bad prompt")
    assert.equal(h.automations.size, 1)
    // 2. Exhausted quota retries (attempts === 3)
    assert.equal((await tick()).outcome, "fired")
    stored().autonomy.attempts = 3
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, type: "provider.quota", message: "Quota full" } })
    await waitUntil(() => stored()?.status === "idle")
    doc = await read(m.id)
    assert.equal(doc.runs.length, 2)
    assert.equal(doc.runs.at(-1).status, "failed")
    assert.equal(doc.runs.at(-1).summary, "Quota full")
    assert.equal(h.automations.size, 1)
    // 3. Inactivity timeout
    assert.equal((await tick()).outcome, "fired")
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: m.sessionID, reason: "inactivity" })
    await waitUntil(() => stored()?.status === "idle")
    doc = await read(m.id)
    assert.equal(doc.runs.length, 3)
    assert.equal(doc.runs.at(-1).status, "failed")
    assert.equal(h.automations.size, 1)
    // 4. Synthetic continuation delivery failure
    assert.equal((await tick()).outcome, "fired")
    refuseSynthetic = true
    await idle(m.sessionID)
    refuseSynthetic = false
    doc = await read(m.id)
    assert.equal(doc.status, "idle")
    assert.equal(doc.autonomy.phase, "error")
    assert.equal(doc.runs.length, 4)
    assert.equal(doc.runs.at(-1).status, "failed")
    assert.equal(h.automations.size, 1)
    // 5. Explicit user interruption still pauses the scheduled Mission and removes its Automation
    assert.equal((await tick()).outcome, "fired")
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: m.sessionID, reason: "user" })
    await waitUntil(() => stored()?.status === "paused")
    doc = await read(m.id)
    assert.equal(doc.autonomy.phase, "interrupted")
    assert.equal(doc.runs.at(-1).status, "running")
    assert.equal(h.automations.size, 0)
  } finally { await h.dispose() }
})

it("a scheduled pass whose last schedule was disabled mid-run finishes failed rather than paused", async () => {
  const { h, read, idle } = await setup()
  try {
    const m = await h.callRpc("create", { title: "Disabled mid-run", objective: "Check", schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
    assert.equal((await tick()).outcome, "fired")
    await h.callRpc("update", { missionID: m.id, schedules: [
      { id: "check", enabled: false, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    for (let i = 0; i < 6; i++) await idle(m.sessionID)
    const after = await read(m.id)
    assert.equal(after.status, "failed")
    assert.equal(after.autonomy.phase, "stalled")
    assert.equal(after.runs.at(-1).status, "failed")
    assert.equal(h.automations.size, 0)
  } finally { await h.dispose() }
})

it("disposing the plugin mid-wake or mid-launch leaves a running scheduled pass intact for recovery", async () => {
  for (const stage of ["goal", "synthetic", "launch"] as const) {
    let entered = false
    let now = Date.now()
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => now,
      failGoalRead: stage === "goal" ? () => { entered = true; return "hang" } : undefined,
      failSynthetic: stage === "synthetic" ? () => { entered = true; return "hang" } : undefined,
      failPrompt: stage === "launch" ? () => { entered = true; return "hang" } : undefined,
    })
    try {
      const m = await h.callRpc("create", { title: `Abort ${stage}`, objective: "Check", schedules: [
        stage === "launch"
          ? { id: "check", enabled: true, name: "Check", kind: "prompt", prompt: "Check staging logs", trigger: { type: "every", every: "1 hour" } }
          : { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
      ] })
      if (stage === "launch") {
        const ticking = h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
        await waitUntil(() => entered)
        await h.dispose()
        await ticking
        const stored = [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
        assert.equal(stored.status, "running")
        assert.equal(stored.autonomy.phase, "working")
        assert.equal(stored.autonomy.since, 0)
        assert.equal(stored.autonomy.pendingPrompt, "Check staging logs")
        assert.equal(stored.runs.at(-1).status, "running")
        assert.equal(stored.schedules[0].lastOutcome, "fired")
      } else {
        assert.equal((await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)).outcome, "fired")
        now += 10
        h.sessions.get(m.sessionID)!.time = { idle: DateTime.makeUnsafe(now) }
        now += 10
        const waking = Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
        await waitUntil(() => entered)
        await h.dispose()
        await waking
        const stored = [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
        assert.equal(stored.status, "running", `stage=${stage}`)
        assert.equal(stored.autonomy.phase, "working", `stage=${stage}`)
        assert.equal(stored.autonomy.turns, 0, `stage=${stage}`)
        assert.equal(stored.runs.at(-1).status, "running", `stage=${stage}`)
      }
      // An in-process Location reload must recover the interrupted launch/wake once without stranding.
      const replacement = await createMockPluginHarness({
        autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => now,
      })
      try {
        await waitUntil(() => replacement.prompts.length === 1)
        const recovered = (await replacement.callRpc("document", { missionID: m.id })).mission
        if (stage === "launch") {
          assert.equal(replacement.prompts[0].text, "Check staging logs")
          assert.equal(recovered.autonomy.turns, 0)
          assert.equal(recovered.autonomy.pendingPrompt, undefined)
        } else {
          assert.equal(recovered.autonomy.turns, 1, `stage=${stage}`)
        }
        assert.equal(recovered.autonomy.stalls, 0, `stage=${stage}`)
      } finally { await replacement.dispose() }
    } finally { await h.dispose() }
  }
})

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

it("closes the coordinator run even when an overlapping shell run completed after it", async () => {
  let finishShell!: () => void
  const shellDone = new Promise<{ exitCode: number; output: string }>(resolve => {
    finishShell = () => resolve({ exitCode: 0, output: "ok" })
  })
  const h = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    runShell: () => shellDone,
  })
  const read = async (id: string) => (await h.callRpc("document", { missionID: id })).mission
  try {
    const m = await h.callRpc("create", { title: "Mixed", objective: "Check", schedules: [
      { id: "sh", enabled: true, name: "Shell", kind: "shell", command: "echo ok", trigger: { type: "every", every: "1 hour" } },
      { id: "ms", enabled: true, name: "Mission", kind: "mission", trigger: { type: "every", every: "1 day" } },
    ] })
    const shellTick = h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sh" }, m.sessionID)
    await h.callRpc("control", { missionID: m.id, action: "start" })
    finishShell()
    await shellTick
    const beforeFail = await read(m.id)
    assert.equal(beforeFail.runs.length, 2)
    assert.equal(beforeFail.runs[0].status, "running")
    assert.equal(beforeFail.runs[1].status, "completed")
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 400, type: "invalid_request_error", message: "Rejected" } })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    await waitUntil(() => stored()?.status === "idle")
    const afterFail = await read(m.id)
    assert.equal(afterFail.runs[0].status, "failed")
    assert.equal(afterFail.runs[0].summary, "Rejected")
    assert.ok(afterFail.runs[0].endedAt)
    assert.equal(afterFail.runs[1].status, "completed")
    // Verify final report also closes the coordinator run when a shell run completes after it.
    let finishShell2!: () => void
    const shellDone2 = new Promise<{ exitCode: number; output: string }>(resolve => {
      finishShell2 = () => resolve({ exitCode: 0, output: "ok2" })
    })
    const h2 = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, runShell: () => shellDone2 })
    try {
      const m2 = await h2.callRpc("create", { title: "Mixed report", objective: "Check", schedules: [
        { id: "sh", enabled: true, name: "Shell", kind: "shell", command: "echo ok", trigger: { type: "every", every: "1 hour" } },
        { id: "ms", enabled: true, name: "Mission", kind: "mission", trigger: { type: "every", every: "1 day" } },
      ] })
      const shellTick2 = h2.callTool("codenomad_mission_tick", { missionID: m2.id, scheduleID: "sh" }, m2.sessionID)
      await h2.callRpc("control", { missionID: m2.id, action: "start" })
      finishShell2()
      await shellTick2
      await h2.callTool("mission_report", { outcome: "completed", summary: "Reported ok" }, m2.sessionID)
      const afterReport = (await h2.callRpc("document", { missionID: m2.id })).mission
      assert.equal(afterReport.status, "idle")
      assert.equal(afterReport.runs[0].status, "completed")
      assert.ok(afterReport.runs[0].endedAt)
      assert.equal(afterReport.runs[1].status, "completed")
    } finally { await h2.dispose() }
  } finally { await h.dispose() }
})

it("recovers from a transient storage write error after quota retry delivery without duplicating an active retry on reload", async () => {
  let failWrite = false
  let now = Date.now()
  const h = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => now,
    failStorageSet: () => failWrite,
  })
  try {
    const m = await h.callRpc("create", { title: "Quota", objective: "Check" })
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, type: "provider.quota", message: "Busy" } })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    await waitUntil(() => stored()?.autonomy?.phase === "quota")
    // Force an immediate cooldown timer on a replacement harness, then fail the post-synthetic save.
    stored().autonomy.retryAt = now - 1
    await h.dispose()
    const reloaded = await createMockPluginHarness({
      autonomous: true,
      storageData: h.storageData,
      sessions: h.sessions,
      now: () => now,
      failStorageSet: () => failWrite,
    })
    try {
      failWrite = true
      await waitUntil(() => reloaded.prompts.length === 1)
      await new Promise(resolve => setTimeout(resolve, 25))
      assert.equal((await reloaded.callRpc("document", { missionID: m.id })).mission.autonomy.phase, "quota")
      failWrite = false
      // Reload while the delivered retry is still busy executing: must not send a duplicate retry.
      h.sessions.get(m.sessionID)!.time = { busy: DateTime.makeUnsafe(now) }
      await reloaded.dispose()
      const reloadedBusy = await createMockPluginHarness({
        autonomous: true,
        storageData: h.storageData,
        sessions: h.sessions,
        now: () => now,
      })
      try {
        await new Promise(resolve => setTimeout(resolve, 25))
        assert.equal(reloadedBusy.prompts.length, 0)
        // Once the executing retry goes idle, idle() advances cleanly out of quota.
        await Effect.runPromise(reloadedBusy.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
        const after = (await reloadedBusy.callRpc("document", { missionID: m.id })).mission
        assert.equal(after.autonomy.phase, "working")
        assert.equal(reloadedBusy.prompts.length, 1)
      } finally { await reloadedBusy.dispose() }
    } finally { await reloaded.dispose() }
  } finally { await h.dispose() }
})
