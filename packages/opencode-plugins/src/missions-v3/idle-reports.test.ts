import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON } from "./goal-observation"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, tickArgs, waitUntil, type MockHarness } from "./test-harness"

const brief = { title: "Check", objective: "Verify" }
const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1h" } }
const once = { ...daily, id: "once", name: "Once", trigger: { type: "at", at: "in 10 minutes" } }
const idle = (h: MockHarness, sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))

for (const identity of [true, false]) for (const change of ["complete goal", "restart pause", "finished", "replacement"]) {
  it(`consumes only the original one-shot behind a missed idle (${change}, native ID: ${identity})`, async () => {
    let t = 1_760_000_000_000, reads = 0, refuse = false
    const now = () => ++t
    const h = await createMockPluginHarness({ now, skipStartupReconcile: true,
      beforeGoalRead: async () => { reads++ }, failGoalCommand: () => refuse })
    let entered = false, release!: () => void
    const hold = new Promise<void>(resolve => { release = resolve })
    try {
      const m = await h.callRpc("create", { ...brief, start: true, schedules: [once, daily] })
      const sid = m.sessionID, missionID = m.id
      const doc = async () => (await h.callRpc("document", { missionID })).mission
      const tick = (id: string) => h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, identity ? id : undefined)
      const complete = () => {
        h.goals.set(sid, { ...h.goals.get(sid)!, status: "complete", updatedAt: now() })
        h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
      }
      const finish = () => h.callTool("mission_report", { outcome: "failed", summary: "Second" }, sid)
      complete()
      t += 3_600_000
      const prompt = h.ctx.session.prompt
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.tap(() => Effect.promise(async () => {
          entered = true
          await hold
        }))),
      })
      const first = tick(m.schedules[1].automationID)
      const queued = tick(m.schedules[0].automationID)
      await waitUntil(() => entered)
      if (change === "complete goal") complete()
      if (change === "restart pause") {
        refuse = true
        await h.emitGoalChanged(sid, { ...h.goals.get(sid)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
        refuse = false
      }
      if (change === "finished") await finish()
      if (change === "replacement") await h.callRpc("update", {
        missionID, schedules: [{ ...once, trigger: { type: "at", at: "in 2 minutes" } }, daily],
      })
      const before = await doc()
      assert.equal(before.runs.length, 2)
      if (change === "restart pause") assert.equal(before.goal.status, "paused")
      const samples = reads
      release()
      assert.equal((await first).outcome, "fired")
      assert.equal((await queued).outcome, "skipped")
      const after = await doc()
      assert.equal(reads, samples)
      assert.deepEqual(after.runs, before.runs)
      assert.deepEqual(after.goal, before.goal)
      assert.deepEqual(after.schedules[1], before.schedules[1])
      assert.equal(h.prompts.length, 2)
      if (change === "replacement") {
        assert.deepEqual(after, before)
        await finish()
        t += 121_000
        assert.equal((await tick(after.schedules[0].automationID)).outcome, "fired")
        return
      }
      assert.equal(after.schedules[0].lastOutcome, "skipped")
      assert.ok(after.schedules[0].lastTickAt)
      if (change !== "finished") await finish()
      for (const action of ["pause", "resume"]) await h.callRpc("control", { missionID, action, graceful: true })
      assert.equal(h.automations.size, 1)
      assert.equal((await doc()).runs.length, 2)
    } finally { release(); await h.dispose() }
  })
}

it("keeps a manual finish and the previous checkpoint when a one-shot condition returns late", async () => {
  let t = 1_760_000_000_000, entered = false, release!: () => void
  const hold = new Promise<void>(resolve => { release = resolve })
  const h = await createMockPluginHarness({ now: () => ++t, skipStartupReconcile: true,
    runGit: async () => { entered = true; await hold; return "a".repeat(40) } })
  try {
    const watch = { ...once, conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] }
    const m = await h.callRpc("create", { ...brief, schedules: [watch, daily] })
    const id = m.schedules[0].automationID
    t += 601_000
    const pending = h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID, id)
    await waitUntil(() => entered)
    await h.callRpc("control", { missionID: m.id, action: "start" })
    await h.callTool("mission_report", { outcome: "failed", summary: "Manual" }, m.sessionID)
    release()
    assert.equal((await pending).outcome, "skipped")
    const saved = (await h.callRpc("document", { missionID: m.id })).mission
    assert.equal(saved.schedules[0].checkpoints, undefined)
    assert.ok(saved.schedules[0].lastTickAt)
    assert.equal(saved.runs.length, 1)
    assert.equal(saved.runs[0].status, "failed")
    assert.equal(h.prompts.length, 1)
  } finally { release(); await h.dispose() }
})

for (const identity of [true, false]) for (const stage of ["tick", "startup", "manual start", "cleanup pending", "budget expiry"]) {
  it(`consumes a due one-shot overlapping a final report during ${stage} (native ID: ${identity})`, async () => {
    let t = 1_760_000_000_000
    const now = () => ++t
    let target = "", entered = false, release!: () => void, received = false
    const hold = new Promise<void>(resolve => { release = resolve })
    const beforeGoalRead = async (id: string) => {
      if (id !== target || entered) return
      entered = true
      await hold
    }
    const a = await createMockPluginHarness({ now, skipStartupReconcile: true, beforeGoalRead,
      failGoalCommand: () => stage === "cleanup pending" && entered })
    let b: MockHarness | undefined
    try {
      const m = await a.callRpc("create", { ...brief, start: true, schedules: [once, daily] })
      const sid = m.sessionID, id = m.schedules[0].automationID
      const args = tickArgs(a, id)
      const doc = async () => (await a.callRpc("document", { missionID: m.id })).mission
      const tick = () => a.callTool("codenomad_mission_tick", args, sid, identity ? id : undefined)
      if (stage === "budget expiry") {
        const key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
        a.storageData.set(key, { ...m, launchEndsAt: t + 600_000 })
      }
      const initial = await doc()
      assert.equal((await tick()).reason, "not-due")
      t += 601_000
      assert.equal((await a.callTool("codenomad_mission_tick", args, sid, "aut_obsolete")).reason, "unverified-cadence")
      assert.deepEqual(await doc(), initial)
      target = sid
      if (stage === "startup" || stage === "manual start") {
        b = await createMockPluginHarness({ now, beforeGoalRead, goals: a.goals, storageData: a.storageData })
        for (const [k, info] of a.sessions) b.sessions.set(k, info)
        Object.assign(b.ctx.experimental, { automation: a.ctx.experimental.automation })
        await waitUntil(() => entered)
      }
      const manual = stage === "manual start" && a.callRpc("control", { missionID: m.id, action: "start" })
      if (manual) await setImmediate()
      const get = a.ctx.storage.get
      Object.assign(a.ctx.storage, {
        get: (k: string) => get(k).pipe(Effect.tap(() => Effect.sync(() => { if (k.endsWith(`/${m.id}`)) received = true }))),
      })
      a.automations.delete(id)
      const pending = tick()
      await waitUntil(() => received && entered)
      const ack = await a.callTool("mission_report", { outcome: "failed", summary: "Explicit" }, sid)
      assert.equal((await doc()).reports.at(-1).id, ack.report.id)
      release()
      const result = await pending
      if (manual) await manual
      assert.equal(result.outcome, "skipped")
      const saved = await doc()
      assert.equal(saved.schedules[0].lastOutcome, "skipped")
      assert.ok(saved.schedules[0].lastTickAt)
      assert.equal(saved.runs[0].status, "failed")
      assert.equal(saved.summary, "Explicit")
      assert.equal(saved.reports.at(-1).id, ack.report.id)
      if (stage === "budget expiry") {
        assert.equal(saved.status, "failed")
        assert.equal(a.automations.size, 0)
        return
      }
      if (!manual) assert.equal(result.reason, "already-running")
      assert.equal((await tick()).reason, "already-consumed")
      assert.deepEqual(await doc(), saved)
      if (manual) {
        assert.equal(saved.runs[1].status, "running")
        await a.callTool("mission_report", { outcome: "completed", summary: "Second" }, sid)
      }
      if (stage === "cleanup pending") {
        assert.ok(saved.pendingGoalClear)
        return
      }
      for (const action of ["pause", "resume"]) {
        await a.callRpc("control", { missionID: m.id, action, graceful: true, expectedRevision: (await doc()).revision })
      }
      assert.equal(a.automations.size, 1)
      assert.equal((await doc()).runs.length, manual ? 2 : 1)
      assert.equal(a.prompts.length, manual ? 2 : 1)
      const later = (await doc()).schedules[1].automationID
      t += 3_600_000
      assert.equal((await a.callTool("codenomad_mission_tick", tickArgs(a, later), sid, later)).outcome, "fired")
    } finally { release(); await b?.dispose(); await a.dispose() }
  })
}

it("leaves a replacement one-shot available when the old action arrives after its deadline", async () => {
  let t = 1_760_000_000_000
  const h = await createMockPluginHarness({ now: () => ++t, skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", { ...brief, start: true, schedules: [once] })
    const old = m.schedules[0].automationID
    const args = tickArgs(h, old)
    const doc = async () => (await h.callRpc("document", { missionID: m.id })).mission
    await h.callRpc("update", { missionID: m.id, schedules: [{ ...once, trigger: { type: "at", at: "in 5 minutes" } }] })
    t += 601_000
    const before = await doc()
    for (const origin of [old, undefined]) {
      assert.equal((await h.callTool("codenomad_mission_tick", args, m.sessionID, origin)).outcome, "skipped")
      assert.deepEqual(await doc(), before)
    }
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID)
    const current = before.schedules[0].automationID
    assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, current), m.sessionID)).outcome, "fired")
  } finally { await h.dispose() }
})

for (const identity of [true, false]) for (const outcome of ["completed", "failed", "progress", "implicit"]) {
  it(`checks the pass seen before a tick waited behind startup (${outcome}, native ID: ${identity})`, async () => {
    let t = 1_760_000_000_000
    const now = () => ++t
    const a = await createMockPluginHarness({ now, skipStartupReconcile: true })
    let b: MockHarness | undefined, release!: () => void, entered = false, received = false
    const hold = new Promise<void>(resolve => { release = resolve })
    try {
      const m = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
      const sid = m.sessionID, id = m.schedules[0].automationID
      const args = tickArgs(a, id)
      const key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
      const goal = a.goals.get(sid)!
      const implicit = outcome === "implicit" || outcome === "progress"
      if (implicit) a.goals.set(sid, { ...goal, status: "complete", updatedAt: now() })
      a.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()) }
      b = await createMockPluginHarness({
        now, goals: a.goals, storageData: a.storageData,
        beforeGoalRead: async sessionID => { if (sessionID === sid) { entered = true; await hold } },
      })
      for (const [k, info] of a.sessions) b.sessions.set(k, info)
      for (const [k, rule] of a.automations) b.automations.set(k, rule)
      await waitUntil(() => entered)
      const get = a.ctx.storage.get
      Object.assign(a.ctx.storage, {
        get: (k: string) => get(k).pipe(Effect.tap(() => Effect.sync(() => { if (k === key) received = true }))),
      })
      const tick = () => a.callTool("codenomad_mission_tick", args, sid, identity ? id : undefined)
      const pending = tick()
      await waitUntil(() => received)
      if (outcome !== "implicit") await a.callTool("mission_report", { outcome, summary: "Explicit" }, sid)
      if (implicit) a.sessions.get(sid)!.time!.idle = DateTime.makeUnsafe(now())
      release()
      const result = await pending
      const saved = (await a.callRpc("document", { missionID: m.id })).mission
      assert.equal(result.outcome, implicit ? "fired" : "skipped")
      assert.deepEqual(saved.runs.map((r: { status: string }) => r.status), implicit ? ["completed", "running"] : [outcome])
      assert.equal(a.prompts.length + b.prompts.length, implicit ? 2 : 1)
      if (!implicit) assert.equal((await tick()).outcome, "fired")
    } finally { release(); await b?.dispose(); await a.dispose() }
  })
}

for (const path of ["startup", "tick", "idle"]) {
  for (const stage of ["goal", "session", "nested idle", "progress", "completed", "still busy", path === "startup" ? "second read" : "signal replay"]) {
    it(`applies the coordinator report before implicit settlement on ${path} (${stage})`, async () => {
      let t = 1_760_000_000_000
      const now = () => ++t
      let refuse = false
      const a = await createMockPluginHarness({ now, skipStartupReconcile: true, failGoalCommand: () => refuse })
      let b: MockHarness | undefined, release!: () => void
      const hold = new Promise<void>(resolve => { release = resolve })
      try {
        const doc = async (missionID: string) => (await a.callRpc("document", { missionID })).mission
        const parent = await a.callRpc("create", brief)
        refuse = stage === "goal"
        const child = await a.callRpc("create", { ...brief, parentID: parent.id, schedules: [daily], start: true })
        refuse = false
        const sid = child.sessionID
        await a.callTool("mission_task", { action: "create", key: "after", blockedBy: [(await doc(parent.id)).nodes[0].key] }, parent.sessionID)
        const goal = a.goals.get(sid)
        if (goal) a.goals.set(sid, { ...goal, status: "complete", updatedAt: now() })
        assert.ok(a.prompts.some(m => m.sessionID === sid))
        const session = a.sessions.get(sid)!
        const busy = DateTime.makeUnsafe(now())
        session.time = { busy }
        let entered = false
        const block = async () => {
          if (entered) return
          entered = true
          await hold
        }
        let reads = 0
        b = await createMockPluginHarness({
          now, storageData: a.storageData, goals: a.goals, skipStartupReconcile: path !== "startup",
          beforeGoalRead: async id => {
            if (id !== sid || stage === "session") return
            if ((stage === "signal replay" || stage === "second read") && ++reads === 1) {
              if (stage === "signal replay") await idle(b!, sid)
              return
            }
            await block()
          },
        })
        for (const [id, info] of a.sessions) b.sessions.set(id, info)
        for (const [id, rule] of a.automations) b.automations.set(id, rule)
        if (stage === "session") {
          const get = b.ctx.session.get
          Object.assign(b.ctx.session, {
            get: (i: Parameters<typeof get>[0]) => i.sessionID === sid ? Effect.promise(block).pipe(Effect.andThen(get(i))) : get(i),
          })
        }
        const id = child.schedules[0].automationID
        const tick = () => b!.callTool("codenomad_mission_tick", tickArgs(a, id), sid, id)
        const checking = path === "tick" ? tick() : path === "idle" ? idle(b, sid) : undefined
        await waitUntil(() => entered)
        const outcome = stage === "progress" || stage === "completed" ? stage : "failed"
        if (stage === "nested idle") await idle(a, sid)
        const reply = await a.callTool("mission_report", { outcome, summary: "Explicit" }, sid)
        assert.equal((await doc(child.id)).reports.at(-1).id, reply.report.id)
        if (stage !== "still busy") session.time = { busy, idle: DateTime.makeUnsafe(now()) }
        release()
        const result = await checking
        const key = missionDocKey(projectTokenFor(child.projectID, child.projectCanonical), child.id)
        if (path === "startup") await waitUntil(() => (a.storageData.get(key) as unknown as MissionDocV3).status === "idle")
        await setImmediate()
        const saved = await doc(child.id)
        const root = await doc(parent.id)
        assert.equal(saved.runs[0].status, outcome === "failed" ? "failed" : "completed")
        assert.equal(saved.summary, "Explicit")
        assert.equal(saved.coordinatorReportID, reply.report.id)
        assert.equal(saved.reports.length, 1)
        if (stage === "progress" && path === "tick") {
          assert.equal(result.outcome, "fired")
          return
        }
        assert.equal(saved.runs.length, 1)
        assert.deepEqual(b.commands, [])
        assert.deepEqual(root.nodes.map((n: { status: string }) => n.status),
          outcome === "failed" ? ["failed", "pending"] : ["completed", "ready"])
        if (path === "tick") {
          assert.equal(result.outcome, "skipped")
          assert.equal((await tick()).outcome, "fired")
        }
      } finally {
        release()
        await b?.dispose()
        await a.dispose()
      }
    })
  }
}
