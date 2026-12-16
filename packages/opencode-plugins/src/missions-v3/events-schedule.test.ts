import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { DateTime, Effect, type Schema } from "effect"
import { MISSION_MAX_REPORTS, missionDocKey, projectTokenFor, type MissionDocV3, type MissionScheduleV3 } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const watch = (ref: string): MissionScheduleV3 => ({
  id: "sch_watch", name: "Watch", kind: "mission", enabled: true,
  trigger: { type: "every", every: "15 minutes" },
  conditions: [{ kind: "branch-commits", ref }],
})

const daily: MissionScheduleV3 = {
  id: "sch_daily", name: "Daily", enabled: true, kind: "mission",
  trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" },
}

async function scheduled(h: MockHarness, schedule: MissionScheduleV3, parentID?: string) {
  const m: MissionDocV3 = await h.callRpc("create", { title: "Test", objective: "Check", schedules: [schedule], ...(parentID ? { parentID } : {}) })
  const missionID = m.id
  return {
    sessionID: m.sessionID!,
    get: async (): Promise<MissionDocV3> => (await h.callRpc("get", { missionID })).mission,
    tick: () => h.callTool("codenomad_mission_tick", { missionID, scheduleID: schedule.id }, m.sessionID!),
    control: (action: string) => h.callRpc("control", { missionID, action }),
    replace: (replacement: MissionScheduleV3) => h.callRpc("update", { missionID, schedules: [replacement] }),
    finish: () => h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID!),
  }
}

function barrier() {
  let release!: () => void
  const wait = new Promise<void>(resolve => { release = resolve })
  return { wait, release }
}

function seed(h: MockHarness, doc: MissionDocV3, fields: Partial<MissionDocV3>) {
  const key = missionDocKey(projectTokenFor(doc.projectID, doc.projectCanonical), doc.id)
  h.storageData.set(key, { ...doc, ...fields } as Schema.Json)
}

describe("scheduled pass history", () => {
  for (const [mode, after] of [
    ["worker", false], ["coordinator", false], ["cancel", false], ["active", false], ["history", false],
    ["worker", true], ["coordinator", true], ["cancel", true], ["active", true], ["retained", true], ["split", true],
  ] as const) {
    it(`promotes a reserved predecessor only after its gate clears (${mode}, ${after ? "after" : "before"} archive)`, async () => {
      let h = await createMockPluginHarness({ skipStartupReconcile: true })
      const reload = async () => {
        await h.dispose()
        h = await createMockPluginHarness({ storageData: h.storageData, sessions: h.sessions, goals: h.goals, skipStartupReconcile: true })
      }
      try {
        const m = await scheduled(h, daily)
        const worker = "ses_worker"
        const task = (action: string, key: string, fields = {}) => h.callTool("mission_task", { action, key, ...fields }, m.sessionID)
        const report = (fields = {}, caller = worker) => h.callTool("mission_report", { outcome: "completed", summary: "Done", ...fields }, caller)
        await m.tick()
        for (const key of ["first", "last"]) {
          await task("create", key, { sessionID: worker, status: "running" })
          assert.equal((await report({ summary: key })).report.nodeKey, key)
        }
        await m.finish()
        const requeue = async () => {
          await task("create", "gate")
          const assign = after && mode !== "retained" && mode !== "split"
          await task("update", "first", { status: "pending", blockedBy: ["gate"], ...(assign ? { sessionID: worker } : {}) })
          if (mode === "split") await task("update", "first", { sessionID: worker })
          if (mode === "active") await task("create", "active", { sessionID: worker, status: "running" })
        }
        if (after) await task("create", "child", { blockedBy: ["first"] })
        else await requeue()
        if (mode === "history") await task("create", "child", { blockedBy: ["last"] })
        const { id: missionID } = await m.get()
        const read = async (): Promise<MissionDocV3> => (await h.callRpc("get", { missionID })).mission
        if (mode === "coordinator") await m.control("start")
        else await m.tick()
        if (after) {
          await assert.rejects(report())
          await requeue()
        }
        await reload()
        const waiting = await read()
        assert.equal(waiting.nodes[0]?.status, "pending")
        assert.equal(waiting.nodes.some(n => n.key === "last"), mode === "history")
        await assert.rejects(report({ taskKey: "first" }))
        if (mode !== "active" && mode !== "history") {
          await assert.rejects(report())
          await assert.rejects(report({ taskKey: "first" }, m.sessionID))
        }
        assert.deepEqual(await read(), waiting)
        assert.equal(h.prompts.length, 0)
        if (mode === "cancel") await task("update", "first", { status: "cancelled" })
        await report({ taskKey: "gate" }, m.sessionID)
        await reload()
        if (mode === "cancel" || mode === "retained") {
          await assert.rejects(report())
          assert.equal((await read()).nodes[0]?.summary, "first")
          return
        }
        assert.equal((await read()).nodes[0]?.status, "ready")
        const result = mode === "coordinator" ? await report({ taskKey: "first" }, m.sessionID) : await report()
        const target = mode === "active" ? "active" : "first"
        assert.deepEqual([result.report.nodeKey, result.report.late], [target, false])
        assert.deepEqual(h.prompts.map(p => p.sessionID), mode === "coordinator" ? [] : [m.sessionID])
        assert.equal((await read()).nodes.find(n => n.key === target)?.summary, "Done")
      } finally { await h.dispose() }
    })
  }

  for (const keep of ["first", "last", "both", "active"]) {
    it(`dependency archive keeps only the last legitimate worker route (${keep})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const m = await scheduled(h, daily)
        const worker = "ses_worker"
        const task = (key: string, fields: Record<string, unknown>) =>
          h.callTool("mission_task", { action: "create", key, ...fields }, m.sessionID)
        await m.tick()
        for (const key of ["first", "last"]) {
          await task(key, { status: "running", sessionID: worker })
          await h.callTool("mission_report", { outcome: "completed", summary: key }, worker)
        }
        await m.finish()
        await task("child", { blockedBy: keep === "both" ? ["first", "last"] : [keep === "active" ? "first" : keep] })
        if (keep === "active") await task("current", { status: "running", sessionID: worker })
        await m.tick()
        const before = await m.get()
        const sent = h.prompts.length
        const input = { outcome: "failed", summary: "Retry" }
        if (keep === "first") {
          assert.equal(before.nodes[0]?.summary, "first")
          await assert.rejects(h.callTool("mission_report", input, worker))
          await assert.rejects(h.callTool("mission_report", { ...input, taskKey: "first" }, worker))
          assert.deepEqual(await m.get(), before)
          assert.equal(h.prompts.length, sent)
        } else {
          const { report } = await h.callTool("mission_report", input, worker)
          assert.equal(report.nodeKey, keep === "active" ? "current" : "last")
        }
      } finally { await h.dispose() }
    })
  }

  it("keeps a prepared plan intact on the first launch", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await scheduled(h, daily)
      await h.callTool("mission_task", { action: "create", key: "prepared", status: "cancelled", summary: "Keep" }, m.sessionID)
      const before = await m.get()
      await m.tick()
      const current = await m.get()
      assert.deepEqual(current.nodes, before.nodes)
      assert.deepEqual(current.reports, before.reports)
    } finally { await h.dispose() }
  })

  for (const [start, legacy] of [["tick", false], ["manual", false], ["tick", true], ["manual", true]] as const) {
    it(`archives the direct result and late evidence across ${start} (legacy: ${legacy})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const m = await scheduled(h, daily)
        const task = (action: string, patch: Record<string, unknown> = {}) =>
          h.callTool("mission_task", { action, key: "scan", ...patch }, m.sessionID)
        await m.tick()
        await task("create", { status: "failed", summary: "Before" })
        await task("update", { status: "cancelled" })
        await h.callTool("mission_report", { taskKey: "scan", outcome: "completed", summary: "Late" }, m.sessionID)
        const before = await m.get()
        const node = before.nodes[0]!
        assert.equal(node.summary, "Before")
        assert.ok(before.reports[0]!.createdAt > node.updatedAt)
        if (legacy) {
          const { late, ...report } = before.reports[0]!
          assert.equal(late, true)
          seed(h, before, { reports: [report] })
          if (start === "tick") {
            await task("update", { title: "Renamed" })
            const edited = await m.get()
            assert.ok(edited.nodes[0]!.updatedAt > report.createdAt)
            assert.equal(edited.reports[0]?.late, true)
          }
        }
        await m.finish()
        if (start === "tick") await m.tick()
        else await m.control("start")
        await task("create")
        const current: MissionDocV3 = (await h.callTool("mission_read", {}, m.sessionID)).mission
        assert.equal(current.nodes[0]?.summary, undefined)
        const history = current.reports.filter(r => r.nodeKey === `${node.id}:scan`)
        assert.equal(history.length, 2)
        const direct = history.find(r => r.id === `rep-${node.id}`)
        const late = history.find(r => r.id === before.reports[0]!.id)
        assert.deepEqual([direct?.outcome, direct?.summary, !!direct?.late], ["failed", "Before", false])
        assert.deepEqual([late?.outcome, late?.summary, late?.late], ["completed", "Late", true])
      } finally { await h.dispose() }
    })
  }

  it("archives a direct result and keeps progress after pass closure as evidence only", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await scheduled(h, daily)
      await m.tick()
      await h.callTool("mission_task", { action: "create", key: "scan", status: "completed", summary: "Done directly" }, m.sessionID)
      await m.finish()
      const sent = h.prompts.length
      const { report } = await h.callTool("mission_report", { taskKey: "scan", outcome: "progress", summary: "Too late" }, m.sessionID)
      const saved = await m.get()
      assert.equal(saved.nodes[0]?.summary, "Done directly")
      assert.equal(h.prompts.length, sent)
      await m.tick()
      const history = (await m.get()).reports.filter(r => r.nodeKey === `${saved.nodes[0]!.id}:scan`)
      assert.deepEqual(history.map(r => r.summary), ["Done directly", "Too late"])
      assert.equal(report.late, true)
      assert.equal(history[1]?.late, true)
    } finally { await h.dispose() }
  })

  it("archives a direct task result once, preserving its outcome and earlier evidence across key reuse", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await scheduled(h, daily)
      const task = (action: string, key: string, patch: Record<string, unknown> = {}) =>
        h.callTool("mission_task", { action, key, ...patch }, m.sessionID)
      await m.tick()
      await task("create", "scan", { sessionID: "ses_worker" })
      await task("update", "scan", { status: "completed", summary: "Only copy of task result" })
      await task("create", "check")
      await h.callTool("mission_report", {
        taskKey: "check", outcome: "completed", summary: "Checked", evidence: ["log"],
      }, m.sessionID)
      await task("create", "retry", { status: "failed", summary: "Failed" })
      await task("update", "retry", { status: "cancelled" })
      await m.finish()
      await m.tick()
      await task("create", "scan")
      const current = await m.get()
      assert.deepEqual(current.reports.map(r => [r.outcome, r.summary]), [
        ["completed", "Only copy of task result"], ["completed", "Checked"], ["failed", "Failed"], ["completed", "Done"],
      ])
      assert.equal(current.reports[0]?.sessionID, "ses_worker")
      assert.deepEqual(current.reports[1]?.evidence, ["log"])
      assert.ok(current.reports.every(r => r.nodeKey !== "scan"))
      assert.equal(current.nodes[0]?.summary, undefined)
    } finally { await h.dispose() }
  })

  it("keeps the newest results including the final report when archiving a full plan", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await scheduled(h, daily)
      await m.tick()
      for (let i = 0; i <= MISSION_MAX_REPORTS; i++) {
        await h.callTool("mission_task", {
          action: "create", key: `scan_${i}`, status: "completed", summary: `Result ${i}`,
        }, m.sessionID)
      }
      await m.finish()
      await m.tick()
      const { reports } = await m.get()
      assert.equal(reports.length, MISSION_MAX_REPORTS)
      assert.deepEqual([reports[0]?.summary, reports.at(-2)?.summary, reports.at(-1)?.summary],
        ["Result 2", `Result ${MISSION_MAX_REPORTS}`, "Done"])
    } finally { await h.dispose() }
  })
})

describe("schedule admission during concurrent work", () => {
  for (const fault of ["lost admission acknowledgement", "refused settlement", "lost settlement acknowledgement"] as const) {
    it(`recovers a shell after a ${fault} without executing it twice`, async () => {
      let calls = 0
      const h = await createMockPluginHarness({
        skipStartupReconcile: true,
        runShell: async () => ({ exitCode: 0, output: `result ${++calls}` }),
      })
      try {
        const m = await scheduled(h, { ...daily, kind: "shell", command: "fake" })
        const doc = await m.get()
        const key = missionDocKey(projectTokenFor(doc.projectID, doc.projectCanonical), doc.id)
        const set = h.ctx.storage.set
        let injected = false
        Object.assign(h.ctx.storage, {
          set: (...args: Parameters<typeof set>) => {
            const run = (args[1] as unknown as MissionDocV3).runs?.at(-1)
            if (injected || args[0] !== key || run?.status !== (fault === "lost admission acknowledgement" ? "running" : "completed")) {
              return set(...args)
            }
            injected = true
            const failure = Effect.fail(new Error(fault))
            return fault === "refused settlement" ? failure : set(...args).pipe(Effect.andThen(failure))
          },
        })
        const first = await m.tick()
        const second = await m.tick()
        const after = await m.get()
        assert.ok(injected)
        assert.deepEqual([first.outcome, second.outcome, calls, after.status, after.launches], ["fired", "fired", 2, "idle", 2])
        assert.deepEqual(after.runs.map(r => [r.id, r.status, r.summary]), [
          [first.runID, "completed", "result 1"], [second.runID, "completed", "result 2"],
        ])
      } finally { await h.dispose() }
    })
  }

  it("settles an orphaned shell at the next tick without replaying its consumed event", async () => {
    let oid = "a".repeat(40), calls = 0
    const h = await createMockPluginHarness({
      skipStartupReconcile: true, runGit: async () => oid,
      runShell: async () => ({ exitCode: 0, output: `result ${++calls}` }),
    })
    try {
      const m = await scheduled(h, { ...watch("refs/heads/main"), kind: "shell", command: "fake" })
      assert.equal((await m.tick()).outcome, "waiting")
      const set = h.ctx.storage.set
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof set>) => calls ? Effect.fail(new Error("storage unavailable")) : set(...args),
      })
      oid = "b".repeat(40)
      await assert.rejects(m.tick(), /storage unavailable/)
      Object.assign(h.ctx.storage, { set })
      const orphan = (await m.get()).runs.at(-1)!
      const recovery = await m.tick()
      const closed = await m.get()
      assert.deepEqual([recovery.outcome, closed.status, closed.runs[0]?.id, closed.runs[0]?.status, calls],
        ["waiting", "idle", orphan.id, "failed", 1])
      oid = "c".repeat(40)
      assert.equal((await m.tick()).outcome, "fired")
      assert.deepEqual([(await m.get()).launches, calls, h.commands.length], [2, 2, 0])
    } finally { await h.dispose() }
  })

  it("settles the orphan of an exhausted rule without admitting a new shell", async () => {
    let calls = 0
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      runShell: async () => ({ exitCode: 0, output: `result ${++calls}` }),
    })
    try {
      const m = await scheduled(h, { ...daily, kind: "shell", command: "fake" })
      seed(h, await m.get(), { launchLimit: 1 })
      const set = h.ctx.storage.set
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof set>) => calls ? Effect.fail(new Error("storage unavailable")) : set(...args),
      })
      await assert.rejects(m.tick(), /storage unavailable/)
      Object.assign(h.ctx.storage, { set })
      assert.equal((await m.tick()).outcome, "skipped")
      const closed = await m.get()
      assert.deepEqual([closed.status, closed.runs[0]?.status, closed.launches, calls], ["failed", "failed", 1, 1])
    } finally { await h.dispose() }
  })

  it("cancels the pending opening prompt when idle closes its pass", async () => {
    const entered = barrier(), release = barrier()
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await scheduled(h, daily)
      const prompt = h.ctx.session.prompt
      Object.assign(h.ctx.session, {
        prompt: (...args: Parameters<typeof prompt>) => Effect.promise(() => {
          entered.release()
          return release.wait
        }).pipe(Effect.andThen(prompt(...args))),
      })
      const pending = m.tick()
      await entered.wait
      h.goals.set(m.sessionID, { ...h.goals.get(m.sessionID)!, status: "complete" })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
      release.release()
      await pending
      assert.deepEqual([(await m.get()).runs[0]?.status, h.prompts.length], ["completed", 0])
      await m.tick()
      assert.equal(h.prompts.length, 1)
    } finally { release.release(); await h.dispose() }
  })

  it("fails an undelivered shell pass when the parent write fails and admits the next tick", async () => {
    let calls = 0
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      runShell: async () => { calls++; return { exitCode: 0, output: "done" } },
    })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
      const child = await scheduled(h, { ...daily, kind: "shell", command: "fake" }, parent.id)
      const key = missionDocKey(projectTokenFor(parent.projectID, parent.projectCanonical), parent.id)
      const set = h.ctx.storage.set
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof set>) => {
          if (args[0] !== key) return set(...args)
          Object.assign(h.ctx.storage, { set })
          return Effect.fail(new Error("parent write refused"))
        },
      })
      const first = await child.tick()
      const failed = await child.get()
      assert.equal((await h.callRpc("get", { missionID: parent.id })).mission.nodes[0].status, "failed")
      const next = await child.tick()
      assert.deepEqual([failed.status, failed.runs[0]?.status, next.outcome, calls], ["idle", "failed", "fired", 1])
      assert.equal(first.outcome, "failed")
      assert.equal(failed.runs[0]?.id, first.runID)
      assert.ok(failed.runs[0]?.endedAt)
      assert.equal(failed.schedules[0]?.lastOutcome, "failed")
      assert.deepEqual((await child.get()).runs.map(run => run.status), ["failed", "completed"])
      assert.equal(h.commands.length, 0)
    } finally { await h.dispose() }
  })

  for (const bound of ["count", "deadline"] as const) {
    it(`closes a manual pass at idle after a tick exhausts the migrated ${bound}`, async () => {
      let now = 1_760_000_000_000
      const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now })
      try {
        const m = await scheduled(h, daily)
        seed(h, await m.get(), bound === "count" ? { launchLimit: 1 } : { launchEndsAt: now + 60_000 })
        await m.control("start")
        now += 60_000
        assert.equal((await m.tick()).outcome, "skipped")
        const active = await m.get()
        assert.deepEqual([active.status, active.runs[0]?.trigger, active.schedules[0]?.enabled], ["running", "manual", false])
        h.goals.set(m.sessionID, { ...h.goals.get(m.sessionID)!, status: "complete" })
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
        const doc = await m.get()
        assert.deepEqual([doc.status, doc.runs[0]?.status, doc.launches], ["completed", "completed", 1])
        assert.equal(h.automations.size, 0)
      } finally { await h.dispose() }
    })
  }

  it("exhausts the shared launch budget on admission without interrupting the last scheduled pass", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await scheduled(h, daily)
      seed(h, await m.get(), { launches: 1, launchLimit: 2 })
      assert.equal((await m.tick()).outcome, "fired")
      const running = await m.get()
      assert.equal(running.status, "running")
      assert.equal(running.runs.at(-1)?.trigger, "schedule")
      assert.equal(running.schedules[0]?.enabled, false)
      assert.equal(h.automations.size, 0)
      h.goals.set(m.sessionID, { ...h.goals.get(m.sessionID)!, status: "complete" })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
      assert.equal((await m.tick()).outcome, "skipped")
      const doc = await m.get()
      assert.deepEqual([doc.status, doc.launches, doc.runs.length], ["completed", 2, 1])
    } finally { await h.dispose() }
  })

  it("expires during observation without advancing the checkpoint or starting a shell", async () => {
    let now = 1_760_000_000_000, calls = 0
    const h = await createMockPluginHarness({
      skipStartupReconcile: true, now: () => now,
      runGit: async () => (++now).toString(16).padStart(40, "0"),
      runShell: async () => { calls++; return { exitCode: 0, output: "done" } },
    })
    try {
      const m = await scheduled(h, { ...watch("refs/heads/main"), kind: "shell", command: "fake" })
      await m.tick()
      const before = await m.get()
      seed(h, before, { launchEndsAt: now + 1 })
      assert.equal((await m.tick()).outcome, "skipped")
      const after = await m.get()
      assert.deepEqual(after.schedules[0]?.checkpoints, before.schedules[0]?.checkpoints)
      assert.deepEqual([calls, after.status, after.launches, h.automations.size], [0, "completed", 0, 0])
    } finally { await h.dispose() }
  })

  for (const kind of ["mission", "shell"] as const) {
    it(`retries a refused registration when the ${kind} pass closes`, async () => {
      const started = barrier(), resume = barrier()
      const h = await createMockPluginHarness({
        skipStartupReconcile: true,
        runShell: async () => { started.release(); await resume.wait; return { exitCode: 0, output: "done" } },
      })
      try {
        const m = await scheduled(h, { ...daily, kind, ...(kind === "shell" ? { command: "fake" } : {}) })
        const pending = m.tick()
        if (kind === "shell") await started.wait
        else await pending
        const api = h.ctx.experimental.automation, create = api.create
        Object.assign(api, { create: () => Effect.fail(new Error("refused")) })
        const before = await m.get()
        const id = before.schedules[0]!.automationID!
        await assert.rejects(m.replace({ ...daily, name: "Replacement" }))
        assert.deepEqual(await m.get(), before)
        assert.deepEqual([...h.automations.keys()], [id])
        // The native service can lose a rule independently of the refused edit.
        assert.ok(h.automations.delete(id))
        if (kind === "shell") {
          Object.assign(api, { create })
          resume.release()
          await pending
        } else {
          h.goals.set(m.sessionID, { ...h.goals.get(m.sessionID)!, status: "complete" })
          await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
          assert.equal((await m.get()).status, "paused")
          Object.assign(api, { create })
          await m.control("resume")
        }
        const doc = await m.get()
        assert.equal(doc.status, "idle")
        assert.notEqual(doc.schedules[0]?.automationID, id)
        assert.deepEqual([...h.automations.keys()], [doc.schedules[0]?.automationID])
      } finally { resume.release(); await h.dispose() }
    })
  }

  it("keeps an event pending if a manual launch wins while the branch is being read", async () => {
    const reading = barrier(), resume = barrier()
    let oid = "a".repeat(40)
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      runGit: async () => {
        if (oid.startsWith("b")) { reading.release(); await resume.wait }
        return oid
      },
    })
    try {
      const m = await scheduled(h, watch("refs/heads/main"))
      assert.equal((await m.tick()).outcome, "waiting")
      oid = "b".repeat(40)
      const pending = m.tick()
      await reading.wait
      await m.control("start")
      resume.release()
      assert.equal((await pending).outcome, "skipped")
      const skipped = await m.get()
      assert.equal(skipped.runs.length, 1)
      assert.equal(skipped.runs[0]?.trigger, "manual")
      await m.finish()
      const retried = await m.tick()
      assert.deepEqual([skipped.schedules[0]?.checkpoints?.[0]?.fingerprint, retried.outcome], ["a".repeat(40), "fired"])
    } finally {
      resume.release()
      await h.dispose()
    }
  })

  it("does not execute a replaced shell rule or write its checkpoint to the replacement", async () => {
    const reading = barrier(), resume = barrier()
    const calls: string[] = []
    let oid = "a".repeat(40)
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      runGit: async (_dir, args) => {
        if (args.at(-1) === "refs/heads/other") return "c".repeat(40)
        if (oid.startsWith("b")) { reading.release(); await resume.wait }
        return oid
      },
      runShell: async command => { calls.push(command); return { exitCode: 0, output: "done" } },
    })
    try {
      const m = await scheduled(h, { ...watch("refs/heads/main"), kind: "shell", command: "old-command" })
      assert.equal((await m.tick()).outcome, "waiting")
      oid = "b".repeat(40)
      const pending = m.tick()
      await reading.wait
      await m.replace(watch("refs/heads/other"))
      resume.release()
      assert.equal((await pending).outcome, "skipped")
      const doc = await m.get()
      assert.deepEqual({ calls, runs: doc.runs.length, oldCheckpoint: doc.schedules[0]?.checkpoints?.some(c => c.fingerprint === oid) ?? false },
        { calls: [], runs: 0, oldCheckpoint: false })
    } finally {
      resume.release()
      await h.dispose()
    }
  })

  for (const action of ["start", "pause"] as const) {
    it(`preserves the running shell pass across a concurrent ${action}`, async () => {
      const started = barrier(), resume = barrier()
      const h = await createMockPluginHarness({
        skipStartupReconcile: true,
        runShell: async () => { started.release(); await resume.wait; return { exitCode: 0, output: "done" } },
      })
      try {
        const m = await scheduled(h, {
          id: "sch_job", name: "Job", enabled: true, kind: "shell", command: "fake-job",
          trigger: { type: "every", every: "1 hour" },
        })
        const pending = m.tick()
        await started.wait
        const running = await m.get()
        assert.equal(running.runs[0]?.shell, true)
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
        await m.control(action)
        const promptsDuringShell = h.prompts.length
        resume.release()
        const tick = await pending
        const doc = await m.get()
        assert.deepEqual([running.status, running.runs[0]?.status, running.runs[0]?.id], ["running", "running", tick.runID])
        assert.deepEqual({
          promptsDuringShell, status: doc.status,
          runs: doc.runs.map(r => [r.trigger, r.status, r.summary]),
        }, {
          promptsDuringShell: 0, status: action === "pause" ? "paused" : "idle",
          runs: [["schedule", "completed", "done"]],
        })
      } finally {
        resume.release()
        await h.dispose()
      }
    })
  }

  it("keeps a failed shell result with its pass when the rule is edited during execution", async () => {
    const started = barrier(), resume = barrier()
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      runShell: async () => { started.release(); await resume.wait; return { exitCode: 1, output: "error" } },
    })
    try {
      const m = await scheduled(h, { ...daily, kind: "shell", command: "fake-job" })
      const pending = m.tick()
      await started.wait
      await m.replace(daily)
      const replacement = (await m.get()).schedules[0]
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
      resume.release()
      const tick = await pending
      const doc = await m.get()
      assert.deepEqual(doc.schedules[0], replacement)
      assert.deepEqual([tick.outcome, doc.status, doc.runs[0]?.status, doc.runs[0]?.summary], ["failed", "idle", "failed", "error"])
    } finally {
      resume.release()
      await h.dispose()
    }
  })

  it("protects the same queued goal during the idle hook and the next tick", async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, deferGoalCommand: true, now: () => now })
    try {
      const m = await scheduled(h, daily)
      assert.equal((await m.tick()).outcome, "fired")
      now += 5_000
      h.sessions.get(m.sessionID)!.time = { idle: DateTime.makeUnsafe(now) }
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
      assert.equal((await m.get()).status, "running")
      const next = await m.tick()
      assert.deepEqual([next.outcome, h.prompts.length, (await m.get()).runs.map(r => r.status)], ["skipped", 1, ["running"]])
      now += 25_000
      assert.equal((await m.tick()).outcome, "fired")
      assert.deepEqual((await m.get()).runs.map(r => r.status), ["completed", "running"])
    } finally {
      await h.dispose()
    }
  })

  it("shows a scheduled child running in the parent plan on the next launch", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Follow" })
      const child = await scheduled(h, daily, parent.id)
      const linkStatus = async () => (await h.callRpc("get", { missionID: parent.id })).mission.nodes[0].status
      assert.equal((await child.tick()).outcome, "fired")
      await child.finish()
      assert.equal(await linkStatus(), "completed")
      assert.equal((await child.tick()).outcome, "fired")
      assert.equal((await child.get()).status, "running")
      assert.equal(await linkStatus(), "running")
    } finally {
      await h.dispose()
    }
  })
})
