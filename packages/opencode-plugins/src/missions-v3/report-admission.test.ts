import assert from "node:assert/strict"
import { it } from "node:test"
import { Effect } from "effect"
import { MISSION_MAX_REPORTS } from "./schema"
import { createMockPluginHarness } from "./test-harness"

const brief = { title: "Check", objective: "Verify" }
const final = { outcome: "completed", summary: "Done" }
const worker = "ses_worker"

for (const count of [2, MISSION_MAX_REPORTS, MISSION_MAX_REPORTS + 1]) {
  it(`orders a reentrant completion after all ${count} acknowledged reports during recovery`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      for (const key of ["a", "b"]) {
        await h.callTool("mission_task", { action: "create", key, status: "running", sessionID: `ses_${key}` }, m.sessionID)
      }
      const { mission } = await h.callTool("mission_task", { action: "create", key: "next", blockedBy: ["b"] }, m.sessionID)
      const submit = async () => {
        for (let i = 0; i < count; i++) {
          await h.callTool("mission_report", { outcome: "progress", summary: `Step ${i}` }, i === 1 ? "ses_b" : "ses_a")
        }
      }
      const prompt = h.ctx.session.prompt
      let nested = false
      Object.assign(h.ctx.session, {
        command: () => Effect.promise(submit).pipe(Effect.andThen(Effect.fail(new Error("clear refused")))),
        prompt: (input: Parameters<typeof prompt>[0]) => prompt(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (nested) return
          nested = true
          await h.callTool("mission_report", final, "ses_b")
        }))),
      })
      await assert.rejects(h.callRpc("control", { missionID: m.id, action: "stop", expectedRevision: mission.revision }),
        { data: { code: "conflict" } })
      const { mission: current } = await h.callRpc("get", { missionID: m.id })
      assert.equal(current.reports.at(-1).summary, "Done")
      assert.deepEqual(current.nodes.map((n: { status: string }) => n.status), ["running", "completed", "ready"])
      assert.deepEqual(h.prompts.slice(1).map(p => p.text.split("\n")[2]),
        [...Array.from({ length: count }, (_, i) => `Step ${i}`), "Done"])
    } finally { await h.dispose() }
  })
}

for (const outcome of ["refused", "already cleared", "replaced", "refused twice", "lost repair reply"]) {
  it(`rechecks the original goal after a final report during Stop: ${outcome}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: parent.id })
      const original = h.goals.get(child.sessionID)!
      const command = h.ctx.session.command
      let attempts = 0
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => {
          if (input.sessionID !== child.sessionID || input.text !== "clear") return command(input)
          if (++attempts === 1) return Effect.promise(async () => {
            await h.callTool("mission_report", final, child.sessionID)
            if (outcome === "already cleared") h.goals.set(child.sessionID, null)
            if (outcome === "replaced") h.goals.set(child.sessionID, { ...original, id: "replacement" as typeof original.id })
          }).pipe(Effect.andThen(Effect.fail(new Error("clear refused"))))
          if (attempts === 2 && outcome === "refused twice") return Effect.fail(new Error("still refused"))
          if (attempts === 2 && outcome === "lost repair reply") {
            return command(input).pipe(
              Effect.tap(() => Effect.promise(() => h.callTool("mission_report", { ...final, summary: "Late" }, child.sessionID))),
              Effect.andThen(Effect.fail(new Error("lost reply"))),
            )
          }
          return command(input)
        },
      })
      const read = async (missionID: string) => (await h.callRpc("get", { missionID })).mission
      const stop = async () => h.callRpc("control", {
        missionID: parent.id, action: "stop", expectedRevision: (await read(parent.id)).revision,
      })
      await assert.rejects(stop(), { data: { code: "conflict" } })
      const settled = await read(child.id)
      assert.equal(settled.status, "completed")
      assert.equal(settled.summary, "Done")
      if (outcome === "lost repair reply") assert.equal(settled.reports.at(-1)?.summary, "Late")
      assert.equal((await stop()).mission.status, "stopped")
      if (outcome === "replaced") {
        assert.equal(h.goals.get(child.sessionID)?.id, "replacement")
        assert.equal(attempts, 1)
      } else {
        assert.equal(h.goals.get(child.sessionID), null)
        assert.equal(attempts, outcome === "already cleared" ? 1 : outcome === "refused twice" ? 3 : 2)
        await h.callRpc("update", { missionID: child.id, objective: "Next objective" })
        await assert.rejects(h.callRpc("control", { missionID: child.id, action: "start" }), { data: { code: "conflict" } })
        await h.callRpc("update", { missionID: child.id, parentID: null })
        await h.callRpc("control", { missionID: child.id, action: "start" })
        assert.notEqual(h.goals.get(child.sessionID)?.id, original.id)
        assert.match(h.goals.get(child.sessionID)!.objective, /Next objective/)
      }
    } finally { await h.dispose() }
  })
}

for (const count of [MISSION_MAX_REPORTS, MISSION_MAX_REPORTS + 1]) {
  it(`settles only acknowledged writes after a refused Stop with ${count} reports`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      for (const key of ["first", "other", "refused"]) {
        await h.callTool("mission_task", { action: "create", key, status: "running", sessionID: `ses_${key}` }, m.sessionID)
      }
      const { mission } = await h.callTool("mission_task", { action: "create", key: "next", blockedBy: ["first"] }, m.sessionID)
      const submit = async () => {
        const set = h.ctx.storage.set
        Object.assign(h.ctx.storage, { set: () => Effect.fail(new Error("write refused")) })
        try {
          await assert.rejects(h.callTool("mission_report", final, "ses_refused"), /write refused/)
        } finally { Object.assign(h.ctx.storage, { set }) }
        await h.callTool("mission_report", final, "ses_first")
        for (let i = 1; i < count; i++) {
          await h.callTool("mission_report", { outcome: "progress", summary: `Update ${i}` }, "ses_other")
        }
      }
      Object.assign(h.ctx.session, {
        command: () => Effect.promise(submit).pipe(Effect.andThen(Effect.fail(new Error("clear refused")))),
      })
      await assert.rejects(h.callRpc("control", { missionID: m.id, action: "stop", expectedRevision: mission.revision }),
        { data: { code: "conflict" } })
      const { mission: current } = await h.callRpc("get", { missionID: m.id })
      assert.equal(current.reports.length, MISSION_MAX_REPORTS)
      assert.equal(current.reports[0].summary, count === MISSION_MAX_REPORTS ? "Done" : "Update 1")
      assert.deepEqual(current.nodes.map((n: { status: string }) => n.status), ["completed", "running", "running", "ready"])
      assert.equal(h.prompts.length, count + 1)
      assert.deepEqual(h.interruptedSessions, [])
    } finally { await h.dispose() }
  })
}

it("repairs an uncleared goal before a new launch, even when cleanup calls the coordinator back", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    const old = h.goals.get(m.sessionID)!
    const command = h.ctx.session.command
    let attempts = 0
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => {
        if (input.text !== "clear") return command(input)
        if (++attempts === 1) return Effect.promise(() => h.callTool("mission_report", final, m.sessionID))
          .pipe(Effect.andThen(Effect.fail(new Error("refused"))))
        if (attempts <= 3) return Effect.fail(new Error("still refused"))
        return command(input).pipe(Effect.tap(() => Effect.promise(() =>
          h.callTool("mission_report", { ...final, summary: "Old pass" }, m.sessionID))))
      },
    })
    const start = () => h.callRpc("control", { missionID: m.id, action: "start" })
    await assert.rejects(h.callRpc("control", { missionID: m.id, action: "stop" }), { data: { code: "conflict" } })
    await h.callRpc("update", { missionID: m.id, objective: "Next objective" })
    await assert.rejects(start(), { data: { code: "conflict" } })
    assert.equal(h.prompts.length, 1)
    const { mission } = await start()
    assert.equal(mission.status, "running")
    assert.equal(mission.runs.length, 2)
    assert.equal(mission.reports.at(-1)?.summary, "Old pass")
    assert.notEqual(h.goals.get(m.sessionID)?.id, old.id)
    assert.match(h.goals.get(m.sessionID)!.objective, /Next objective/)
  } finally { await h.dispose() }
})

it("settles the child and wakes its parent once when the parent refuses Stop before the child is visited", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const command = h.ctx.session.command
    const before = h.prompts.length
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => input.sessionID === root.sessionID
        ? Effect.promise(() => h.callTool("mission_report", final, child.sessionID))
          .pipe(Effect.andThen(Effect.fail(new Error("refused"))))
        : command(input),
    })
    await assert.rejects(h.callRpc("control", { missionID: root.id, action: "stop" }), { data: { code: "conflict" } })
    const { mission } = await h.callRpc("get", { missionID: root.id })
    assert.equal(mission.status, "running")
    assert.equal(mission.nodes[0].status, "completed")
    assert.equal(h.goals.get(child.sessionID), null)
    assert.deepEqual(h.prompts.slice(before).map(p => p.sessionID), [root.sessionID])
    assert.deepEqual(h.interruptedSessions, [])
  } finally { await h.dispose() }
})

for (const reporter of ["worker", "coordinator"]) {
  it(`acknowledges the ${reporter} report exactly once when Stop wins during lock acquisition`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      const read = async () => (await h.callRpc("get", { missionID: m.id })).mission
      if (reporter === "worker") {
        await h.callTool("mission_task", { action: "create", key: "work", status: "running", sessionID: worker }, m.sessionID)
      }
      const stop = (expectedRevision?: number) => h.callRpc("control", { missionID: m.id, action: "stop", expectedRevision })
      const submit = (id: string) => h.callTool("mission_report", final, id)
      const report = reporter === "worker" ? (await Promise.all([submit(worker), stop()]))[0]
        : (await Promise.all([stop(m.revision), submit(m.sessionID)]))[1]
      const saved = await read()
      assert.deepEqual(saved.reports, [report.report])
      assert.equal(saved.status, "stopped")
      assert.equal(saved.runs.at(-1)?.status, "stopped")
    } finally { await h.dispose() }
  })

  for (const failure of ["clear", "child read"]) {
    it(`settles the ${reporter} report when Stop fails at ${failure}`, async () => {
      let duringRead: ((id: string) => Promise<void>) | undefined
      let refused: string | undefined
      const h = await createMockPluginHarness({
        skipStartupReconcile: true,
        beforeGoalRead: async id => { await duringRead?.(id) },
        failGoalRead: id => id === refused,
      })
      try {
        const root = await h.callRpc("create", brief)
        const child = await h.callRpc("create", { ...brief, parentID: root.id })
        const read = async (missionID: string) => (await h.callRpc("get", { missionID })).mission
        if (reporter === "worker") {
          await h.callTool("mission_task", { action: "create", key: "work", status: "running", sessionID: worker }, child.sessionID)
          await h.callTool("mission_task", { action: "create", key: "next", blockedBy: ["work"] }, child.sessionID)
        }
        const submit = async () => {
          await h.callTool("mission_report", final, reporter === "worker" ? worker : child.sessionID)
        }
        const target = failure === "clear" ? child.id : root.id
        let attempts = 0
        if (failure === "clear") {
          const command = h.ctx.session.command
          Object.assign(h.ctx.session, {
            command: (input: Parameters<typeof command>[0]) => input.text === "clear" && ++attempts === 1
              ? Effect.promise(submit).pipe(Effect.andThen(Effect.fail(new Error("refused"))))
              : command(input),
          })
        } else {
          refused = child.sessionID
          duringRead = async id => {
            if (id !== refused) return
            duringRead = undefined
            await submit()
          }
        }
        const before = h.prompts.length
        await assert.rejects(h.callRpc("control", { missionID: target, action: "stop", expectedRevision: (await read(target)).revision }),
          { data: { code: "conflict" } })
        const current = await read(child.id)
        assert.equal(attempts, failure === "clear" ? (reporter === "coordinator" ? 2 : 1) : 0)
        assert.equal(current.reports.length, 1)
        assert.equal(current.reports[0].summary, "Done")
        assert.ok(!h.interruptedSessions.includes(child.sessionID))
        if (reporter === "worker") {
          assert.deepEqual(current.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
          assert.equal(current.status, "running")
          assert.equal((await read(root.id)).status, failure === "clear" ? "running" : "paused")
          assert.deepEqual(h.prompts.slice(before).map(p => p.sessionID), failure === "clear" ? [child.sessionID] : [])
        } else {
          if (failure === "clear") assert.equal(h.goals.get(child.sessionID), null)
          assert.equal(current.status, "completed")
          assert.equal(current.runs.at(-1).status, "completed")
          assert.equal((await read(root.id)).nodes[0].status, "completed")
          assert.deepEqual(h.prompts.slice(before).map(p => p.sessionID), failure === "clear" ? [root.sessionID] : [])
        }
      } finally { await h.dispose() }
    })
  }
}
