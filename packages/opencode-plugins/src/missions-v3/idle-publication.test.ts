import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, waitUntil, type MockHarness } from "./test-harness"

const brief = { title: "Verify", objective: "Finish the final pass" }
const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 hour" } }
const idle = (h: MockHarness, sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))

async function fixture(h: MockHarness, resume: boolean, parentID?: string) {
  const m = await h.callRpc("create", { ...brief, schedules: [daily], parentID })
  const { id: missionID, sessionID } = m
  const key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), missionID)
  h.storageData.set(key, { ...m, launchLimit: 1 })
  await h.callTool("codenomad_mission_tick", { missionID, scheduleID: daily.id }, sessionID)
  if (resume) {
    await h.callRpc("control", { missionID, action: "pause", graceful: true })
    await h.callRpc("control", { missionID, action: "resume" })
  }
  const goal = h.goals.get(sessionID)!
  const session = h.sessions.get(sessionID)!
  const busy = DateTime.makeUnsafe(goal.updatedAt + 1)
  session.time = { busy, idle: DateTime.makeUnsafe(goal.updatedAt - 1) }
  const publish = () => { session.time = { busy, idle: DateTime.makeUnsafe(goal.updatedAt + 5) } }
  const saved = () => h.storageData.get(key) as unknown as MissionDocV3
  return { key, missionID, sessionID, goal, session, publish, saved }
}

for (const resume of [false, true]) {
  for (const end of ["complete", "clear"]) {
    it(`confirms ${end} after native idle is published only on hook return (resumed: ${resume})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const { sessionID, goal, saved, publish } = await fixture(h, resume)
        const runID = saved().runs.at(-1)!.id
        h.goals.set(sessionID, end === "clear" ? null : { ...goal, status: "complete", updatedAt: goal.updatedAt + 2 })
        await idle(h, sessionID)
        assert.equal(saved().status, "running")
        publish()
        await waitUntil(() => saved().status === "completed", 600)
        assert.deepEqual([saved().runs.at(-1)?.id, saved().runs.at(-1)?.status], [runID, "completed"])
        assert.equal(h.automations.size, 0)
      } finally { await h.dispose() }
    })
  }
}

for (const variant of ["clear", "publish later", "no timestamps", "active replacement", "foreign completion"]) {
  it(`reconciles an idle overtaking a paused goal read (${variant})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { sessionID, goal, saved, publish, session } = await fixture(h, true)
      const get = h.ctx.session.get
      let nested = false
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (input.sessionID !== sessionID || nested) return
          nested = true
          h.goals.set(sessionID, variant === "active replacement" || variant === "foreign completion"
            ? { ...goal, id: "replacement" as typeof goal.id, status: variant === "active replacement" ? "active" : "complete" }
            : null)
          if (variant === "no timestamps") session.time = {}
          else if (variant !== "publish later") publish()
          await idle(h, sessionID)
          if (variant === "publish later") publish()
        }))),
      })
      await h.emitGoalChanged(sessionID, { ...goal, status: "paused", reason: "No progress", updatedAt: goal.updatedAt + 2 })
      assert.ok(nested)
      if (variant === "clear" || variant === "publish later" || variant === "no timestamps") {
        await waitUntil(() => saved().status === "completed", 600)
        assert.equal(saved().runs.at(-1)?.status, "completed")
      } else {
        assert.equal(saved().status, "running")
        assert.equal(h.goals.get(sessionID)?.id, "replacement")
      }
    } finally { await h.dispose() }
  })
}

for (const change of ["goal", "late goal", "pass", "execution", "background"]) {
  it(`rejects a delayed idle superseded by a new ${change}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { key, sessionID, goal, session, saved, publish } = await fixture(h, true)
      h.goals.set(sessionID, { ...goal, status: "complete", updatedAt: goal.updatedAt + 2 })
      await idle(h, sessionID)
      const get = h.ctx.session.get
      let reads = 0
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.sync(() => {
          if (input.sessionID !== sessionID || ++reads !== (change === "late goal" ? 2 : 1)) return
          if (change.endsWith("goal")) h.goals.set(sessionID, { ...goal, id: "replacement" as typeof goal.id })
          if (change === "pass") {
            const doc = saved()
            const runs = [...doc.runs.slice(0, -1), { ...doc.runs.at(-1), id: "replacement" }]
            h.storageData.set(key, JSON.parse(JSON.stringify({ ...doc, runs, revision: doc.revision + 1 })))
          }
        }))),
      })
      if (change === "background") await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [{}] }))
      publish()
      if (change === "execution") session.time!.busy = DateTime.makeUnsafe(goal.updatedAt + 4)
      await h.emitSessionIdle(sessionID)
      if (change !== "background") await waitUntil(() => reads > 0)
      await new Promise(resolve => setTimeout(resolve, 50))
      assert.equal(saved().status, "running")
      if (change.endsWith("goal")) {
        assert.equal(h.goals.get(sessionID)?.id, "replacement")
        h.goals.set(sessionID, null)
        await h.emitSessionIdle(sessionID)
        await new Promise(resolve => setTimeout(resolve, 150))
        assert.equal(saved().status, "running")
      }
      if (change === "background") assert.equal(reads, 0)
    } finally { await h.dispose() }
  })
}

const delay = (ms: number) => new Promise(resolve => setTimeout(resolve, ms))

for (const target of ["session", "goal"]) for (const reporter of ["child", "coordinator", "final"]) {
  it(`accepts a ${reporter} report during deferred ${target} confirmation`, async () => {
    let hook: (() => Promise<void>) | undefined
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async () => { if (target === "goal") await hook?.() } })
    try {
      const { missionID, sessionID, goal, saved, publish } = await fixture(h, false)
      const child = await h.callRpc("create", { ...brief, parentID: missionID })
      h.goals.set(sessionID, { ...goal, status: "complete", updatedAt: goal.updatedAt + 2 })
      await idle(h, sessionID)
      const get = h.ctx.session.get
      let returned: boolean | undefined, report!: Promise<unknown>
      hook = async () => {
        hook = undefined
        report = h.callTool("mission_report", {
          outcome: reporter === "child" ? "completed" : reporter === "final" ? "failed" : "progress", summary: "Reported",
        }, reporter === "child" ? child.sessionID : sessionID)
        returned = await Promise.race([report.then(() => true), delay(500).then(() => false)])
      }
      if (target === "session") Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => Effect.promise(async () => { await hook?.() }).pipe(Effect.andThen(get(input))),
      })
      publish()
      await h.emitSessionIdle(sessionID)
      await waitUntil(() => returned !== undefined)
      await report
      assert.equal(returned, true)
      await waitUntil(() => saved().status !== "running", 600)
      assert.equal(saved().runs.at(-1)?.status, reporter === "final" ? "failed" : "completed")
      if (reporter === "child") assert.equal(saved().nodes[0]?.status, "completed")
      else assert.equal(saved().reports.at(-1)?.summary, "Reported")
    } finally { await h.dispose() }
  })
}

it("discards deferred idle evidence when replaying the child notice starts a new execution", async () => {
  let hook: (() => Promise<void>) | undefined
  const h = await createMockPluginHarness({ skipStartupReconcile: true, beforeGoalRead: async () => hook?.() })
  try {
    const { missionID, sessionID, session, goal, saved, publish } = await fixture(h, false)
    const child = await h.callRpc("create", { ...brief, parentID: missionID })
    h.goals.set(sessionID, { ...goal, status: "complete", updatedAt: goal.updatedAt + 2 })
    await idle(h, sessionID)
    const prompt = h.ctx.session.prompt
    let started = false
    Object.assign(h.ctx.session, {
      prompt: (input: Parameters<typeof prompt>[0]) => prompt(input).pipe(Effect.tap(() => Effect.sync(() => {
        started = true
        session.time = { busy: DateTime.makeUnsafe(goal.updatedAt + 9) }
      }))),
    })
    hook = async () => {
      hook = undefined
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
    }
    publish()
    await h.emitSessionIdle(sessionID)
    await waitUntil(() => started, 500)
    await delay(50)
    assert.equal(saved().status, "running")
    assert.equal(saved().nodes[0]?.status, "completed")
  } finally { await h.dispose() }
})

it("retries a transient read around the last fallback, regardless of when native idle is published", async () => {
  const timings = ["before", "during session", "during goal", "during trailing read", "after"]
  await Promise.all(timings.flatMap(timing => ["goal", "session"].map(async failure => {
    let injected = false, published = false, reads = 0
    let onGoalRead: (() => Promise<void>) | undefined
    const fail = (kind: string) => {
      if (!published || injected || kind !== failure) return false
      injected = true
      return true
    }
    const h = await createMockPluginHarness({
      skipStartupReconcile: true, failGoalRead: () => fail("goal"), failSessionGet: () => fail("session"),
      beforeGoalRead: async () => onGoalRead?.(),
    })
    try {
      const { sessionID, publish, saved } = await fixture(h, false)
      const get = h.ctx.session.get
      const notify = async () => {
        publish()
        await h.emitSessionIdle(sessionID)
        published = true
      }
      h.goals.set(sessionID, null)
      await idle(h, sessionID)
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (input.sessionID !== sessionID) return
          reads++
          if (reads === 4 && timing === "during session") await notify()
          if (reads === 4 && timing === "during goal") onGoalRead = async () => { onGoalRead = undefined; await notify() }
          if (timing === "during trailing read") {
            if (reads === 4) await idle(h, sessionID)
            if (reads === 5) await notify()
          }
        }))),
      })
      if (timing === "before" || timing === "after") {
        await waitUntil(() => reads >= (timing === "before" ? 3 : 4), 2800)
        await delay(15)
        assert.equal(saved().status, "running")
        await notify()
      }
      await waitUntil(() => injected, 2800).catch(() => {
        assert.fail(`${timing} final read, ${failure} not reached: ${reads} successful session reads`)
      })
      await waitUntil(() => saved().status === "completed", 600).catch(() => {
        assert.fail(`${timing} final read, ${failure} unavailable: ${reads} successful session reads`)
      })
      assert.equal(saved().runs.at(-1)?.status, "completed")
      assert.equal(h.automations.size, 0)
    } finally { await h.dispose() }
  })))
})

it("bounds callbacks echoed by every read, then accepts a separate publication", async () => {
  let echo: (() => Promise<void>) | undefined
  const h = await createMockPluginHarness({ skipStartupReconcile: true, beforeGoalRead: async () => echo?.() })
  try {
    const { sessionID, publish, saved } = await fixture(h, false)
    h.goals.set(sessionID, null)
    await idle(h, sessionID)
    let reads = 0
    echo = async () => {
      if (++reads > 20) return
      await h.emitSessionIdle(sessionID)
      await idle(h, sessionID)
    }
    await delay(2400)
    assert.ok(reads > 0 && reads <= 10, `${reads} reentrant reads`)
    assert.equal(saved().status, "running")
    echo = undefined
    publish()
    await h.emitSessionIdle(sessionID)
    await waitUntil(() => saved().status === "completed", 600)
  } finally { await h.dispose() }
})

for (const resume of [false, true]) {
  for (const end of ["complete", "clear"]) {
    for (const evidence of ["fresh", "equal", "stale", "new dispatch", "new execution", "foreign activation"]) {
      it(`honours delayed activation before ${end} (${evidence}, resumed: ${resume})`, async () => {
        const h = await createMockPluginHarness({ skipStartupReconcile: true })
        try {
          const { key, sessionID, goal, session, saved, publish } = await fixture(h, resume)
          const active = {
            ...goal, id: evidence === "foreign activation" ? "another" as typeof goal.id : goal.id,
            updatedAt: goal.updatedAt + (evidence === "equal" ? 5 : evidence === "stale" ? 6 : 3),
          }
          const final = end === "complete" ? { ...active, status: "complete" as const, updatedAt: active.updatedAt + 1 } : null
          // Both goal events are queued in native order. Their FIFO can be
          // behind the separate hook even though the live goal is already final.
          const queued = [h.emitGoalChanged(sessionID, active), h.emitGoalChanged(sessionID, final)]
          await idle(h, sessionID)
          await Promise.all(queued)
          assert.equal(saved().goal?.activatedAt, active.updatedAt)
          assert.equal(saved().status, "running")
          if (evidence === "new dispatch") {
            const doc = saved()
            const next = { ...doc, goal: { ...doc.goal, dispatchedAt: active.updatedAt }, revision: doc.revision + 1 }
            h.storageData.set(key, JSON.parse(JSON.stringify(next)))
          }
          publish()
          if (evidence === "new execution") session.time!.busy = DateTime.makeUnsafe(active.updatedAt + 1)
          await h.emitSessionIdle(sessionID)
          if (evidence === "fresh") await waitUntil(() => saved().status === "completed", 500)
          else await delay(80)
          const expected = evidence === "fresh" ? "completed" : "running"
          assert.deepEqual([saved().status, saved().runs.at(-1)?.status], [expected, expected])
        } finally { await h.dispose() }
      })
    }
  }
}

it("confirms V2 execution outcomes after all fallback reads", async () => {
  await Promise.all((["succeeded", "failed", "interrupted"] as const).map(async outcome => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { sessionID, session, goal, publish, saved } = await fixture(h, false)
      const runID = saved().runs.at(-1)?.id
      h.goals.set(sessionID, outcome === "failed" ? null : { ...goal, status: "complete" })
      await idle(h, sessionID)
      await delay(2850)
      assert.equal(saved().status, "running")
      // The event still disqualifies success if session.get omits the outcome.
      if (outcome !== "interrupted") session.outcome = outcome
      publish()
      await h.emitSessionIdle(sessionID, outcome)
      await waitUntil(() => saved().status !== "running", 600)
      const expected = outcome === "succeeded" ? "completed" : "failed"
      assert.deepEqual([saved().status, saved().runs.at(-1)?.status, saved().runs.at(-1)?.id], [expected, expected, runID])
    } finally { await h.dispose() }
  }))
})

for (const outcome of ["failed", "interrupted"] as const) {
  it(`rechecks a paused goal on ${outcome} without a pre-idle hook`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { sessionID, goal, session, publish, saved } = await fixture(h, false)
      await h.emitGoalChanged(sessionID, { ...goal, status: "paused", reason: "Provider stopped", updatedAt: goal.updatedAt + 2 })
      assert.equal(saved().status, "running")
      session.outcome = outcome
      publish()
      await h.emitSessionIdle(sessionID, outcome)
      await waitUntil(() => saved().status === "failed", 500)
      assert.equal(saved().runs.at(-1)?.summary, "Provider stopped")
    } finally { await h.dispose() }
  })

  it(`never treats ${outcome} as success when the fallback beats the event`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { sessionID, session, publish, saved } = await fixture(h, true)
      h.goals.set(sessionID, null)
      await idle(h, sessionID)
      session.outcome = outcome
      publish()
      await waitUntil(() => saved().status !== "running", 600)
      assert.equal(saved().runs.at(-1)?.status, "failed")
    } finally { await h.dispose() }
  })
}

it("accepts a native publication after all fallback reads, including duplicates during the read", async () => {
  await Promise.all(["complete", "clear"].map(async end => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { sessionID, goal, publish, saved } = await fixture(h, true)
      h.goals.set(sessionID, end === "clear" ? null : { ...goal, status: "complete" })
      await idle(h, sessionID)
      await delay(2650)
      assert.equal(saved().status, "running")
      const get = h.ctx.session.get
      let reads = 0
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (input.sessionID !== sessionID || ++reads > 2) return
          if (reads === 2) publish()
          await Promise.all([h.emitSessionIdle(sessionID), h.emitSessionIdle(sessionID)])
        }))),
      })
      if (end === "complete") publish()
      await h.emitSessionIdle(sessionID)
      await waitUntil(() => saved().status === "completed", 600)
      assert.equal(saved().runs.at(-1)?.status, "completed")
      assert.ok(reads <= 4)
      assert.equal(h.automations.size, 0)
    } finally { await h.dispose() }
  }))
})

it("waits for the parent reservation before confirming the resumed child's last pass", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const parent = await h.callRpc("create", brief)
    const { sessionID, goal, saved, missionID } = await fixture(h, false, parent.id)
    // Resuming a sibling reserves the whole branch while this child can run.
    const sibling = await h.callRpc("create", { ...brief, parentID: parent.id })
    await h.callRpc("control", { missionID: sibling.id, action: "pause", graceful: true })
    await h.callRpc("control", { missionID, action: "pause", graceful: true })
    await h.callRpc("control", { missionID, action: "resume" })
    const runID = saved().runs.at(-1)!.id
    const command = h.ctx.session.command
    let held = false
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => input.sessionID === sibling.sessionID && input.text === "resume"
        ? Effect.promise(async () => {
          held = true
          session.time = { busy, idle: DateTime.makeUnsafe(active.updatedAt + 4) }
          await h.emitSessionIdle(sessionID)
          await delay(2300)
          assert.equal(saved().status, "running")
          assert.equal(saved().runs.at(-1)?.status, "running")
        }).pipe(Effect.andThen(command(input)))
        : command(input),
    })
    const active = h.goals.get(sessionID)!
    assert.equal(active.id, goal.id)
    const busy = DateTime.makeUnsafe(active.updatedAt + 1)
    const session = h.sessions.get(sessionID)!
    session.time = { busy }
    h.goals.set(sessionID, { ...active, status: "complete" })
    await idle(h, sessionID)
    await h.callRpc("control", { missionID: parent.id, action: "resume" })
    assert.ok(held)
    assert.equal(h.goals.get(sibling.sessionID)?.status, "active")
    await waitUntil(() => saved().status === "completed", 600)
    const { mission } = await h.callRpc("document", { missionID: parent.id })
    assert.equal(mission.nodes.find((n: { childMissionID: string }) => n.childMissionID === missionID).status, "completed")
    assert.equal(saved().runs.at(-1)?.id, runID)
    assert.equal(saved().runs.at(-1)?.status, "completed")
  } finally { await h.dispose() }
})

for (const during of ["session", "goal"]) {
  for (const publication of ["early", "late", "replacement", "no hook"]) {
    it(`handles a new hook during the previous execution's ${during} confirmation (${publication})`, async () => {
      let overlap: (() => Promise<void>) | undefined
      const h = await createMockPluginHarness({ skipStartupReconcile: true,
        beforeGoalRead: async () => { if (during === "goal") await overlap?.() },
      })
      try {
        const { sessionID, goal, publish, saved, session } = await fixture(h, true)
        const get = h.ctx.session.get
        h.goals.set(sessionID, { ...goal, status: "complete" })
        await idle(h, sessionID)
        publish()
        const busy = DateTime.makeUnsafe(goal.updatedAt + 9)
        const finish = () => { session.time = { busy, idle: DateTime.makeUnsafe(goal.updatedAt + 11) } }
        let nested = false
        overlap = async () => {
          overlap = undefined
          session.time = { ...session.time, busy }
          if (publication === "replacement") h.goals.set(sessionID, { ...goal, id: "replacement" as typeof goal.id, status: "complete" })
          if (publication !== "no hook") await idle(h, sessionID)
          if (publication !== "late") finish()
          nested = true
        }
        if (during === "session") Object.assign(h.ctx.session, {
          get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => { await overlap?.() }))),
        })
        await h.emitSessionIdle(sessionID)
        await waitUntil(() => nested, 500)
        if (publication === "late") {
          await delay(80)
          assert.equal(saved().status, "running")
          finish()
          await h.emitSessionIdle(sessionID)
        }
        if (publication === "replacement" || publication === "no hook") {
          await delay(80)
          assert.equal(saved().status, "running")
          if (publication === "replacement") assert.equal(h.goals.get(sessionID)?.id, "replacement")
        } else {
          await waitUntil(() => saved().status === "completed", 600)
          assert.equal(saved().runs.at(-1)?.status, "completed")
        }
      } finally { await h.dispose() }
    })
  }
}
