import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const brief = { title: "Check", objective: "Verify" }
const conflict = { data: { code: "conflict" } }
const worker = "ses_worker"
const task = { action: "create", key: "work", sessionID: worker, status: "running" }
const final = { outcome: "completed", summary: "Done" }
const read = async (h: MockHarness, missionID: string) => (await h.callRpc("get", { missionID })).mission
const stop = async (h: MockHarness, missionID: string) =>
  h.callRpc("control", { missionID, action: "stop", expectedRevision: (await read(h, missionID)).revision })

async function refuseWorkerStop(h: MockHarness, missionID: string) {
  const interrupt = h.ctx.session.interrupt
  Object.assign(h.ctx.session, {
    interrupt: (input: Parameters<typeof interrupt>[0]) =>
      input.sessionID === worker ? Effect.fail(new Error("refused")) : interrupt(input),
  })
  try { await assert.rejects(stop(h, missionID), conflict) }
  finally { Object.assign(h.ctx.session, { interrupt }) }
}

for (const removal of ["archive", "delete", "reassign"]) {
  it(`never revives a refused Stop after transfer and ${removal} of the successor`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const old = await h.callRpc("create", brief)
      h.sessions.set(worker, { id: worker, title: "Work", projectID: old.projectID })
      await h.callTool("mission_task", task, old.sessionID)
      await refuseWorkerStop(h, old.id)
      const current = await h.callRpc("create", {
        ...brief, start: true,
        schedules: [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }],
      })
      await h.callTool("mission_task", task, current.sessionID)
      await h.callTool("mission_report", final, worker)
      if (removal === "archive") {
        await h.callTool("mission_report", final, current.sessionID)
        await h.callTool("codenomad_mission_tick", { missionID: current.id, scheduleID: "daily" }, current.sessionID)
        assert.deepEqual((await read(h, current.id)).nodes, [])
      } else if (removal === "delete") {
        await h.callRpc("delete", { missionID: current.id, deleteSessions: false })
      } else {
        await h.callTool("mission_task", { action: "update", key: task.key, sessionID: "ses_other" }, current.sessionID)
      }
      const next = await createMockPluginHarness({ skipStartupReconcile: true, goals: h.goals, storageData: h.storageData })
      try {
        for (const [id, session] of h.sessions) next.sessions.set(id, session)
        await assert.rejects(stop(next, old.id), conflict)
        assert.ok(!next.interruptedSessions.includes(worker))
        await assert.rejects(next.callTool("mission_report", final, worker))
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

it("retries the cancelled assignment even with an earlier blocked task in the same conversation", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    h.sessions.set(worker, { id: worker, title: "Work", projectID: m.projectID })
    await h.callTool("mission_task", { ...task, key: "blocked", status: "blocked" }, m.sessionID)
    await h.callTool("mission_task", task, m.sessionID)
    await refuseWorkerStop(h, m.id)
    const { mission } = await stop(h, m.id)
    assert.equal(mission.status, "stopped")
    assert.deepEqual(mission.nodes.map((n: { status: string }) => n.status), ["blocked", "cancelled"])
    assert.deepEqual(h.interruptedSessions, [m.sessionID, worker])
  } finally { await h.dispose() }
})

for (const failure of ["revocation", "assignment", "lost receipt"]) {
  it(`retains exactly one Stop authority after a failed handoff write: ${failure}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const old = await h.callRpc("create", brief)
      const current = await h.callRpc("create", brief)
      h.sessions.set(worker, { id: worker, title: "Work", projectID: old.projectID })
      await h.callTool("mission_task", task, old.sessionID)
      await refuseWorkerStop(h, old.id)
      const set = h.ctx.storage.set
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof set>) => {
          if (!args[0].endsWith(`/${failure === "revocation" ? old.id : current.id}`)) return set(...args)
          Object.assign(h.ctx.storage, { set })
          const error = Effect.fail(new Error("storage error"))
          return failure === "assignment" ? error : set(...args).pipe(Effect.andThen(error))
        },
      })
      const transfer = h.callTool("mission_task", task, current.sessionID)
      if (failure === "lost receipt") {
        await transfer
        await assert.rejects(stop(h, old.id), conflict)
        assert.ok(!h.interruptedSessions.includes(worker))
        await stop(h, current.id)
      } else {
        await assert.rejects(transfer, /storage error/)
        assert.deepEqual((await read(h, current.id)).nodes, [])
        await stop(h, old.id)
      }
      assert.equal(h.interruptedSessions.filter(s => s === worker).length, 1)
    } finally { await h.dispose() }
  })
}

for (const reporter of ["worker", "coordinator"]) it(`keeps delayed ${reporter} evidence without reopening or notifying after transfer`, async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const old = await h.callRpc("create", brief)
    const current = await h.callRpc("create", brief)
    await h.callTool("mission_task", task, old.sessionID)
    await h.callTool("mission_report", final, worker)
    await h.callRpc("control", { missionID: old.id, action: "pause", graceful: true })
    const before = h.prompts.length
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.text !== "resume") return
        const late = { outcome: "progress", summary: "Delayed" }
        if (reporter === "worker") await h.callTool("mission_report", late, worker)
        else await h.callTool("mission_report", { ...late, taskKey: task.key }, old.sessionID)
        await h.callTool("mission_task", task, current.sessionID)
      }))),
    })
    await h.callRpc("control", { missionID: old.id, action: "resume" })
    const saved = await read(h, old.id)
    assert.equal(saved.reports.at(-1).summary, "Delayed")
    assert.equal(saved.nodes[0].status, "completed")
    assert.equal(h.prompts.length, before)
    await h.callTool("mission_report", final, worker)
    assert.equal((await read(h, current.id)).nodes[0].status, "completed")
  } finally { await h.dispose() }
})

for (const prior of ["completed", "cancelled"]) {
  it(`routes the transfer to the live assignment rather than its ${prior} predecessor`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const old = await h.callRpc("create", brief)
      h.sessions.set(worker, { id: worker, title: "Work", projectID: old.projectID })
      await h.callTool("mission_task", { ...task, key: "old" }, old.sessionID)
      if (prior === "completed") await h.callTool("mission_report", final, worker)
      else await refuseWorkerStop(h, old.id)
      const oldView = async () => (await h.callTool("mission_read", {}, old.sessionID)).mission
      const before = await oldView()
      const current = await h.callRpc("create", brief)
      await h.callTool("mission_task", task, current.sessionID)
      assert.deepEqual(await oldView(), before)
      const afterTransfer = await read(h, old.id)
      if (prior === "completed") {
        await assert.rejects(h.callTool("mission_task", { action: "interrupt", key: "old" }, old.sessionID), /changed/)
        assert.ok(!h.interruptedSessions.includes(worker))
      }
      await h.callTool("mission_task", { action: "create", key: "next", blockedBy: [task.key] }, current.sessionID)
      const view = await h.callTool("mission_read", {}, worker)
      assert.equal(view.mission.id, current.id)
      const { report } = await h.callTool("mission_report", { ...final, summary: "Current result" }, worker)
      assert.equal(report.nodeKey, task.key)
      assert.deepEqual(await read(h, old.id), afterTransfer)
      const saved = await read(h, current.id)
      assert.deepEqual(saved.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
      assert.deepEqual(saved.reports, [report])
      assert.equal(h.prompts.at(-1)?.sessionID, current.sessionID)
      if (prior === "cancelled") {
        await assert.rejects(stop(h, old.id), conflict)
        assert.ok(!h.interruptedSessions.includes(worker))
        assert.equal((await h.callTool("mission_read", {}, worker)).mission.id, current.id)
      } else {
        await h.callTool("mission_task", { ...task, key: "returned" }, old.sessionID)
        const returned = await h.callTool("mission_report", final, worker)
        assert.equal(returned.report.nodeKey, "returned")
        assert.equal((await h.callTool("mission_read", {}, worker)).mission.id, old.id)
      }
    } finally { await h.dispose() }
  })
}

it("refuses an ambiguous task report without mutating either open assignment", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const a = await h.callRpc("create", brief)
    const b = await h.callRpc("create", brief)
    for (const m of [a, b]) await h.callTool("mission_task", task, m.sessionID)
    await assert.rejects(h.callTool("mission_report", final, worker), /ambiguous/i)
    for (const m of [a, b]) assert.deepEqual((await read(h, m.id)).reports, [])
  } finally { await h.dispose() }
})

for (const reload of [false, true]) {
  for (const prior of ["completed", "cancelled"]) {
    it(`repairs the current owner's Stop past a ${prior} assignment (reload: ${reload})`, async () => {
      let clock = 1_800_000_000_000
      const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => clock })
      try {
        // The current Mission and its task can predate the old owner's assignment.
        const current = await h.callRpc("create", brief)
        const old = await h.callRpc("create", brief)
        h.sessions.set(worker, { id: worker, title: "Work", projectID: old.projectID, time: { busy: DateTime.makeUnsafe(100) } })
        await h.callTool("mission_task", { action: "create", key: "current" }, current.sessionID)
        await h.callTool("mission_task", task, old.sessionID)
        if (prior === "completed") await h.callTool("mission_report", final, worker)
        else await refuseWorkerStop(h, old.id)
        if (reload) clock -= 10_000
        await h.callTool("mission_task", { ...task, action: "update", key: "current" }, current.sessionID)
        await refuseWorkerStop(h, current.id)
        const next = reload ? await createMockPluginHarness({ skipStartupReconcile: true, goals: h.goals, storageData: h.storageData }) : h
        try {
          if (reload) for (const [id, session] of h.sessions) next.sessions.set(id, session)
          if (prior === "cancelled") await assert.rejects(stop(next, old.id), conflict)
          assert.ok(!next.interruptedSessions.includes(worker))
          assert.equal((await stop(next, current.id)).mission.status, "stopped")
          if (prior === "cancelled") await assert.rejects(stop(next, old.id), conflict)
          assert.equal(next.interruptedSessions.filter(sid => sid === worker).length, 1)
          const late = await next.callTool("mission_report", final, worker)
          assert.equal(late.report.nodeKey, "current")
        } finally { if (next !== h) await next.dispose() }
      } finally { await h.dispose() }
    })
  }
}

for (const timing of ["first", "retry", "reload", "during clear"]) {
  it(`never interrupts a worker reassigned to another Mission (${timing})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      const other = await h.callRpc("create", brief)
      h.sessions.set(worker, { id: worker, title: "Work", projectID: m.projectID, time: { busy: DateTime.makeUnsafe(100) } })
      await h.callTool("mission_task", task, m.sessionID)
      const assign = () => h.callTool("mission_task", task, other.sessionID)
      const { command } = h.ctx.session
      if (timing === "during clear") {
        let refused = false
        Object.assign(h.ctx.session, {
          command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
            if (input.text === "clear") refused = await assign().then(() => false, () => true)
          }))),
        })
        assert.equal((await stop(h, m.id)).mission.status, "stopped")
        assert.ok(refused)
        assert.deepEqual(h.interruptedSessions, [worker, m.sessionID])
        return
      }
      if (timing !== "first") await refuseWorkerStop(h, m.id)
      await assign()
      const current = timing === "reload"
        ? await createMockPluginHarness({ skipStartupReconcile: true, goals: h.goals, storageData: h.storageData }) : h
      try {
        if (current !== h) for (const [sid, session] of h.sessions) current.sessions.set(sid, session)
        await assert.rejects(stop(current, m.id), conflict)
        assert.ok(!current.interruptedSessions.includes(worker))
        assert.equal((await read(current, other.id)).nodes[0].status, "running")
      } finally { if (current !== h) await current.dispose() }
    } finally { await h.dispose() }
  })
}

it("accepts completion of the last terminal-child assignment during the parent's goal clear", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    await h.callTool("mission_task", task, child.sessionID)
    await h.callTool("mission_report", final, child.sessionID)
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.text === "clear") await h.callTool("mission_report", final, worker)
      }))),
    })
    assert.equal((await stop(h, root.id)).mission.status, "stopped")
    assert.equal((await read(h, child.id)).nodes[0].status, "completed")
    assert.deepEqual(h.interruptedSessions, [root.sessionID])
  } finally { await h.dispose() }
})

for (const state of ["removed", "new parent", "new project", "new marker"]) {
  it(`rechecks native ownership of a pending interruption after a reload: ${state}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      const session = { id: worker, title: "Work", projectID: m.projectID, parentID: m.sessionID }
      h.sessions.set(worker, session)
      await h.callTool("mission_task", task, m.sessionID)
      await refuseWorkerStop(h, m.id)
      const next = await createMockPluginHarness({ skipStartupReconcile: true, goals: h.goals, storageData: h.storageData })
      try {
        next.sessions.set(m.sessionID, h.sessions.get(m.sessionID)!)
        if (state !== "removed") next.sessions.set(worker, {
          ...session,
          ...(state === "new parent" ? { parentID: "ses_other" } : {}),
          ...(state === "new project" ? { projectID: "prj_other" } : {}),
          ...(state === "new marker" ? { metadata: { "codenomad.mission": { missionID: "msn_other" } } } : {}),
        })
        await assert.rejects(stop(next, m.id), conflict)
        assert.deepEqual(next.interruptedSessions, [])
        next.sessions.set(worker, session)
        assert.equal((await stop(next, m.id)).mission.status, "stopped")
        assert.deepEqual(next.interruptedSessions, [worker])
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

for (const changed of ["pass", "assignment"]) {
  it(`does not deliver to a changed ${changed} while resuming a child`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      await h.callTool("mission_task", task, root.sessionID)
      await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
      const command = h.ctx.session.command
      const before = h.prompts.length
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (input.text !== "resume" || input.sessionID !== child.sessionID) return
          await h.callTool("mission_report", final, worker)
          for (const [key, value] of h.storageData) {
            if (!key.endsWith(`/${root.id}`)) continue
            const doc = structuredClone(value) as typeof root
            if (changed === "pass") doc.runs.at(-1).id = "replacement"
            else doc.nodes.find((n: { key: string }) => n.key === task.key).sessionID = "ses_other"
            doc.revision++
            h.storageData.set(key, doc)
          }
        }))),
      })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      const current = await read(h, root.id)
      assert.equal(current.reports.length, 1)
      assert.equal(current.nodes.find((n: { key: string }) => n.key === task.key).status, "running")
      assert.equal(h.prompts.length, before)
    } finally { await h.dispose() }
  })
}

for (const refused of [false, true]) {
  it(`delivers the resumed parent's reports in order even when the child is still resuming (refused: ${refused})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      await h.callTool("mission_task", task, root.sessionID)
      const { mission } = await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
      const { command, prompt } = h.ctx.session
      const before = h.prompts.length
      let nested = false
      let accepted = false
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => {
          if (input.text !== "resume" || input.sessionID !== child.sessionID) return command(input)
          return Effect.promise(async () => {
            await h.callTool("mission_report", { outcome: "progress", summary: "Step one" }, worker)
            await h.callTool("mission_report", { outcome: "progress", summary: "Coordinator" }, root.sessionID)
            accepted = true
          }).pipe(Effect.andThen(refused ? Effect.fail(new Error("child refused")) : command(input)))
        },
        prompt: (input: Parameters<typeof prompt>[0]) => prompt(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (input.sessionID !== root.sessionID || nested) return
          nested = true
          await h.callTool("mission_report", final, worker)
        }))),
      })
      const result = h.callRpc("control", { missionID: root.id, action: "resume", expectedRevision: mission.revision })
      if (refused) await assert.rejects(result, conflict)
      else assert.deepEqual((await result).mission, await read(h, root.id))
      assert.ok(accepted)
      const parent = await read(h, root.id)
      assert.equal(parent.status, "running")
      assert.equal(parent.summary, "Coordinator")
      assert.equal(parent.nodes.find((node: { key: string }) => node.key === task.key).status, "completed")
      assert.deepEqual(parent.reports.map((r: { summary: string }) => r.summary), ["Step one", "Coordinator", "Done"])
      assert.deepEqual(h.prompts.slice(before).map(p => p.text.split("\n")[2]), ["Step one", "Done"])
      assert.equal((await read(h, child.id)).status, refused ? "paused" : "running")
    } finally { await h.dispose() }
  })
}
