import assert from "node:assert/strict"
import { it } from "node:test"
import { Effect, type Schema } from "effect"
import { missionDocKey, projectTokenFor } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const brief = { title: "Check", objective: "Verify" }
const worker = "ses_worker"
const done = { outcome: "completed", summary: "First" }
const late = { outcome: "failed", summary: "Late", evidence: ["receipt"] }

async function plan(h: MockHarness) {
  const m = await h.callRpc("create", brief)
  const task = (action: string, key: string, fields = {}) =>
    h.callTool("mission_task", { action, key, ...fields }, m.sessionID)
  const report = (fields: Record<string, unknown>) => h.callTool("mission_report", fields, worker)
  await task("create", "gate")
  return { m, task, report }
}

for (const state of ["pending", "ready", "blocked"]) {
  for (const proof of ["running", "progress", "blocked", "failed", "completed"]) {
    for (const explicit of [false, true]) {
      it(`retains ${proof} evidence after ${state} and cancellation (explicit: ${explicit})`, async () => {
        const h = await createMockPluginHarness({ skipStartupReconcile: true })
        try {
          const { m, task, report } = await plan(h)
          await task("create", "first", { sessionID: worker, status: "running" })
          await report(done)
          await task("create", "second", { sessionID: worker, status: proof === "blocked" ? "ready" : "running" })
          if (proof !== "running") await report({ outcome: proof, summary: "Started" })
          await task("update", "second", { status: state, blockedBy: state === "pending" ? ["gate"] : [] })
          await task("update", "second", { status: "cancelled" })
          const next = await createMockPluginHarness({ storageData: h.storageData, skipStartupReconcile: true })
          try {
            const result = await next.callTool("mission_report", { ...late, ...(explicit ? { taskKey: "second" } : {}) }, worker)
            assert.equal(result.report.nodeKey, "second")
            const { mission } = await next.callRpc("get", { missionID: m.id })
            assert.deepEqual(mission.nodes.slice(1).map((n: { status: string }) => n.status), ["completed", "cancelled"])
            assert.equal(mission.nodes[1].summary, "First")
            assert.deepEqual(mission.reports.at(-1).evidence, late.evidence)
            assert.equal(next.prompts.length, 0)
          } finally { await next.dispose() }
        } finally { await h.dispose() }
      })
    }
  }
}

for (const state of ["pending", "ready", "blocked"]) {
  for (const close of [false, true]) it(`retains a rank-zero execution despite a later ${state} preassignment (settled: ${close})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { m, task, report } = await plan(h)
      await task("create", "executed", { sessionID: worker, status: "running" })
      await task("update", "executed", { status: "pending", blockedBy: ["gate"] })
      await task("update", "executed", { status: "cancelled" })
      await task("create", "future", { sessionID: worker, status: state, blockedBy: state === "pending" ? ["gate"] : [] })
      if (close) await h.callTool("mission_report", done, m.sessionID)
      await task("update", "future", { status: "cancelled" })
      assert.equal((await report(late)).report.nodeKey, "executed")
      const view = await h.callTool("mission_read", {}, m.sessionID)
      assert.ok(!("workerOrder" in view.mission) && !("workerExecution" in view.mission))
    } finally { await h.dispose() }
  })
}

for (const transfer of ["same mission", "other mission"]) {
  it(`preserves a real handoff to the ${transfer} after the earlier execution is requeued`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { m, task, report } = await plan(h)
      await task("create", "first", { sessionID: worker, status: "running" })
      await report({ outcome: "progress", summary: "Started" })
      await task("update", "first", { status: "pending", blockedBy: ["gate"] })
      const target = transfer === "same mission" ? m : await h.callRpc("create", brief)
      if (target !== m) await h.callTool("mission_report", done, m.sessionID)
      await h.callTool("mission_task", { action: "create", key: "new", sessionID: worker, status: "running" }, target.sessionID)
      await report(done)
      await task("update", "first", { status: "cancelled" })
      const next = await createMockPluginHarness({ storageData: h.storageData, skipStartupReconcile: true })
      try {
        assert.equal((await next.callTool("mission_report", late, worker)).report.nodeKey, "new")
        await assert.rejects(next.callTool("mission_report", { ...late, taskKey: "first" }, worker), /assigned task/)
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

it("keeps the executed owner in context while a later preassignment is still pending", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { task, report } = await plan(h)
    await task("create", "executed", { sessionID: worker, status: "running" })
    await report(done)
    await task("create", "future", { sessionID: worker, status: "pending", blockedBy: ["gate"] })
    const system: Array<{ type: "text"; text: string }> = []
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: worker, system }))
    assert.match(system[0]!.text, /Assigned Task: executed /)
    assert.equal((await report(late)).report.nodeKey, "executed")
  } finally { await h.dispose() }
})

it("keeps a legacy result when an unstarted pending task is withdrawn", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { m, task, report } = await plan(h)
    await task("create", "work", { sessionID: worker, status: "running" })
    await report(done)
    const key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
    const legacy = structuredClone(h.storageData.get(key)) as Record<string, Schema.Json>
    delete legacy.workerExecution
    delete legacy.workerOrder
    h.storageData.set(key, legacy)
    await task("create", "future", { sessionID: worker, status: "pending", blockedBy: ["gate"] })
    await task("update", "future", { status: "cancelled" })
    assert.equal((await report(late)).report.nodeKey, "work")
  } finally { await h.dispose() }
})

it("does not copy execution evidence onto a different session when rebinding a pending task", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { task, report } = await plan(h)
    await task("create", "work", { sessionID: worker, status: "running" })
    await report(done)
    await task("create", "other", { sessionID: "ses_other", status: "running" })
    await task("update", "other", { status: "pending", blockedBy: ["gate"] })
    await task("update", "other", { sessionID: worker })
    await task("update", "other", { status: "cancelled" })
    assert.equal((await report(late)).report.nodeKey, "work")
  } finally { await h.dispose() }
})

async function reservation(prior: "running" | "cancelled" | "completed" | "partial stop", bind = true) {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  const { m, task, report } = await plan(h)
  const other = await h.callRpc("create", brief)
  const future = (action: string, key: string, fields = {}) =>
    h.callTool("mission_task", { action, key, ...fields }, other.sessionID)
  const stop = (host: MockHarness) => host.callRpc("control", { missionID: m.id, action: "stop" })
  h.sessions.set(worker, { id: worker, projectID: m.projectID, title: "Work" })
  await task("create", "old", { sessionID: worker, status: "running" })
  await report({ outcome: "progress", summary: "Started" })
  if (prior === "cancelled") await task("update", "old", { status: "cancelled" })
  if (prior === "completed") await report(done)
  if (prior === "partial stop") {
    const interrupt = h.ctx.session.interrupt
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) =>
        input.sessionID === worker ? Effect.fail(new Error("Busy")) : interrupt(input),
    })
    await assert.rejects(stop(h), { data: { code: "conflict" } })
    Object.assign(h.ctx.session, { interrupt })
  }
  await future("create", "gate")
  await future("create", "future", { ...(bind ? { sessionID: worker } : {}), blockedBy: ["gate"] })
  const reload = async () => {
    const next = await createMockPluginHarness({ storageData: h.storageData, goals: h.goals, skipStartupReconcile: true })
    for (const [id, info] of h.sessions) next.sessions.set(id, info)
    return next
  }
  return { h, m, other, future, report, stop, reload }
}

for (const prior of ["completed", "partial stop"] as const) {
  for (const change of ["cancel and bind", "cancel then bind", "complete then bind", "fail and bind", "late gate", "late binding"]) {
    it(`preserves ${prior} authority across a non-owning association (${change})`, async () => {
      const { h, m, other, future, stop, reload } = await reservation(prior, change === "late gate")
      try {
        const update = (fields: Record<string, unknown>) => future("update", "future", fields)
        if (change.startsWith("late")) {
          await h.callTool("mission_report", done, other.sessionID)
          await h.callTool("mission_report", { ...done, taskKey: "gate" }, other.sessionID)
          if (change === "late binding") await update({ sessionID: worker })
        } else {
          const status = change.startsWith("cancel") ? "cancelled" : change.startsWith("fail") ? "failed" : "completed"
          if (change.includes("then")) await update({ status })
          await update({ sessionID: worker, status })
        }
        const next = await reload()
        try {
          const before = (await next.callRpc("get", { missionID: other.id })).mission
          if (prior === "partial stop") {
            assert.equal((await stop(next)).mission.status, "stopped")
            assert.deepEqual(next.interruptedSessions, [worker])
          }
          for (const fields of [{}, { taskKey: "old" }]) {
            assert.equal((await next.callTool("mission_report", { ...late, ...fields }, worker)).report.nodeKey, "old")
          }
          assert.deepEqual((await next.callRpc("get", { missionID: other.id })).mission, before)
          assert.equal((await next.callRpc("get", { missionID: m.id })).mission.reports.at(-1).summary, "Late")
        } finally { await next.dispose() }
      } finally { await h.dispose() }
    })
  }
}

for (const timing of ["before close", "after close", "after start"]) {
  for (const execute of [false, true]) {
    it(`revokes a partial Stop when the gate clears ${timing} (execute: ${execute})`, async () => {
      const { h, other, future, report, stop, reload } = await reservation("partial stop")
      try {
        const release = () => h.callTool("mission_report", { ...done, taskKey: "gate" }, other.sessionID)
        if (timing === "before close") await release()
        await h.callTool("mission_report", done, other.sessionID)
        if (timing === "after close") await release()
        await h.callRpc("control", { missionID: other.id, action: "start" })
        if (timing === "after start") await release()
        if (execute) {
          await future("update", "future", { status: "running" })
          assert.equal((await report({ outcome: "progress", summary: "New" })).report.nodeKey, "future")
          assert.equal((await report(done)).report.nodeKey, "future")
        }
        await h.callRpc("delete", { missionID: other.id, deleteSessions: false })
        const next = await reload()
        try {
          await assert.rejects(stop(next), { data: { code: "conflict" } })
          assert.ok(!next.interruptedSessions.includes(worker))
          await assert.rejects(next.callTool("mission_report", late, worker))
        } finally { await next.dispose() }
      } finally { await h.dispose() }
    })
  }
}

for (const prior of ["running", "cancelled", "partial stop"] as const) {
  for (const withdrawn of [false, true]) {
    it(`keeps the ${prior} owner across a foreign reservation (withdrawn: ${withdrawn})`, async () => {
      const { h, m, other, future, stop, reload } = await reservation(prior)
      try {
        if (withdrawn) await future("update", "future", { status: "cancelled" })
        const next = await reload()
        try {
          if (prior !== "cancelled") {
            assert.equal((await stop(next)).mission.status, "stopped")
            assert.equal(next.interruptedSessions.filter(s => s === worker).length, 1)
          }
          for (const fields of [{}, { taskKey: "old" }]) {
            assert.equal((await next.callTool("mission_report", { ...late, ...fields }, worker)).report.nodeKey, "old")
          }
          const previous = (await next.callRpc("get", { missionID: m.id })).mission
          const planned = (await next.callRpc("get", { missionID: other.id })).mission
          assert.equal(previous.nodes[1].status, "cancelled")
          assert.equal(previous.reports.length, 3)
          assert.deepEqual(planned.reports, [])
          assert.equal(planned.nodes[1].status, withdrawn ? "cancelled" : "pending")
          assert.equal(next.prompts.length, 0)
        } finally { await next.dispose() }
      } finally { await h.dispose() }
    })
  }
}

for (const promotion of ["dependency", "remove gate", "dispatch"]) {
  it(`transfers the reservation on ${promotion} and keeps the previous Stop revoked after deletion`, async () => {
    const { h, other, future, report, stop, reload } = await reservation("partial stop")
    try {
      assert.equal((await report(late)).report.nodeKey, "old")
      if (promotion === "dependency") await h.callTool("mission_report", { ...done, taskKey: "gate" }, other.sessionID)
      else await future("update", "future", promotion === "dispatch" ? { status: "running" } : { blockedBy: [] })
      assert.equal((await report(done)).report.nodeKey, "future")
      await assert.rejects(stop(h), { data: { code: "conflict" } })
      await h.callRpc("delete", { missionID: other.id, deleteSessions: false })
      const next = await reload()
      try {
        await assert.rejects(stop(next), { data: { code: "conflict" } })
        assert.ok(!next.interruptedSessions.includes(worker))
        await assert.rejects(next.callTool("mission_report", late, worker))
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

it("keeps two real executions ambiguous after promotion", async () => {
  const { h, future, report, stop } = await reservation("running")
  try {
    assert.equal((await report({ outcome: "progress", summary: "Still working" })).report.nodeKey, "old")
    await future("update", "future", { status: "running" })
    await assert.rejects(report(late), /ambiguous/i)
    await assert.rejects(stop(h), { data: { code: "conflict" } })
    assert.deepEqual(h.interruptedSessions, [])
  } finally { await h.dispose() }
})

it("does not advance an old execution when reopening it behind a gate", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { task, report } = await plan(h)
    for (const key of ["first", "second"]) {
      await task("create", key, { sessionID: worker, status: "running" })
      await report(done)
    }
    await task("update", "first", { status: "pending", blockedBy: ["gate"] })
    await task("update", "first", { status: "cancelled" })
    assert.equal((await report(late)).report.nodeKey, "second")
  } finally { await h.dispose() }
})

it("keeps a reservation available through another execution until its own gate clears", async () => {
  const { h, other, report, reload } = await reservation("cancelled")
  try {
    const third = await h.callRpc("create", brief)
    await h.callTool("mission_task", { action: "create", key: "actual", status: "running", sessionID: worker }, third.sessionID)
    assert.equal((await report(done)).report.nodeKey, "actual")
    await h.callTool("mission_task", { action: "update", key: "gate", status: "completed" }, other.sessionID)
    const next = await reload()
    try {
      assert.equal((await next.callTool("mission_report", done, worker)).report.nodeKey, "future")
      await next.callRpc("delete", { missionID: other.id, deleteSessions: false })
      await assert.rejects(next.callTool("mission_report", late, worker))
    } finally { await next.dispose() }
  } finally { await h.dispose() }
})

it("admits a worker's result that makes its own successor ready during interruption", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { m, task, report } = await plan(h)
    h.sessions.set(worker, { id: worker, projectID: m.projectID, title: "Work" })
    await task("create", "work", { sessionID: worker, status: "running" })
    await task("create", "future", { sessionID: worker, blockedBy: ["work"] })
    const interrupt = h.ctx.session.interrupt
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) => interrupt(input).pipe(Effect.tap(() =>
        input.sessionID === worker ? Effect.promise(() => report(done)) : Effect.void)),
    })
    const { mission } = await h.callRpc("control", { missionID: m.id, action: "pause" })
    assert.deepEqual(mission.nodes.slice(1).map((n: { status: string }) => n.status), ["completed", "ready"])
    assert.equal((await report(late)).report.nodeKey, "future")
  } finally { await h.dispose() }
})

it("keeps the binding of two accepted reports when progress reopens the same task during resume", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { m, task, report } = await plan(h)
    await task("create", "work", { sessionID: worker, status: "running" })
    await report(done)
    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.text !== "resume") return
        await report({ outcome: "progress", summary: "Retry" })
        await report(late)
      }))),
    })
    const { mission } = await h.callRpc("control", { missionID: m.id, action: "resume" })
    assert.equal(mission.reports.at(-1).summary, late.summary)
    assert.equal(mission.nodes[1].status, "failed")
  } finally { await h.dispose() }
})
