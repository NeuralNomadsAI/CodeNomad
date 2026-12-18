import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, waitUntil } from "./test-harness"
import { appendCompletedShell, calendarRule, holdAccounting, setup } from "./test-autonomy"

for (const fault of ["child", "parent", "lost reply"]) {
  it(`charges both pass budgets once across a failed write (${fault})`, async () => {
    const { h, idle } = await setup()
    try {
      const input = { title: "Budget", objective: "Check", start: true, tokenBudget: 10, schedules: [calendarRule] }
      const root = await h.callRpc("create", input)
      const child = await h.callRpc("create", { ...input, parentID: root.id })
      const stored = (id: string) => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const { sessionID } = child
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      const { set } = h.ctx.storage
      let failed = false
      Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
        if (failed || !args[0].endsWith(`/${fault === "child" ? child.id : root.id}`)) return set(...args)
        failed = true
        const error = Effect.fail(new Error("charge unavailable"))
        return fault === "lost reply" ? set(...args).pipe(Effect.andThen(error)) : error
      } })
      await h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
        tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
      await waitUntil(() => failed)
      await waitUntil(() => h.automations.size === 0, 500)
      await idle(sessionID)
      for (const { id } of [root, child]) {
        const { status, autonomy } = stored(id)
        assert.deepEqual([status, autonomy.phase, autonomy.tokens, autonomy.cost], ["paused", "budget", 10, 0.1])
      }
      assert.equal(h.prompts.length, 2)
    } finally { await h.dispose() }
  })
}

for (const stage of ["report", "partial", "active", "child", "ancestor", "lost reply", "unread reply",
  "persistent", "persistent partial", "reloaded", "two peers", "next pass", "new coordinator", "later charge",
  "late report", "late partial", "manual pause", "later idle"]) {
  it(`settles only the missing budget charge after two refused writes (${stage})`, async () => {
    let time = Date.now(), writes = 0, unread = 0
    const now = () => ++time
    const { h, idle } = await setup({ now })
    const peers = [h]
    const queue = await holdAccounting(h)
    const input = { title: "Budget", objective: "Check", start: true, tokenBudget: 10, schedules: [calendarRule] }
    const ancestor = stage === "ancestor" && await h.callRpc("create", input)
    const parent = await h.callRpc("create", { ...input, parentID: ancestor ? ancestor.id : undefined })
    const late = stage === "late report" || stage === "late partial"
    const child = await h.callRpc("create", { ...input, parentID: parent.id, tokenBudget: late ? 100 : 10 })
    const target = stage === "child" ? child : parent
    const stored = (id: string) => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const state = () => stored(parent.id)
    const sent = () => peers.flatMap(p => p.prompts).filter(p => p.sessionID === parent.sessionID).length
    const partial = stage.endsWith("partial") || stage === "later charge"
    const persistent = stage.startsWith("persistent") || late ||
      ["reloaded", "two peers", "next pass", "new coordinator", "later charge", "manual pause", "later idle"].includes(stage)
    const report = !late && !["active", "child", "reloaded", "two peers", "later charge"].includes(stage)
    const { get, set } = h.ctx.storage
    let refuse = true
    try {
      await idle(parent.sessionID)
      assert.equal(state().autonomy.phase, "children")
      const { sessionID } = child
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      await queue.charge(sessionID, partial ? 2 : 8)
      await setImmediate()
      if (report) await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      assert.equal(sent(), 1)
      Object.assign(h.ctx.storage, {
        get: (...args: Parameters<typeof get>) => unread && args[0].endsWith("/" + target.id)
          ? Effect.suspend(() => { unread--; return Effect.fail(new Error("Lost readback")) }) : get(...args),
        set: (...args: Parameters<typeof set>) => {
          if (!refuse || !args[0].endsWith("/" + target.id) || !(args[1] as any).autonomy.tokens) return set(...args)
          if (!persistent && writes >= 2) return set(...args)
          writes++
          const error = Effect.fail(new Error("Charge refused"))
          if (writes === 2 && stage.endsWith("reply")) {
            if (stage === "unread reply") unread = 2
            return set(...args).pipe(Effect.andThen(error))
          }
          return error
        },
      })
      await queue.drain()
      if (persistent) {
        assert.equal(sent(), 1)
        assert.equal(state().autonomy.turns, 0)
        assert.equal(state().autonomy.tokens, 0)
        assert.ok(writes >= 2 && writes <= 3)
        if (stage === "persistent" || stage === "persistent partial") {
          const before = writes
          await idle(parent.sessionID)
          await setImmediate()
          assert.ok(writes <= before + 1)
          assert.equal(sent(), 1)
        }
        refuse = false
        if (stage === "next pass" || stage === "new coordinator") {
          if (stage === "next pass") state().runs[0].id = "run_successor"
          else state().sessionID = "ses_replacement"
          state().autonomy.phase = "working"
          delete state().autonomy.waiting
        }
        if (stage === "late report") {
          await assert.rejects(h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID), /budget exhausted/)
        } else if (stage === "late partial") {
          await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        } else if (stage === "manual pause") {
          await h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
        } else if (stage === "later idle") {
          await idle(parent.sessionID)
        } else if (stage === "later charge") {
          await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
          await queue.charge(sessionID, 4)
        } else {
          await h.dispose()
          const options = { autonomous: true, now, storageData: h.storageData, sessions: h.sessions }
          peers.push(...await Promise.all(Array.from({ length: stage === "two peers" ? 2 : 1 }, () => createMockPluginHarness(options))))
        }
      }
      if (stage === "next pass" || stage === "new coordinator") {
        await setImmediate()
        await setImmediate()
        assert.equal(state().autonomy.tokens, 0)
        assert.equal(state().status, "running")
        return
      }
      const below = partial && stage !== "later charge"
      await waitUntil(() => below ? state().autonomy.turns === 1 : state().status === "paused", 900)
      await setImmediate()
      const expected = below ? 4 : 10
      for (const m of [parent, child, ...(ancestor ? [ancestor] : [])]) {
        const doc = stored(m.id)
        assert.equal(doc.autonomy.tokens, expected)
        assert.equal(doc.autonomy.cost, stage === "later charge" ? 0.2 : 0.1)
        if (!below && (m !== child || (!report && !late))) assert.deepEqual([doc.status, doc.autonomy.phase], ["paused", "budget"])
      }
      assert.equal(state().autonomy.turns, Number(below))
      assert.equal(sent(), below ? 2 : 1)
      if (stage === "late report") assert.equal(stored(child.id).status, "paused")
      if (!below) assert.ok(!state().schedules[0].automationID)
    } finally { queue.release(); for (const peer of peers) await peer.dispose() }
  })
}

for (const exhausted of [false, true]) for (const stage of [
  "provider", "inactivity", "quota", "last quota", "user", "idle", "watched", "timer", "mixed", "parent", "peer", "persistent",
  "report", "opening", "persistent quota", "persistent user", "persistent inactivity",
]) {
  it(`preserves the unconfirmed charge before settling the pass (${stage}, exhausted: ${exhausted})`, async () => {
    let time = Date.now(), writes = 0, target = "", armed = false
    const now = () => ++time
    const persistent = stage.startsWith("persistent")
    const { h, idle } = await setup({ now, failStorageSet: key =>
      armed && key.endsWith("/" + target) && (++writes <= 3 || persistent) })
    const peers = [h]
    let release!: () => void, entered = false
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Budget", objective: "Verify",
        tokenBudget: 10, schedules: stage === "mixed"
          ? [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] : [calendarRule] })
      target = id
      const fire = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const stored = (key = id) => [...h.storageData.values()].find(d => (d as any)?.id === key) as any
      if (stage === "opening") Object.assign(h.ctx.session, {
        prompt: () => Effect.promise(async () => { entered = true; await gate }).pipe(Effect.andThen(Effect.fail(new Error("Refused")))),
      })
      const tick = fire()
      if (stage === "opening") await waitUntil(() => entered)
      else await tick
      const runID = stored().runs[0].id
      const child = stage === "parent" && await h.callRpc("create", { title: "Child", objective: "Verify", parentID: id })
      if (child) await idle(sessionID)
      if (stage === "mixed") appendCompletedShell(stored(), true, now())
      if (stage === "last quota") stored().autonomy.attempts = 3
      const session = h.sessions.get(sessionID)!
      const sid = child ? child.sessionID : sessionID
      const options = { autonomous: true, now, storageData: h.storageData, sessions: h.sessions }
      if (stage === "watched" || stage === "timer") {
        if (stage === "watched") session.time = { busy: DateTime.makeUnsafe(now()) }
        else Object.assign(stored().autonomy, { phase: "quota", attempts: 1, retryAt: now() + 180 })
        let observed = false
        const peer = await createMockPluginHarness({ ...options, failSessionGet: key => {
          if (key === sessionID) observed = true
          return false
        } })
        peers.push(peer)
        if (stage === "watched") await waitUntil(() => observed)
        await waitUntil(() => peer.automations.size === 1)
        await setImmediate()
      }
      const prompts = () => peers.flatMap(p => p.prompts).filter(p => p.sessionID === sessionID).length
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      armed = true
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1,
        tokens: { input: exhausted ? 8 : 2, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
      await waitUntil(() => writes === 3)
      await setImmediate()
      assert.equal(stored().autonomy.tokens, 0)
      if (stage === "peer") peers.push(await createMockPluginHarness({ ...options, skipStartupReconcile: true }))
      const actor = peers.at(-1)!
      if (stage === "opening") { release(); await tick }
      else if (stage === "report") {
        const report = h.callTool("mission_report", { outcome: "failed", summary: "Specific failure" }, sessionID)
        if (exhausted) await assert.rejects(report, /budget exhausted/)
        else await report
      } else if (stage.endsWith("user")) await actor.emitUserInterrupt(sessionID)
      else if (stage.endsWith("inactivity")) await actor.emitSessionEvent("session.execution.interrupted", { sessionID, reason: "inactivity" })
      else if (stage === "idle") await idle(sessionID)
      else if (stage === "watched") {
        session.time!.idle = DateTime.makeUnsafe(now())
        session.outcome = "failed"
        await actor.emitSessionIdle(sessionID)
      } else if (stage === "timer") time += 200
      else await actor.emitSessionEvent("session.execution.failed", {
        sessionID, error: { status: stage.endsWith("quota") ? 429 : 400, message: "Specific failure" },
      })
      if (persistent) {
        await waitUntil(() => writes > 3)
        await setImmediate()
        assert.ok(writes <= 5)
        assert.equal(stored().status, "running")
        assert.equal(prompts(), 1)
        armed = false
        await h.dispose()
        peers.push(await createMockPluginHarness(options))
      }
      const pause = exhausted || stage.endsWith("user")
      const continued = !exhausted && (stage === "idle" || stage === "timer")
      const failed = !pause && !continued && stage !== "quota" && stage !== "persistent quota"
      await waitUntil(() => pause ? stored().status === "paused" : continued ? stored().autonomy.turns === 1 :
        failed ? stored().status === "idle" : stored().autonomy.phase === "quota", 900)
      await setImmediate()
      const doc = stored()
      const expected = exhausted ? 10 : 4
      assert.deepEqual([doc.autonomy.tokens, doc.autonomy.cost], [expected, 0.1])
      assert.deepEqual([doc.runs[0].id, doc.runs[0].status], [runID, failed ? "failed" : "running"])
      assert.equal(doc.autonomy.turns, Number(continued))
      assert.equal(prompts(), Number(stage !== "opening") + Number(continued))
      if (pause) {
        assert.equal(doc.autonomy.phase, exhausted ? "budget" : "interrupted")
        assert.equal(doc.schedules[0].automationID, undefined)
        if (peers.length === 1) assert.equal((await fire()).outcome, "skipped")
      } else if (stage === "quota" || stage === "persistent quota") {
        assert.equal(doc.autonomy.attempts, 1)
        assert.ok(doc.autonomy.retryAt > time)
      } else if (failed && !stage.endsWith("inactivity") && !["watched", "opening"].includes(stage)) assert.equal(doc.runs[0].summary, "Specific failure")
      if (stage === "mixed") assert.equal(doc.runs[1].status, "completed")
      if (child) assert.deepEqual([stored(child.id).autonomy.tokens, stored(child.id).autonomy.cost], [expected, 0.1])
    } finally { release(); for (const peer of peers) await peer.dispose() }
  })
}

it("charges a child once against its root budget and pauses both", async () => {
  const { h, create, read } = await setup()
  try {
    const root = await h.callRpc("create", { title: "Budget", objective: "Check", tokenBudget: 100, start: true,
      schedules: [{ id: "s", enabled: true, name: "Job", kind: "mission", trigger: { type: "every", every: "1 hour" } }] })
    h.sessions.set("ses_adopted", { id: "ses_adopted", title: "Adopted", projectID: "prj_demo" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Child", objective: "Check", sessionID: "ses_adopted" })
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Worker", projectID: root.projectID, parentID: root.sessionID })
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

for (const turns of [0, 1]) for (const stage of ["same", "replacement", "failed", "interrupted", "success", "budget", "foreign", "during admission"]) {
  it(`rechecks the ordinary idle execution after accounting (${turns}, ${stage})`, async () => {
    let time = Date.now(), admitting = false
    const now = () => ++time
    const { h, idle, read } = await setup({ now, beforeGoalRead: async sid => {
      if (!admitting || sid !== sessionID) return
      admitting = false
      await queue.charge(sessionID)
      await setImmediate()
    } })
    const queue = await holdAccounting(h)
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify",
      schedules: [calendarRule], tokenBudget: stage === "budget" ? 10 : 100 })
    try {
      const { runID } = await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const session = h.sessions.get(sessionID)!
      session.time = { busy: DateTime.makeUnsafe(now()) }
      if (turns) await idle(sessionID)
      const sends = () => h.prompts.filter(p => p.sessionID === sessionID).length
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      admitting = stage === "during admission"
      if (!admitting) await queue.charge(sessionID)
      await setImmediate()
      await idle(sessionID)
      assert.equal(sends(), turns + 1)
      if (stage === "replacement" || stage === "during admission") session.time = { busy: DateTime.makeUnsafe(now()) }
      if (stage === "foreign") session.metadata = { "codenomad.mission": { missionID: "msn_other" } }
      if (stage === "failed" || stage === "interrupted" || stage === "success") {
        session.time.idle = DateTime.makeUnsafe(now())
        session.outcome = stage === "success" ? "succeeded" : stage
      }
      await queue.drain()
      const doc = await read(id)
      const extra = Number(stage === "same" || stage === "success")
      assert.equal(doc.autonomy.tokens, 10)
      assert.equal(sends(), turns + 1 + extra)
      assert.equal(doc.autonomy.turns, turns + extra)
      assert.equal(doc.status, stage === "failed" ? "idle" : stage === "interrupted" || stage === "budget" ? "paused" : "running")
      assert.deepEqual(doc.runs.map((r: any) => [r.id, r.status]), [[runID, stage === "failed" ? "failed" : "running"]])
    } finally { queue.release(); await h.dispose() }
  })
}

for (const timing of ["before dispatch", "before execution", "current error", "current quota", "paused", "new pass", "peer"]) {
  it(`rechecks a valid idle behind queued execution events (${timing})`, async () => {
    let time = Date.now(), entered = false, target = "", admit!: () => void
    const now = () => ++time
    const gate = new Promise<void>(resolve => { admit = resolve })
    const { h, idle, read } = await setup({ now, beforeGoalRead: async sid => {
      if (sid !== target || entered) return
      entered = true
      await gate
    } })
    const queue = await holdAccounting(h)
    const peer = timing === "peer" ? await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
      sessions: h.sessions, storageData: h.storageData, now }) : undefined
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
      target = sessionID
      const session = h.sessions.get(sessionID)!
      const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      await waitUntil(() => entered)
      if (timing !== "before dispatch") { admit(); await tick }
      session.time = { busy: DateTime.makeUnsafe(now()) }
      await h.emitSessionEvent("session.execution.failed", { sessionID, error: {
        status: timing === "current quota" ? 429 : 400, message: "Rejected",
      } })
      await setImmediate()
      admit()
      const { runID } = await tick
      if (!timing.startsWith("current")) session.time = { busy: DateTime.makeUnsafe(now()) }
      await idle(sessionID)
      if (peer) await Effect.runPromise(peer.idleHooks[0]!({ sessionID, background: [] }))
      if (timing === "paused") await h.callRpc("control", { missionID: id, action: "pause", graceful: true })
      if (timing === "new pass") {
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        assert.equal((await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)).outcome, "fired")
      }
      session.time.idle = DateTime.makeUnsafe(now())
      await h.emitSessionIdle(sessionID)
      await queue.drain()
      const doc = await read(id)
      const expected = timing.startsWith("before") || peer ? 1 : 0
      assert.equal(doc.autonomy.turns, expected)
      const prompts = [...h.prompts, ...(peer?.prompts ?? [])].filter(p => p.sessionID === sessionID)
      assert.equal(prompts.length, expected + (timing === "new pass" ? 2 : 1))
      assert.equal(doc.runs[0].id, runID)
      if (timing === "current error") assert.equal(doc.runs[0].summary, "Rejected")
      if (timing === "current quota") assert.equal(doc.autonomy.phase, "quota")
      if (timing === "paused") assert.equal(doc.status, "paused")
    } finally { admit(); queue.release(); await peer?.dispose(); await h.dispose() }
  })
}

for (const exhausted of [false, true]) {
  it(`rechecks a published idle behind queued execution usage on another Location (exhausted: ${exhausted})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, read } = await setup({ now })
    const queue = await holdAccounting(h)
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, tokenBudget: 10 })
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(now()) }
    const peer = await createMockPluginHarness({ autonomous: true, sessions: h.sessions, storageData: h.storageData, now })
    try {
      let watched = false
      const { get } = peer.ctx.session
      Object.assign(peer.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID === sessionID) watched = true
        return get(i)
      } })
      await waitUntil(() => watched)
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      await queue.charge(sessionID, exhausted ? 8 : 2)
      await setImmediate()
      session.time.idle = DateTime.makeUnsafe(now())
      session.outcome = "succeeded"
      watched = false
      await peer.emitSessionIdle(sessionID)
      await waitUntil(() => watched)
      await setImmediate()
      assert.equal(peer.prompts.length, 0)
      await queue.drain()
      const after = await read(id)
      assert.equal(after.autonomy.tokens, exhausted ? 10 : 4)
      assert.equal(after.autonomy.turns, exhausted ? 0 : 1)
      assert.equal(after.status, exhausted ? "paused" : "running")
      assert.equal(peer.prompts.length, exhausted ? 0 : 1)
    } finally { queue.release(); await peer.dispose(); await h.dispose() }
  })
}

for (const source of ["idle", "child"]) for (const decision of ["budget", "below budget", "child usage", "interrupted", "failed", "success", "earlier interruption", "budget during check"]) {
  if (source === "idle" && decision === "child usage") continue
  it(`honors the coordinator decision before the fifth stall (${source}, ${decision})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, idle, read } = await setup({ now })
    const queue = await holdAccounting(h)
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Parent", objective: "Check", tokenBudget: 10, schedules: [calendarRule] })
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const { runID } = await tick()
      const session = h.sessions.get(sessionID)!
      session.time = { busy: DateTime.makeUnsafe(now()) }
      for (let i = 0; i < 5; i++) await idle(sessionID)
      const child = source === "child" && await h.callRpc("create", { title: "Child", objective: "Check", parentID: id })
      if (child) await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sessionID)
      const before = await read(id)
      assert.equal(before.autonomy.stalls, 4)
      const budget = decision.startsWith("budget") || decision === "child usage"
      const usage = budget || decision === "below budget"
      if (usage) {
        const sid = decision === "child usage" ? child.sessionID : sessionID
        await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
        if (decision === "budget during check") {
          const { get } = h.ctx.session
          Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
            if (i.sessionID !== sessionID) return get(i)
            Object.assign(h.ctx.session, { get })
            return Effect.promise(async () => { await queue.charge(sid); await setImmediate() }).pipe(Effect.andThen(get(i)))
          } })
        } else {
          await queue.charge(sid, budget ? 8 : 2)
          await setImmediate()
        }
      } else {
        session.time.idle = DateTime.makeUnsafe(decision === "earlier interruption" ? Number(before.autonomy.since) : now())
        session.outcome = decision === "success" ? "succeeded" : decision === "failed" ? "failed" : "interrupted"
      }
      if (child) await h.callTool("mission_report", { outcome: "failed", summary: "Child failed" }, child.sessionID)
      else await idle(sessionID)
      if (usage) assert.equal((await read(id)).runs[0].status, "running")
      await queue.drain()
      const suspended = budget || decision === "interrupted"
      const after = await read(id)
      assert.equal(after.status, suspended ? "paused" : "idle")
      assert.equal(after.runs[0].id, runID)
      assert.equal(after.runs[0].status, suspended ? "running" : "failed")
      assert.equal(after.autonomy.phase, budget ? "budget" : suspended ? "interrupted" : decision === "failed" ? "error" : "stalled")
      assert.equal(after.autonomy.tokens, budget ? 10 : usage ? 4 : 0)
      assert.equal(after.autonomy.stalls, suspended || decision === "failed" ? 4 : 5)
      assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 6)
      assert.equal(h.automations.size, suspended ? 0 : 1)
      assert.equal((await tick()).outcome, suspended ? "skipped" : "fired")
    } finally { queue.release(); await h.dispose() }
  })
}

it("keeps the original instruction when another session delays an admission interrupt", async () => {
  let time = Date.now(), entered = false, target = "", admit!: () => void
  const admission = new Promise<void>(resolve => { admit = resolve })
  const { h } = await setup({ now: () => ++time, beforeGoalRead: async sid => {
    if (sid !== target || entered) return
    entered = true
    await admission
  } })
  const queue = await holdAccounting(h)
  try {
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
    target = sessionID
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    await waitUntil(() => entered)
    const { prompt } = h.ctx.session
    const ids: Array<string | undefined> = []
    Object.assign(h.ctx.session, {
      prompt: (i: Parameters<typeof prompt>[0]) => { ids.push(i.id); return prompt(i) },
    })
    await h.emitUserInterrupt(sessionID)
    await setImmediate()
    admit()
    const result = await tick
    queue.release()
    await waitUntil(() => stored().status === "paused" && !h.automations.size)
    const receipt = stored().pendingInstruction
    assert.equal(receipt?.text, rule.prompt)
    assert.equal(receipt.runID, result.runID)
    assert.deepEqual(ids, [])
    await h.callRpc("control", { missionID: id, action: "resume" })
    assert.deepEqual(ids, [receipt.messageID])
    assert.deepEqual(h.prompts.filter(p => p.sessionID === sessionID).map(p => p.text), [rule.prompt])
    assert.equal(stored().pendingInstruction, undefined)
    assert.equal(stored().runs[0].id, result.runID)
  } finally { admit(); queue.release(); await h.dispose() }
})

for (const trigger of ["create", "start", "tick", "prompt"]) for (const timing of ["early", "late end", "peer", "during send", "after send"]) {
  it(`binds the budget at dispatch across calendar synchronization (${trigger}, ${timing})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h } = await setup({ now })
    const parent = await h.callRpc("create", { title: "Parent", objective: "Verify", tokenBudget: 100 })
    const rule = trigger === "prompt" ? { ...calendarRule, kind: "prompt", prompt: "Check staging" } : calendarRule
    const input = { title: "Child", objective: "Verify", parentID: parent.id, schedules: [rule], tokenBudget: 10 }
    const scheduled = trigger === "tick" || trigger === "prompt"
    const stored = (id?: string) => [...h.storageData.values()].find((d: any) => id ? d?.id === id : d?.parentID === parent.id) as any
    if (trigger !== "create") {
      await h.callRpc("create", input)
      if (scheduled) stored().launchLimit = 1
    }
    const peer = timing === "peer" ? (await setup({ now, sessions: h.sessions, storageData: h.storageData })).h : h
    const api = h.ctx.experimental.automation
    const { list, create } = api
    let entered = false, release!: () => void, sending = false, accept!: () => void
    const gate = new Promise<void>(r => { release = r })
    const ack = new Promise<void>(r => { accept = r })
    const hold = () => Effect.promise(async () => { entered = true; await gate })
    Object.assign(api, {
      list: (...args: Parameters<typeof list>) => !entered && stored()?.status === "running"
        ? hold().pipe(Effect.andThen(list(...args))) : list(...args),
      create: (...args: Parameters<typeof create>) => trigger === "create" && !entered
        ? hold().pipe(Effect.andThen(create(...args))) : create(...args),
    })
    const { prompt } = h.ctx.session
    if (timing === "during send") Object.assign(h.ctx.session, {
      prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.tap(() => Effect.promise(async () => { sending = true; await ack }))),
    })
    const opening = trigger === "create" ? h.callRpc("create", { ...input, start: true })
      : scheduled ? h.callTool("codenomad_mission_tick", { missionID: stored().id, scheduleID: rule.id }, stored().sessionID)
      : h.callRpc("control", { missionID: stored().id, action: "start" })
    try {
      await waitUntil(() => entered)
      const { sessionID } = stored()
      const session = h.sessions.get(sessionID)!
      const bind = async () => {
        session.time = { busy: DateTime.makeUnsafe(now()) }
        await Effect.runPromise(peer.contextHooks[0]!({ sessionID, system: [] }))
        await setImmediate()
      }
      const charge = async () => {
        await peer.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
          tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
        await setImmediate()
      }
      const sent = () => h.prompts.filter(p => p.sessionID === sessionID)
      assert.equal(sent().length, 0)
      const owned = timing === "during send" || timing === "after send"
      if (!owned) {
        await bind()
        if (timing !== "late end") await charge()
        session.time!.idle = DateTime.makeUnsafe(now())
      }
      release()
      if (timing === "during send") await waitUntil(() => sending)
      else await opening
      if (!owned) {
        if (timing === "late end") {
          session.time = { busy: DateTime.makeUnsafe(now()) }
          await charge()
        }
        await setImmediate()
        assert.deepEqual([stored().status, stored().autonomy.tokens, stored().autonomy.cost, stored(parent.id).autonomy.tokens],
          ["running", 0, 0, 0])
        assert.equal(sent().length, 1)
      }
      await bind()
      await charge()
      accept()
      await opening
      await waitUntil(() => stored().status === "paused" && stored(parent.id).autonomy.tokens === 10)
      assert.deepEqual([stored().autonomy.phase, stored().autonomy.tokens, stored().autonomy.cost], ["budget", 10, 0.1])
      assert.equal(sent().length, 1)
      if (trigger === "prompt") assert.equal(sent()[0]!.text, "Check staging")
    } finally {
      release()
      accept()
      await opening
      if (peer !== h) await peer.dispose()
      await h.dispose()
    }
  })
}

it("keeps an earlier coordinator step off both budgets when its context outlives dispatch", async () => {
  let time = Date.now(), entered = false, release!: () => void, target = ""
  const gate = new Promise<void>(resolve => { release = resolve })
  const now = () => ++time
  const { h } = await setup({ now, beforeGoalRead: async sid => {
    if (sid === target && !entered) { entered = true; await gate }
  } })
  const parent = await h.callRpc("create", { title: "Parent", objective: "Verify", tokenBudget: 10 })
  const { id, sessionID } = await h.callRpc("create", { title: "Child", objective: "Verify",
    parentID: parent.id, tokenBudget: 10, schedules: [calendarRule] })
  target = sessionID
  const stored = (key: string) => [...h.storageData.values()].find(d => (d as any)?.id === key) as any
  const bind = () => Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
  const charge = () => h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
    tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
  const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
  try {
    await waitUntil(() => entered)
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(now()) }
    await bind()
    release()
    await tick
    session.time = { busy: DateTime.makeUnsafe(now()) }
    await charge()
    await setImmediate()
    await setImmediate()
    for (const key of [id, parent.id]) assert.equal(stored(key).autonomy.tokens, 0)
    assert.deepEqual(h.interruptedSessions, [])
    await bind()
    await charge()
    await waitUntil(() => stored(parent.id).status === "paused" && stored(id).status === "paused")
    for (const key of [id, parent.id]) assert.equal(stored(key).autonomy.tokens, 10)
  } finally { release(); await tick; await h.dispose() }
})
