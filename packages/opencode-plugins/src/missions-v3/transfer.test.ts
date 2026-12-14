import assert from "node:assert/strict"
import { it } from "node:test"
import { Effect } from "effect"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const brief = { title: "Check", objective: "Verify" }
const worker = "ses_worker"
const work = { action: "create", key: "work", sessionID: worker, status: "running" }
const next = { ...work, key: "next", status: "pending", blockedBy: ["work"] }
const done = { outcome: "completed", summary: "Done" }
const conflict = { data: { code: "conflict" } }
const read = async (h: MockHarness, missionID: string): Promise<MissionDocV3> => (await h.callRpc("get", { missionID })).mission
const control = async (h: MockHarness, missionID: string, action: string) =>
  h.callRpc("control", { missionID, action, expectedRevision: (await read(h, missionID)).revision })

async function readySuccessor(h: MockHarness, assignFirstLate: boolean) {
  const m = await h.callRpc("create", brief)
  const task = (fields: Record<string, unknown>) => h.callTool("mission_task", fields, m.sessionID)
  await task(assignFirstLate ? { action: "create", key: work.key } : work)
  await task(next)
  if (assignFirstLate) await task({ ...work, action: "update" })
  await h.callTool("mission_report", { ...done, taskKey: work.key }, m.sessionID)
  return m
}

for (const assignFirstLate of [false, true]) {
  for (const via of ["report", "update", "worker"]) {
    it(`keeps the assigned successor after coordinator settlement (${via}, late first binding: ${assignFirstLate})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const m = await readySuccessor(h, assignFirstLate)
        const outcome = via === "update" ? "failed" : "completed"
        await h.callTool("mission_report", { ...done, outcome }, m.sessionID)
        if (via === "update") {
          await h.callTool("mission_task", { action: "update", key: next.key, status: "completed", summary: "Second" }, m.sessionID)
        } else {
          await h.callTool("mission_report", { ...done, taskKey: next.key }, via === "worker" ? worker : m.sessionID)
        }
        const reloaded = await createMockPluginHarness({ storageData: h.storageData, skipStartupReconcile: true })
        try {
          const correction = await reloaded.callTool("mission_report", { outcome: "failed", summary: "Correction" }, worker)
          assert.equal(correction.report.nodeKey, next.key)
          const saved = await read(reloaded, m.id)
          assert.deepEqual(saved.nodes.map(n => [n.status, n.summary]), [["completed", "Done"], ["failed", "Correction"]])
          assert.deepEqual([saved.status, saved.runs.at(-1)?.status], [outcome, outcome])
        } finally { await reloaded.dispose() }
      } finally { await h.dispose() }
    })
  }
}

for (const order of ["coordinator first", "task first", "transfer before replay"]) {
  for (const reporter of ["worker", "coordinator"]) {
    it(`replays the accepted successor result during child resume (${order}, ${reporter})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const m = await readySuccessor(h, true)
        const child = await h.callRpc("create", { ...brief, parentID: m.id })
        const other = order === "transfer before replay" ? await h.callRpc("create", brief) : undefined
        await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
        const finish = () => h.callTool("mission_report", done, m.sessionID)
        const submit = () => h.callTool("mission_report", { taskKey: next.key, outcome: "failed", summary: "Second" },
          reporter === "worker" ? worker : m.sessionID)
        const command = h.ctx.session.command
        let receipt: string | undefined, transferred = false
        Object.assign(h.ctx.session, {
          command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
            if (input.text === "resume" && input.sessionID === child.sessionID) {
              if (order !== "task first") await finish()
              receipt = (await submit()).report.nodeKey
              if (order === "task first") await finish()
            }
            if (other && input.text === "clear" && input.sessionID === m.sessionID) {
              await h.callTool("mission_task", { ...work, key: "new" }, other.sessionID)
              transferred = true
            }
          }))),
        })
        await control(h, m.id, "resume")
        assert.equal(receipt, next.key)
        assert.equal(transferred, !!other)
        const saved = await read(h, m.id)
        assert.equal(saved.status, "completed")
        assert.deepEqual(saved.nodes.slice(0, 2).map(n => n.status), ["completed", other ? "ready" : "failed"])
        assert.equal(saved.reports.filter(r => r.nodeKey === next.key).length, 1)
        const late = await h.callTool("mission_report", { outcome: "failed", summary: "Late" }, worker)
        assert.equal(late.report.nodeKey, other ? "new" : next.key)
        assert.equal((await read(h, m.id)).nodes[0]?.summary, "Done")
      } finally { await h.dispose() }
    })
  }
}

for (const status of ["pending", "cancelled"]) {
  it(`does not give a ${status} successor the conversation when its parent closes`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      for (const task of [work, next]) await h.callTool("mission_task", task, m.sessionID)
      if (status === "cancelled") await h.callTool("mission_task", { action: "update", key: next.key, status }, m.sessionID)
      await h.callTool("mission_report", { taskKey: work.key, outcome: "failed", summary: "First" }, m.sessionID)
      await h.callTool("mission_report", done, m.sessionID)
      const late = await h.callTool("mission_report", { outcome: "failed", summary: "Late" }, worker)
      assert.equal(late.report.nodeKey, work.key)
      assert.equal((await read(h, m.id)).nodes[1]?.status, status)
    } finally { await h.dispose() }
  })
}

for (const futureFirst of [true, false]) {
  for (const close of ["completed", "failed", "stop"]) {
    it(`ignores a late preassignment cancelled after ${close} (future first: ${futureFirst})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const m = await h.callRpc("create", brief)
        const future = { action: "create", key: next.key, blockedBy: next.blockedBy }
        for (const task of futureFirst ? [future, work] : [work, future]) {
          await h.callTool("mission_task", task, m.sessionID)
        }
        await h.callTool("mission_report", { outcome: "failed", summary: "First" }, worker)
        const update = (fields: Record<string, unknown>) =>
          h.callTool("mission_task", { action: "update", key: next.key, ...fields }, m.sessionID)
        await update({ sessionID: worker })
        if (close === "stop") await control(h, m.id, "stop")
        else await h.callTool("mission_report", { ...done, outcome: close }, m.sessionID)
        assert.equal((await read(h, m.id)).nodes.find(n => n.key === next.key)?.status, "pending")
        await update({ status: "cancelled" })
        const late = { outcome: "failed", summary: "Late" }
        assert.equal((await h.callTool("mission_report", late, worker)).report.nodeKey, work.key)
        await h.callTool("mission_report", { ...late, taskKey: work.key }, worker)
        const saved = await read(h, m.id)
        assert.equal(saved.nodes.find(n => n.key === next.key)?.status, "cancelled")
        assert.equal(saved.status, close === "stop" ? "stopped" : close)
        assert.deepEqual(h.interruptedSessions, close === "stop" ? [m.sessionID] : [])
      } finally { await h.dispose() }
    })
  }
}

for (const assignFirstLate of [false, true]) {
  const order = assignFirstLate ? "next assigned first" : "work assigned first"
  for (const status of ["completed", "failed", "blocked"]) {
    for (const via of ["update", "update with summary", "report"]) {
      it(`keeps ${status} on the successor via ${via} (${order})`, async () => {
        const h = await createMockPluginHarness({ skipStartupReconcile: true })
        try {
          const m = await readySuccessor(h, assignFirstLate)
          const task = (fields: Record<string, unknown>) => h.callTool("mission_task", fields, m.sessionID)
          await task({ action: "create", key: "sibling", blockedBy: [work.key] })
          if (via === "report") {
            const { report } = await h.callTool("mission_report", { outcome: status, summary: "Result" }, worker)
            assert.equal(report.nodeKey, next.key)
          } else {
            await task({ action: "update", key: next.key, status, ...(via === "update" ? {} : { summary: "Result" }) })
          }
          if (status === "blocked") {
            if (via === "update") await control(h, m.id, "stop")
            else await h.callTool("mission_report", { ...done, outcome: via === "report" ? "failed" : "completed" }, m.sessionID)
          }
          const late = await h.callTool("mission_report", { outcome: "failed", summary: "Late" }, worker)
          const saved = await read(h, m.id)
          assert.equal(late.report.nodeKey, next.key)
          assert.deepEqual(saved.nodes.map(n => n.status),
            ["completed", saved.status === "stopped" ? "blocked" : "failed", "ready"])
          assert.equal(saved.nodes[0]?.summary, "Done")
        } finally { await h.dispose() }
      })
    }
  }
}

for (const finish of ["stop", "completed"]) {
  it(`retains the blocked worker across ${finish}, reload and a subsequent handoff`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await readySuccessor(h, true)
      await h.callTool("mission_report", { outcome: "blocked", summary: "Waiting" }, worker)
      await h.callTool("mission_task", { ...next, key: "future", blockedBy: [next.key] }, m.sessionID)
      await h.callTool("mission_task", { action: "update", key: work.key, status: "completed", summary: "Correction" }, m.sessionID)
      if (finish === "stop") await control(h, m.id, "stop")
      else await h.callTool("mission_report", done, m.sessionID)
      const other = await h.callRpc("create", brief)
      const reloaded = await createMockPluginHarness({ storageData: h.storageData, skipStartupReconcile: true })
      try {
        const late = await reloaded.callTool("mission_report", { ...done, taskKey: next.key }, worker)
        assert.equal(late.report.nodeKey, next.key)
        assert.equal((await read(reloaded, m.id)).nodes[0]?.summary, "Correction")
        await reloaded.callTool("mission_task", { ...work, key: "new" }, other.sessionID)
        const old = await read(reloaded, m.id)
        await assert.rejects(reloaded.callTool("mission_report", { ...done, taskKey: next.key }, m.sessionID), /changed/)
        assert.equal((await reloaded.callTool("mission_report", done, worker)).report.nodeKey, "new")
        assert.deepEqual(await read(reloaded, m.id), old)
      } finally { await reloaded.dispose() }
    } finally { await h.dispose() }
  })
}

it("keeps a future task's cancellation and a historical correction behind the last executed task", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await readySuccessor(h, true)
    const update = (key: string, status: string) =>
      h.callTool("mission_task", { action: "update", key, status, summary: status }, m.sessionID)
    await h.callTool("mission_task", { ...next, key: "future", blockedBy: [next.key] }, m.sessionID)
    await update(next.key, "completed")
    await update("future", "cancelled")
    await update(work.key, "failed")
    const late = await h.callTool("mission_report", done, worker)
    assert.equal(late.report.nodeKey, next.key)
    assert.deepEqual((await read(h, m.id)).nodes.map(n => n.status), ["failed", "completed", "cancelled"])
  } finally { await h.dispose() }
})

for (const from of ["ready", "blocked"]) {
  for (const followup of ["repeat", "explicit", "progress", "stop and reload", "deferred"]) {
    it(`keeps a direct result from ${from} on the successor (${followup})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      let current = h
      try {
        const m = await readySuccessor(h, followup !== "progress")
        if (from === "blocked") await h.callTool("mission_report", { outcome: "blocked", summary: "Waiting" }, worker)
        const result = { outcome: "failed", summary: "Needs work" }
        const submit = () => h.callTool("mission_report", result, worker)
        if (followup === "deferred") {
          await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
          const command = h.ctx.session.command
          Object.assign(h.ctx.session, {
            command: (input: Parameters<typeof command>[0]) => Effect.promise(submit).pipe(Effect.andThen(command(input))),
          })
          await control(h, m.id, "resume")
        } else assert.equal((await submit()).report.nodeKey, next.key)
        if (followup === "stop and reload") {
          await control(h, m.id, "stop")
          current = await createMockPluginHarness({ storageData: h.storageData, skipStartupReconcile: true })
        }
        const system: Array<{ type: "text"; text: string }> = []
        await Effect.runPromise(current.contextHooks[0]!({ sessionID: worker, system }))
        const again = followup === "explicit" ? { ...result, taskKey: next.key }
          : followup === "progress" ? { outcome: "progress", summary: "Retry" } : result
        const { report } = await current.callTool("mission_report", again, worker)
        const saved = await read(current, m.id)
        assert.deepEqual(saved.nodes.map(n => [n.status, n.summary]), [
          ["completed", "Done"], followup === "progress" ? ["running", "Retry"] : ["failed", "Needs work"],
        ])
        assert.equal(report.nodeKey, next.key)
        assert.match(system[0]!.text, /Assigned Task: next /)
        if (followup === "stop and reload") assert.equal(saved.status, "stopped")
      } finally {
        if (current !== h) await current.dispose()
        await h.dispose()
      }
    })
  }
}

it("keeps the directly completed task ahead of historical corrections until a real transfer", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await readySuccessor(h, true)
    await h.callTool("mission_report", { ...done, taskKey: next.key }, m.sessionID)
    await h.callTool("mission_report", { ...done, taskKey: work.key, summary: "Clarified" }, m.sessionID)
    assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, next.key)
    const other = await h.callRpc("create", brief)
    await h.callTool("mission_task", { ...work, key: "transferred" }, other.sessionID)
    await assert.rejects(h.callTool("mission_report", { ...done, taskKey: next.key }, m.sessionID), /changed/)
    assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, "transferred")
  } finally { await h.dispose() }
})

it("does not promote a coordinator's explicit result over another task owning the conversation", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    await h.callTool("mission_task", { ...work, status: "blocked" }, m.sessionID)
    await h.callTool("mission_task", { ...work, key: "current", status: "ready" }, m.sessionID)
    await h.callTool("mission_report", { ...done, taskKey: work.key }, m.sessionID)
    await h.callTool("mission_task", { action: "update", key: "current", status: "cancelled" }, m.sessionID)
    const late = await h.callTool("mission_report", { outcome: "failed", summary: "Late" }, worker)
    assert.equal(late.report.nodeKey, "current")
    assert.deepEqual((await read(h, m.id)).nodes.map(n => n.status), ["completed", "cancelled"])
  } finally { await h.dispose() }
})

for (const timing of ["direct", "resume", "refused stop"]) {
  it(`accepts the coordinator's explicit blocked task despite a newer ready assignment (${timing})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      const task = (fields: Record<string, unknown>) => h.callTool("mission_task", { action: "create", ...fields }, m.sessionID)
      await task({ key: "check", status: "running", sessionID: worker })
      await task({ key: "followup", blockedBy: ["check"] })
      await h.callTool("mission_report", { outcome: "blocked", summary: "Waiting" }, worker)
      await task({ key: "another", sessionID: worker })
      const explicit = { ...done, taskKey: "check" }
      await assert.rejects(h.callTool("mission_report", explicit, worker), /assigned task/)
      const report = () => h.callTool("mission_report", explicit, m.sessionID)
      if (timing === "direct") await report()
      else {
        if (timing === "resume") await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
        const command = h.ctx.session.command
        Object.assign(h.ctx.session, {
          command: (input: Parameters<typeof command>[0]) => Effect.promise(report).pipe(
            Effect.andThen(timing === "resume" ? command(input) : Effect.fail(new Error("refused")))),
        })
        if (timing === "resume") await control(h, m.id, "resume")
        else await assert.rejects(control(h, m.id, "stop"), conflict)
      }
      const saved = await read(h, m.id)
      assert.deepEqual(saved.nodes.map(n => n.status), ["completed", "ready", "ready"])
      assert.deepEqual(saved.reports.map(r => [r.sessionID, r.nodeKey]), [[worker, "check"], [m.sessionID, "check"]])
      assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, "another")
    } finally { await h.dispose() }
  })
}

for (const setup of ["work first", "dependency first", "stopped predecessor"]) {
  for (const action of ["worker", "coordinator", "pause", "stop"]) {
    it(`uses the executing assignment for ${action}: ${setup}`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const m = await h.callRpc("create", brief)
        h.sessions.set(worker, { id: worker, title: "Work", projectID: m.projectID })
        if (setup === "stopped predecessor") {
          const old = await h.callRpc("create", brief)
          await h.callTool("mission_task", { ...work, key: "earlier", status: "blocked" }, old.sessionID)
          await h.callTool("mission_task", { ...work, key: "old" }, old.sessionID)
          await control(h, old.id, "stop")
          h.interruptedSessions.length = 0
          await h.callTool("mission_task", work, m.sessionID)
          assert.equal((await h.callTool("mission_read", {}, worker)).mission.id, m.id)
        } else {
          for (const task of setup === "work first" ? [work, next] : [next, work]) {
            await h.callTool("mission_task", task, m.sessionID)
          }
        }
        if (action === "worker" || action === "coordinator") {
          if (action === "worker") {
            const blocked = await h.callTool("mission_report", { outcome: "blocked", summary: "Waiting" }, worker)
            assert.equal(blocked.report.nodeKey, work.key)
          }
          const { report } = action === "worker" ? await h.callTool("mission_report", done, worker)
            : await h.callTool("mission_report", { ...done, taskKey: work.key }, m.sessionID)
          assert.equal(report.nodeKey, work.key)
          const saved = await read(h, m.id)
          assert.equal(saved.nodes.find(n => n.key === work.key)?.status, "completed")
          if (setup !== "stopped predecessor") {
            assert.equal(saved.nodes.find(n => n.key === next.key)?.status, "ready")
            assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, next.key)
          }
        } else {
          const { mission } = await control(h, m.id, action)
          assert.equal(mission.status, action === "pause" ? "paused" : "stopped")
          assert.deepEqual(h.interruptedSessions.sort(), [worker, m.sessionID].sort())
          if (action === "stop") assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, work.key)
        }
      } finally { await h.dispose() }
    })
  }
}

it("keeps a restarted predecessor out of the way until its blocked task is explicitly assigned again", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const old = await h.callRpc("create", brief)
    const current = await h.callRpc("create", brief)
    h.sessions.set(worker, { id: worker, title: "Work", projectID: old.projectID })
    await h.callTool("mission_task", { ...work, key: "blocked", status: "blocked" }, old.sessionID)
    await h.callTool("mission_task", work, old.sessionID)
    await control(h, old.id, "stop")
    await h.callTool("mission_task", work, current.sessionID)
    await control(h, old.id, "start")
    assert.equal((await h.callTool("mission_read", {}, worker)).mission.id, current.id)
    await h.callTool("mission_report", done, worker)
    await h.callTool("mission_task", { ...work, key: "blocked", action: "update" }, old.sessionID)
    assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, "blocked")
    assert.equal((await read(h, current.id)).reports.length, 1)
  } finally { await h.dispose() }
})

it("stops a settled child's running worker even when its successor is queued in the same conversation", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    h.sessions.set(worker, { id: worker, title: "Work", projectID: root.projectID })
    for (const task of [work, next]) await h.callTool("mission_task", task, child.sessionID)
    await h.callTool("mission_report", done, child.sessionID)
    await control(h, root.id, "stop")
    assert.deepEqual((await read(h, child.id)).nodes.map(n => n.status), ["cancelled", "pending"])
  } finally { await h.dispose() }
})

for (const status of ["completed", "running"]) {
  it(`recognizes a migrated coordinator shared with a ${status} Mission`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const active = await h.callRpc("create", brief)
      const prior = { ...active, id: "msn_prior", rootID: "msn_prior", status, runs: [], createdAt: active.createdAt + 1 }
      h.storageData.set(missionDocKey(projectTokenFor(active.projectID, active.projectCanonical), prior.id), prior)
      if (status === "running") {
        await assert.rejects(h.callTool("mission_report", done, active.sessionID), /ambiguous/i)
        for (const action of ["pause", "stop"]) await assert.rejects(control(h, active.id, action), conflict)
        assert.deepEqual(h.interruptedSessions, [])
      } else {
        assert.equal((await h.callTool("mission_read", {}, active.sessionID)).mission.id, active.id)
        assert.equal((await control(h, active.id, "pause")).mission.status, "paused")
        assert.equal((await control(h, active.id, "stop")).mission.status, "stopped")
        assert.deepEqual(h.interruptedSessions, [active.sessionID, active.sessionID])
        assert.deepEqual(await read(h, prior.id), prior)
      }
    } finally { await h.dispose() }
  })
}

for (const parent of ["legitimate", "foreign", "foreign marker", "foreign project"]) {
  it(`checks the native parent of a migrated child coordinator: ${parent}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      const session = {
        ...h.sessions.get(child.sessionID)!,
        parentID: parent === "foreign" ? "ses_other" : root.sessionID,
        projectID: parent === "foreign project" ? "prj_other" : root.projectID,
        metadata: { "codenomad.mission": { missionID: parent === "foreign marker" ? root.id : child.id } },
      }
      h.sessions.set(child.sessionID, session)
      if (parent === "legitimate") {
        assert.equal((await control(h, child.id, "pause")).mission.status, "paused")
        assert.equal((await control(h, child.id, "stop")).mission.status, "stopped")
        assert.deepEqual(h.interruptedSessions, [child.sessionID, child.sessionID])
      } else {
        for (const action of ["pause", "stop"]) await assert.rejects(control(h, child.id, action), conflict)
        assert.deepEqual(h.interruptedSessions, [])
      }
    } finally { await h.dispose() }
  })
}

it("keeps the original coordinator's explicit evidence for a cancelled task during the successor's reservation", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const old = await h.callRpc("create", brief)
    const m = await h.callRpc("create", brief)
    h.sessions.set(worker, { id: worker, title: "Work", projectID: m.projectID })
    await h.callTool("mission_task", work, old.sessionID)
    await h.callTool("mission_task", { action: "update", key: work.key, status: "cancelled" }, old.sessionID)
    await h.callTool("mission_task", work, m.sessionID)
    const late = { ...done, taskKey: work.key, evidence: ["late"] }
    await assert.rejects(h.callTool("mission_report", { ...late, missionID: old.id }, worker), /assigned Mission/)
    const before = h.prompts.length
    const interrupt = h.ctx.session.interrupt
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) => interrupt(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID === worker) await h.callTool("mission_report", late, old.sessionID)
      }))),
    })
    await control(h, m.id, "pause")
    const previous = await read(h, old.id)
    assert.equal(previous.nodes[0]?.status, "cancelled")
    assert.deepEqual(previous.reports.map(r => [r.sessionID, r.nodeKey, r.evidence]), [[old.sessionID, work.key, late.evidence]])
    const current = await read(h, m.id)
    assert.equal(current.nodes[0]?.status, "running")
    assert.deepEqual(current.reports, [])
    assert.equal(h.prompts.length, before)
  } finally { await h.dispose() }
})
