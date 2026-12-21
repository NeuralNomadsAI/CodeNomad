import assert from "node:assert/strict"
import { it } from "node:test"
import { Effect } from "effect"
import type { MissionReportV3 } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const brief = { title: "Check", objective: "Check the first pass" }
const final = { outcome: "completed", summary: "Coordinator done" }
const worker = { outcome: "completed", summary: "Worker done" }

async function plan(h: MockHarness) {
  const m = await h.callRpc("create", brief)
  await h.callTool("mission_task", { action: "create", key: "work", status: "running", sessionID: "ses_worker" }, m.sessionID)
  const { mission } = await h.callTool("mission_task", { action: "create", key: "next", blockedBy: ["work"] }, m.sessionID)
  return mission
}

async function refuse(h: MockHarness, missionID: string, submit: () => Promise<void>, refuseRepair = false) {
  const command = h.ctx.session.command
  let attempts = 0
  Object.assign(h.ctx.session, {
    command: (input: Parameters<typeof command>[0]) => {
      if (input.text !== "clear") return command(input)
      if (++attempts === 1) return Effect.promise(submit).pipe(Effect.andThen(Effect.fail(new Error("clear refused"))))
      return refuseRepair ? Effect.fail(new Error("cleanup refused")) : command(input)
    },
  })
  await assert.rejects(h.callRpc("control", { missionID, action: "stop" }), { data: { code: "conflict" } })
  return attempts
}

for (const workerFirst of [true, false]) {
  it(`replays concurrently recorded task and coordinator reports in store order (worker first: ${workerFirst})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await plan(h)
      const submit = () => h.callTool("mission_report", worker, "ses_worker")
      const finish = () => h.callTool("mission_report", final, m.sessionID)
      const attempts = await refuse(h, m.id, async () => {
        await Promise.all(workerFirst ? [submit(), finish()] : [finish(), submit()])
      }, true)
      const { mission } = await h.callRpc("get", { missionID: m.id })
      assert.deepEqual(mission.reports.map((r: { summary: string }) => r.summary),
        workerFirst ? [worker.summary, final.summary] : [final.summary, worker.summary])
      assert.equal(mission.status, "completed")
      assert.equal(h.goals.get(m.sessionID)?.status, "active")
      assert.deepEqual(mission.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
      assert.equal(h.prompts.length, workerFirst ? 2 : 1)
      assert.equal(attempts, 2)
    } finally { await h.dispose() }
  })
}

for (const finalFirst of [true, false]) {
  it(`classifies deferred progress by its position relative to closure (final first: ${finalFirst})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await plan(h)
      const finish = () => h.callTool("mission_report", final, m.sessionID)
      await refuse(h, m.id, async () => {
        if (finalFirst) await finish()
        await h.callTool("mission_report", { outcome: "progress", summary: "Update" }, "ses_worker")
        if (!finalFirst) await finish()
      })
      const { mission } = await h.callRpc("get", { missionID: m.id })
      assert.equal(mission.status, "completed")
      assert.equal(mission.nodes[0].summary, finalFirst ? undefined : "Update")
      assert.equal(h.prompts.length, finalFirst ? 1 : 2)
      assert.equal(mission.reports.length, 2)
      assert.equal(mission.reports[finalFirst ? 1 : 0].late, finalFirst)
    } finally { await h.dispose() }
  })
}

for (const changed of ["pass", "assignment"]) {
  it(`does not apply an old worker receipt to a replaced ${changed}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await plan(h)
      await refuse(h, m.id, async () => {
        await h.callTool("mission_report", worker, "ses_worker")
        for (const [key, value] of h.storageData) {
          if (!key.endsWith(`/${m.id}`)) continue
          const current = structuredClone(value) as typeof m
          if (changed === "pass") current.runs.at(-1).id = "replacement"
          else current.nodes[0].sessionID = "ses_replacement"
          current.revision++
          h.storageData.set(key, current)
        }
      })
      const { mission } = await h.callRpc("get", { missionID: m.id })
      assert.equal(mission.reports.length, 1)
      assert.equal(mission.reports[0].late, true)
      assert.deepEqual(mission.nodes.map((n: { status: string }) => n.status), ["running", "pending"])
      assert.equal(h.prompts.length, 1)
    } finally { await h.dispose() }
  })
}

for (const timing of ["during cleanup", "after refusal", "during successful cleanup"]) {
  it(`settles the assigned worker's completion ${timing} without reopening the pass`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await plan(h)
      const command = h.ctx.session.command
      let clears = 0
      const complete = () => h.callTool("mission_report", worker, "ses_worker")
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => {
          if (input.text !== "clear") return command(input)
          const submit = ++clears === 1 ? () => h.callTool("mission_report", final, m.sessionID) : complete
          const effect = clears === 2 && timing === "after refusal" ? Effect.void : Effect.promise(submit)
          return effect.pipe(Effect.andThen(clears === 2 && timing === "during successful cleanup"
            ? command(input) : Effect.fail(new Error("clear refused"))))
        },
      })
      await assert.rejects(h.callRpc("control", { missionID: m.id, action: "stop" }), { data: { code: "conflict" } })
      if (timing === "after refusal") await complete()
      assert.equal(clears, 2)
      const { mission } = await h.callRpc("get", { missionID: m.id })
      assert.deepEqual(mission.reports.map((r: { summary: string }) => r.summary), [final.summary, worker.summary])
      assert.deepEqual(mission.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
      assert.equal(mission.status, "completed")
      assert.equal(mission.runs.at(-1).status, "completed")
      assert.equal(h.prompts.length, 1)
    } finally { await h.dispose() }
  })
}

for (const reporter of ["worker", "coordinator"]) {
  for (const committed of [false, true]) {
    it(`verifies the initial ${reporter} write inside Stop (committed: ${committed})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const m = await plan(h)
        const set = h.ctx.storage.set
        let submission: Promise<unknown> | undefined
        let writes = 0
        await refuse(h, m.id, async () => {
          Object.assign(h.ctx.storage, {
            set: (...args: Parameters<typeof set>) => {
              if (args[0].endsWith("/_epoch")) return set(...args)
              if (++writes !== 1) return set(...args)
              return (committed ? set(...args) : Effect.void).pipe(Effect.andThen(Effect.fail(new Error("lost receipt"))))
            },
          })
          submission = reporter === "worker" ? h.callTool("mission_report", worker, "ses_worker")
            : h.callTool("mission_report", final, m.sessionID)
          await submission.catch(() => undefined)
          Object.assign(h.ctx.storage, { set })
        })
        assert.equal(writes, 1)
        if (committed) await submission
        else await assert.rejects(submission!, /lost receipt/)
        const { mission } = await h.callRpc("get", { missionID: m.id })
        assert.equal(mission.reports.length, committed ? 1 : 0)
        assert.equal(mission.status, committed && reporter === "coordinator" ? "completed" : "running")
        assert.deepEqual(mission.nodes.map((n: { status: string }) => n.status),
          committed && reporter === "worker" ? ["completed", "ready"] : ["running", "pending"])
        assert.equal(h.prompts.length, committed && reporter === "worker" ? 2 : 1)
      } finally { await h.dispose() }
    })
  }

  for (const fault of ["read", "before set", "after set"]) {
    it(`repairs a single ${fault} failure on the acknowledged ${reporter} transition`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const m = await plan(h)
        const { get, set } = h.ctx.storage
        let injected = false
        let receipt: MissionReportV3 | undefined
        const attempts = await refuse(h, m.id, async () => {
          const result = await (reporter === "worker" ? h.callTool("mission_report", worker, "ses_worker")
            : h.callTool("mission_report", final, m.sessionID))
          receipt = result.report
          assert.deepEqual((await h.callRpc("get", { missionID: m.id })).mission.reports, [receipt])
          if (reporter === "worker") assert.equal(result.report.late, true)
          Object.assign(h.ctx.storage, {
            get: (key: string) => {
              if (fault !== "read" || injected) return get(key)
              injected = true
              return Effect.fail(new Error("read failed"))
            },
            set: (...args: Parameters<typeof set>) => {
              if (fault === "read" || injected) return set(...args)
              injected = true
              return (fault === "after set" ? set(...args) : Effect.void).pipe(Effect.andThen(Effect.fail(new Error("write failed"))))
            },
          })
        })
        assert.ok(injected)
        assert.ok(receipt)
        const { mission } = await h.callRpc("get", { missionID: m.id })
        assert.deepEqual(mission.reports, [reporter === "worker" ? { ...receipt, late: false } : receipt])
        assert.equal(mission.status, reporter === "worker" ? "running" : "completed")
        if (reporter === "worker") {
          assert.deepEqual(mission.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
          assert.equal(mission.revision, m.revision + 2)
        } else {
          assert.equal(mission.runs.at(-1).status, "completed")
          assert.equal(h.goals.get(m.sessionID), null)
        }
        assert.equal(h.prompts.length, reporter === "worker" ? 2 : 1)
        assert.equal(attempts, reporter === "worker" ? 1 : 2)
      } finally { await h.dispose() }
    })
  }
}

for (const scenario of ["original", "replacement", "edited", "unavailable", "replaced after binding"]) {
  it(`reconciles an unconfirmed child goal after parent Stop refusal: ${scenario}`, async () => {
    let parentSession: string | undefined, injected: string | undefined
    let unavailable: string | undefined
    const h: MockHarness = await createMockPluginHarness({
      skipStartupReconcile: true,
      failGoalRead: id => {
        if (id === unavailable) return true
        if (!parentSession || id === parentSession || injected || !h.commands.some(c => c.sessionID === id && c.name === "goal")) return false
        injected = id
        return true
      },
    })
    try {
      const parent = await h.callRpc("create", brief)
      parentSession = parent.sessionID
      const child = await h.callRpc("create", { ...brief, parentID: parent.id })
      assert.equal(injected, child.sessionID)
      assert.ok(child.goal.armingAt && !child.goal.goalID)
      const original = h.goals.get(child.sessionID)!
      const other = { ...original, id: "replacement", objective: "A different goal" }
      if (scenario === "replacement") h.goals.set(child.sessionID, other)
      if (scenario === "edited") await h.callRpc("update", { missionID: child.id, objective: "Changed after launch" })
      if (scenario === "unavailable") unavailable = child.sessionID
      if (scenario === "replaced after binding") {
        const set = h.ctx.storage.set
        Object.assign(h.ctx.storage, {
          set: (...args: Parameters<typeof set>) => set(...args).pipe(Effect.tap(() => Effect.sync(() => {
            const doc = args[1] as typeof child
            if (doc.pendingGoalClear?.goalID === original.id) h.goals.set(child.sessionID, other)
          }))),
        })
      }
      await refuse(h, parent.id, async () => { await h.callTool("mission_report", final, child.sessionID) })
      assert.equal((await h.callRpc("get", { missionID: child.id })).mission.status, "completed")
      if (scenario === "replacement" || scenario === "replaced after binding") {
        assert.deepEqual(h.goals.get(child.sessionID), other)
      } else {
        if (unavailable) {
          await assert.rejects(h.callRpc("control", { missionID: child.id, action: "start" }), { data: { code: "conflict" } })
          unavailable = undefined
        } else {
          assert.equal(h.goals.get(child.sessionID), null)
        }
        await h.callRpc("update", { missionID: child.id, objective: "A new objective" })
        await h.callRpc("control", { missionID: child.id, action: "start" })
        assert.notEqual(h.goals.get(child.sessionID)?.id, original.id)
        assert.match(h.goals.get(child.sessionID)!.objective, /A new objective/)
      }
    } finally { await h.dispose() }
  })
}
