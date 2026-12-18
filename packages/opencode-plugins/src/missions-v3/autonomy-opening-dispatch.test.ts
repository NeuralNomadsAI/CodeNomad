import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { openingDispatches } from "./store"
import { createMockPluginHarness, waitUntil } from "./test-harness"
import { appendCompletedShell, calendarRule, setup } from "./test-autonomy"

function openingDispatch(runID: string) {
  return openingDispatches.get(runID)?.at
}

for (const stage of ["dispose", "cancelled", "settle-abort", "settle-error"]) {
  it(`clears a fresh opening reservation on premature exit (${stage})`, async () => {
    let time = Date.now(), target = "", failSet = false, triggered = false, injectGoal = false
    const now = () => ++time
    const peers: Array<Awaited<ReturnType<typeof createMockPluginHarness>>> = []
    let h!: Awaited<ReturnType<typeof createMockPluginHarness>>
    let failGoal = false
    h = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now,
      failStorageSet: key => failSet && key.endsWith("/" + target),
      failGoalRead: () => failGoal,
      beforeGoalRead: async sid => {
        if (triggered || !target) return
        if (stage === "dispose") {
          triggered = true
          failSet = true
          await h.dispose()
        } else if (stage === "settle-abort") {
          triggered = true
          injectGoal = true
          h.goals.set(sid, { id: "gol_manual", status: "active", createdAt: now(), updatedAt: now() } as any)
        } else if (stage === "settle-error") {
          triggered = true
          failGoal = true
          failSet = true
        }
      },
    })
    peers.push(h)
    const { scan } = h.ctx.storage
    let settleRead = 0
    if (stage === "cancelled") {
      Object.assign(h.ctx.storage, {
        scan: (input: any) => Effect.promise(async () => {
          const result = await Effect.runPromise(scan(input))
          if (!triggered && target && result.entries.some(e => (e.value as any)?.id === target && (e.value as any)?.status === "running")) {
            triggered = true
            const owner = result.entries.find(e => (e.value as any)?.id === target)!
            return {
              ...result,
              entries: [...result.entries, {
                key: owner.key.slice(0, owner.key.lastIndexOf("/") + 1) + "msn_conflict_probe",
                value: { ...(owner.value as any), id: "msn_conflict_probe" },
              }],
            }
          }
          return result
        }),
      })
    } else if (stage === "settle-abort") {
      const { get } = h.ctx.storage
      Object.assign(h.ctx.storage, {
        get: (key: string) => Effect.promise(async () => {
          if (triggered && target && key.endsWith("/" + target) && ++settleRead === 1) {
            // Keep Infinity while settlement runs so manual-goal signals cannot slip in.
            assert.equal(openingDispatch(stored().runs[0].id), Infinity)
            await h.dispose()
          }
          return Effect.runPromise(get(key))
        }),
      })
    }
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === target) as any
    try {
      const created = await h.callRpc("create", { title: "Fresh", objective: "Verify", schedules: [calendarRule] })
      target = created.id
      const { sessionID } = created
      if (stage === "settle-abort") {
        await h.callRpc("control", { missionID: target, action: "start" })
      } else {
        const tick = await h.callTool("codenomad_mission_tick", { missionID: target, scheduleID: calendarRule.id }, sessionID)
          .catch(error => { if (stage === "settle-error") return { outcome: "failed" }; throw error })
        if (stage !== "settle-error") assert.equal(tick.outcome, "fired")
      }
      const runID = stored().runs[0].id
      await waitUntil(() => triggered, 500)
      await setImmediate()
      // No leaked Infinity sentinel after premature exit.
      assert.equal(openingDispatch(runID), undefined)
      assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 0)
      assert.equal(stored().status, "running")
      // A replacement instance in the same process must not be wedged by Infinity.
      failSet = false
      failGoal = false
      if (injectGoal) h.goals.delete(sessionID)
      const h2 = await createMockPluginHarness({
        autonomous: true, now, storageData: h.storageData, sessions: h.sessions, goals: h.goals,
      })
      peers.push(h2)
      await Effect.runPromise(h2.contextHooks[0]!({ sessionID, system: [] }))
      await h2.emitSessionEvent("session.step.ended", {
        sessionID, cost: 0.05, tokens: { input: 3, output: 2, reasoning: 0, cache: { read: 0, write: 0 } },
      })
      await waitUntil(() => stored().autonomy.tokens === 5, 500)
      await h2.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Recovered error" } })
      await waitUntil(() => stored().status === "idle", 500)
      assert.deepEqual([stored().runs[0].id, stored().runs[0].status, stored().autonomy.tokens], [runID, "failed", 5])
    } finally {
      for (const peer of peers) await peer.dispose()
    }
  })
}

for (const rollback of [true, false]) {
  it(`keeps the pre-dispatch reservation while tree control defers a fresh opening (rollback: ${rollback})`, async () => {
    let time = Date.now(), target = "", pauseHolding = false, syncEntered = false
    let releaseSync!: () => void, releasePause!: () => void
    const syncGate = new Promise<void>(resolve => { releaseSync = resolve })
    const pauseGate = new Promise<void>(resolve => { releasePause = resolve })
    const now = () => ++time
    const { h, idle } = await setup({ now })
    const { create: createAutomation } = h.ctx.experimental.automation
    const { interrupt: sessionInterrupt } = h.ctx.session
    let armedPause = false
    Object.assign(h.ctx.experimental.automation, {
      create: (input: any) => Effect.promise(async () => {
        const res = await Effect.runPromise(createAutomation(input))
        if (!syncEntered) {
          syncEntered = true
          await syncGate
        }
        return res
      }),
    })
    Object.assign(h.ctx.session, {
      interrupt: (input: any) => armedPause && !pauseHolding
        ? Effect.tryPromise({
          try: async () => {
            pauseHolding = true
            await pauseGate
            if (rollback) throw new Error("interrupt refused")
            return await Effect.runPromise(sessionInterrupt(input))
          },
          catch: e => e as Error,
        })
        : sessionInterrupt(input),
    })
    try {
      const createPromise = h.callRpc("create", { title: "Defer", objective: "Verify", start: true, schedules: [calendarRule] })
      await waitUntil(() => syncEntered, 500)
      const doc = [...h.storageData.values()].find((d: any) => d?.title === "Defer") as any
      target = doc.id
      const { sessionID } = doc
      const runID = doc.runs[0].id
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === target) as any
      assert.equal(openingDispatch(runID), Infinity)
      // Queue tree control behind withLaunchLock so it acquires control before promptMission runs.
      armedPause = true
      const pausePromise = h.callRpc("control", { missionID: target, action: "pause", mode: "interrupt" }).catch(() => undefined)
      await setImmediate()
      releaseSync()
      await waitUntil(() => pauseHolding, 500)
      // Allow promptMission to hit duringControl -> deferForTree while pause holds the tree.
      await setImmediate()
      await setImmediate()
      assert.equal(openingDispatch(runID), Infinity)
      // Pre-opening activity while deferred must not be attributed to the unsent pass.
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      await h.emitSessionEvent("session.step.ended", {
        sessionID, cost: 0.1, tokens: { input: 4, output: 1, reasoning: 0, cache: { read: 0, write: 0 } },
      })
      await setImmediate()
      assert.equal(stored().autonomy.tokens, 0)
      assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 0)
      releasePause()
      await pausePromise
      await createPromise
      await setImmediate()
      if (rollback) {
        assert.equal(stored().status, "running")
        assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 1)
        assert.ok(Number.isFinite(openingDispatch(runID)), "deferred send replaced Infinity with finite dispatch time")
        await idle(sessionID)
        await waitUntil(() => stored().autonomy.turns === 1, 500)
      } else {
        assert.equal(stored().status, "paused")
        assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 0)
        assert.equal(openingDispatch(runID), undefined)
      }
    } finally {
      releaseSync?.()
      releasePause?.()
      await h.dispose()
    }
  })
}

for (const marked of [false, true]) {
  it(`clears a finished coordinator opening timestamp in mixed history (marked: ${marked})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h } = await setup({ now })
    try {
      const { id, sessionID } = await h.callRpc("create", {
        title: "Mixed", objective: "Verify",
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }],
      })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const tick = await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      assert.equal(tick.outcome, "fired")
      const runID = stored().runs[0].id
      assert.ok(Number.isFinite(openingDispatch(runID)), "dispatch timestamp recorded")
      appendCompletedShell(stored(), marked, now())
      await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Mixed failure" } })
      await waitUntil(() => stored().status === "idle", 500)
      assert.equal(stored().runs[0].status, "failed")
      assert.equal(stored().runs[1].status, "completed")
      assert.equal(openingDispatch(runID), undefined)
    } finally { await h.dispose() }
  })
}

for (const timing of ["earlier", "current", "unavailable"]) for (const reason of ["failure", "quota", "inactivity", "idle"]) {
  it(`rechecks the opening execution after two unavailable reads (${timing}, ${reason})`, async () => {
    let time = Date.now(), target = "", reads = 0, armed = false
    const now = () => ++time
    const { h, idle } = await setup({ now, failSessionGet: sid => armed && sid === target && (++reads <= 2 || timing === "unavailable"),
      beforeGoalRead: async sid => {
        if (sid === target && !armed && timing !== "current") h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()) }
      } })
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
      target = sessionID
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const session = h.sessions.get(sessionID)!
      if (timing === "current") session.time = { busy: DateTime.makeUnsafe(now()) }
      armed = true
      if (reason === "idle") await idle(sessionID)
      else {
        session.time!.idle = DateTime.makeUnsafe(now())
        session.outcome = reason === "inactivity" ? "interrupted" : "failed"
        if (reason === "inactivity") await h.emitSessionEvent("session.execution.interrupted", { sessionID, reason })
        else await h.emitSessionEvent("session.execution.failed", { sessionID, error: {
          status: reason === "quota" ? 429 : 400, message: "Rejected",
        } })
      }
      await waitUntil(() => reads >= 2)
      await setImmediate()
      await setImmediate()
      if (timing === "current") {
        await waitUntil(() => stored().autonomy.turns || stored().autonomy.phase !== "working", 700)
        if (reason === "idle") assert.equal(stored().autonomy.turns, 1)
        else if (reason === "quota") assert.equal(stored().autonomy.attempts, 1)
        else {
          assert.equal(stored().runs[0].status, "failed")
          if (reason === "failure") assert.equal(stored().runs[0].summary, "Rejected")
        }
      } else {
        assert.equal(stored().runs[0].status, "running")
        assert.equal(stored().autonomy.attempts, 0)
        assert.equal(stored().autonomy.turns, 0)
        assert.equal(h.prompts.length, 1)
        assert.ok(reads <= 5)
        if (timing === "earlier") {
          session.time = { busy: DateTime.makeUnsafe(now()) }
          await idle(sessionID)
          assert.equal(stored().autonomy.turns, 1)
        }
      }
    } finally { await h.dispose() }
  })
}

for (const timing of ["before", "after", "late publication", "second reload", "interrupted Resume"]) {
  for (const outcome of ["failed", "interrupted", "succeeded"] as const) {
    it(`preserves the dispatch boundary of a recognized opening (${timing}, ${outcome})`, async () => {
      let time = Date.now(), sent = 0, accepted: string | undefined
      const now = () => ++time
      const { h } = await setup({ now, beforeGoalRead: async sid => {
        if (timing !== "after") mark(sid)
      } })
      const mark = (sid: string) => {
        const session = h.sessions.get(sid)!
        session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
        session.outcome = outcome
      }
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const options = { autonomous: true, now, storageData: h.storageData, sessions: h.sessions }
      const intercept = (target: typeof h) => {
        const { prompt } = target.ctx.session
        Object.assign(target.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
          sent = now()
          return prompt(i).pipe(Effect.tap(() => Effect.sync(() => {
            accepted = i.id
            if (timing === "after") mark(sessionID)
            if (timing === "late publication") h.sessions.get(sessionID)!.time!.idle = DateTime.makeUnsafe(now())
          })), Effect.andThen(Effect.never))
        } })
      }
      intercept(h)
      const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      try { await waitUntil(() => !!accepted) } finally { await h.dispose() }
      await tick
      const original = accepted
      if (timing === "second reload" || timing === "interrupted Resume") {
        accepted = undefined
        const resume = timing === "interrupted Resume"
        const retry = await createMockPluginHarness({ ...options, skipStartupReconcile: resume })
        if (resume) await retry.callRpc("control", { missionID: id, action: "pause", graceful: true })
        mark(sessionID)
        intercept(retry)
        const pending = resume && assert.rejects(retry.callRpc("control", { missionID: id, action: "resume" }))
        try { await waitUntil(() => !!accepted) } finally { await retry.dispose() }
        await pending
        assert.equal(accepted, original)
      }
      assert.equal(stored().pendingInstruction.messageID, accepted)
      const next = await createMockPluginHarness({ ...options, deliveredMessageID: accepted })
      try {
        if (timing === "interrupted Resume") await next.callRpc("control", { missionID: id, action: "resume" })
        await waitUntil(() => !stored().pendingInstruction)
        await setImmediate()
        await setImmediate()
        if (timing !== "after") {
          assert.equal(stored().status, "running")
          assert.equal(stored().autonomy.turns, 0)
          assert.equal(next.prompts.length, 0)
          assert.equal(stored().autonomy.openingSince ?? stored().autonomy.since, sent - 1)
          h.sessions.get(sessionID)!.time = { busy: DateTime.makeUnsafe(now()) }
          await Effect.runPromise(next.idleHooks[0]!({ sessionID, background: [] }))
          assert.equal(stored().autonomy.turns, 1)
        } else {
          await waitUntil(() => stored().status !== "running" || stored().autonomy.turns === 1, 600)
          assert.equal(stored().status, outcome === "failed" ? "idle" : outcome === "interrupted" ? "paused" : "running")
          assert.equal(next.prompts.length, outcome === "succeeded" ? 1 : 0)
        }
      } finally { await next.dispose() }
    })
  }
}

for (const timing of ["after recognition", "during recognition", "before reload", "independent Goal"]) {
  it(`acknowledges a scheduled opening across a child wake (${timing})`, async () => {
    let time = Date.now(), accepted: string | undefined
    const now = () => ++time
    const { h } = await setup({ now })
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
    const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: id })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(
      Effect.tap(() => Effect.sync(() => { accepted = i.id })), Effect.andThen(Effect.never)) })
    const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
    const finish = (target: typeof h) => target.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
    try {
      await waitUntil(() => !!accepted)
      h.sessions.get(sessionID)!.time = { busy: DateTime.makeUnsafe(now()) }
      await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sessionID)
      assert.deepEqual(stored().autonomy.waiting, [child.id])
      if (timing === "before reload") await finish(h)
    } finally { await h.dispose() }
    const { runID } = await tick
    assert.equal(stored().pendingInstruction.messageID, accepted)
    const state = structuredClone(stored().autonomy)
    if (timing === "independent Goal") h.goals.set(sessionID, {
      id: "manual", objective: "Manual", status: "active", updatedAt: now(), boot: "manual", rounds: 0, maxRounds: 10,
    })
    let release!: () => void, entered = false
    const gate = new Promise<void>(resolve => { release = resolve })
    const next = await createMockPluginHarness({ autonomous: true, now, storageData: h.storageData, sessions: h.sessions, goals: h.goals,
      deliveredMessageID: accepted, beforeGoalRead: async sid => {
        if (timing === "during recognition" && !entered && sid === sessionID) { entered = true; await gate }
      } })
    try {
      if (timing === "independent Goal") {
        await waitUntil(() => stored().status === "paused", 500)
        assert.equal(stored().pendingInstruction.messageID, accepted)
        assert.equal(next.prompts.length, 0)
        next.goals.delete(sessionID)
        await next.callRpc("control", { missionID: id, action: "resume" })
      }
      if (timing === "during recognition") {
        await waitUntil(() => entered)
        await finish(next)
        release()
      }
      await waitUntil(() => !stored().pendingInstruction, 500)
      if (timing === "after recognition" || timing === "independent Goal") {
        if (timing === "after recognition") assert.deepEqual(stored().autonomy, state)
        assert.equal(stored().autonomy.phase, "children")
        assert.deepEqual(stored().autonomy.waiting, [child.id])
        assert.equal(next.prompts.length, 0)
        await finish(next)
      }
      await waitUntil(() => stored().autonomy.turns === 1)
      await Effect.runPromise(next.idleHooks[0]!({ sessionID, background: [] }))
      assert.equal(stored().autonomy.turns, 2)
      assert.equal(stored().runs[0].id, runID)
      const sent = [...h.prompts, ...next.prompts].filter(p => p.sessionID === sessionID)
      assert.deepEqual(sent.map(p => p.delivery), ["queue", undefined, undefined])
      assert.match(sent[1].text, /Sub-Mission state changed/)
    } finally { release(); await next.dispose() }
  })
}

for (const manual of [true, false]) for (const signal of ["idle", "failure", "quota", "inactivity", "usage", "user", "late idle", "late quota"]) {
  it(`guards a fresh opening before dispatch (manual: ${manual}, ${signal})`, async () => {
    let time = Date.now(), entered = false, release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    const now = () => ++time
    const { h, idle } = await setup({ now, beforeGoalRead: async () => {
      if (!entered) { entered = true; await gate }
    } })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule], tokenBudget: 10 })
    const charge = () => h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
      tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    const ids: Array<string | undefined> = []
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => { ids.push(i.id); return prompt(i) } })
    const pending = tick()
    try {
      await waitUntil(() => entered)
      const session = h.sessions.get(sessionID)!
      const goal = { id: "manual", objective: "Manual", status: "active" as const, updatedAt: now(), boot: "manual", rounds: 0, maxRounds: 10 }
      if (manual) h.goals.set(sessionID, goal)
      session.time = { busy: DateTime.makeUnsafe(now()) }
      if (signal === "idle") await idle(sessionID)
      if (signal === "usage") await charge()
      if (signal === "user") await h.emitUserInterrupt(sessionID)
      if (signal === "inactivity") await h.emitSessionEvent("session.execution.interrupted", { sessionID, reason: signal })
      if (signal === "failure" || signal === "quota") await h.emitSessionEvent("session.execution.failed", {
        sessionID, error: { status: signal === "quota" ? 429 : 400, message: "Other execution" },
      })
      await setImmediate()
      await setImmediate()
      assert.equal(h.prompts.length, 0)
      release()
      const result = await pending
      if (signal === "user") {
        await waitUntil(() => stored().status === "paused" && !h.automations.size)
        assert.equal(stored().autonomy.phase, "interrupted")
        assert.equal(h.prompts.length, 0)
        const receipt = stored().pendingInstruction
        assert.equal(receipt.runID, result.runID)
        h.goals.delete(sessionID)
        await h.callRpc("control", { missionID: id, action: "resume" })
        assert.equal(stored().pendingInstruction, undefined)
        assert.deepEqual(ids, [receipt.messageID])
        assert.deepEqual(h.prompts.map(p => p.text), [rule.prompt])
        return
      }
      if (manual) {
        assert.equal(result.outcome, "failed")
        assert.equal(stored().runs[0].status, "failed")
        assert.notEqual(stored().runs[0].summary, "Other execution")
        assert.equal(stored().status, "idle")
        assert.equal(stored().pendingInstruction, undefined)
        assert.deepEqual(h.goals.get(sessionID), goal)
        assert.equal(ids.length, 0)
        assert.equal(h.automations.size, 1)
        h.goals.delete(sessionID)
        assert.equal((await tick()).outcome, "fired")
      } else assert.equal(result.outcome, "fired")
      if (signal === "late idle") await idle(sessionID)
      if (signal === "late quota") {
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
        await setImmediate()
        await setImmediate()
      }
      assert.equal(stored().autonomy.phase, "working")
      assert.equal(stored().autonomy.turns, 0)
      assert.deepEqual(h.prompts.map(p => p.text), [rule.prompt])
      assert.ok(ids.length === 1 && ids[0])
      session.time = { busy: DateTime.makeUnsafe(now()) }
      if (signal === "usage") {
        assert.equal(stored().autonomy.tokens, 0)
        await charge()
        await waitUntil(() => stored().status === "paused")
        assert.equal(stored().autonomy.phase, "budget")
        assert.equal(stored().autonomy.tokens, 10)
        return
      }
      await idle(sessionID)
      assert.equal(stored().autonomy.turns, 1)
      assert.equal(h.prompts.length, 2)
    } finally { release(); await pending; await h.dispose() }
  })
}

for (const fault of ["manual goal", "agent", "model", "transient goal", "unavailable goal"]) {
  it(`settles a restored opening at the admission boundary (${fault})`, async () => {
    let entered = false, switches = 0, reads = 0
    const { h } = await setup({ now: Date.now, failPrompt: () => { entered = true; return "hang" } })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule],
      profiles: { coordinator: { agent: "plan", model: { providerID: "demo", id: "work" } } } })
    const args = { missionID: id, scheduleID: rule.id }
    const pending = h.callTool("codenomad_mission_tick", args, sessionID)
    try { await waitUntil(() => entered) } finally { await h.dispose() }
    const { runID } = await pending
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const receipt = stored().pendingInstruction
    const manual = { id: "independent", objective: "Manual", status: "active" as const, updatedAt: Date.now(), boot: "manual", rounds: 0, maxRounds: 10 }
    if (fault === "manual goal") h.goals.set(sessionID, manual)
    const session = h.sessions.get(sessionID)!
    if (fault === "model") session.model = { providerID: "demo", id: "other" }
    else session.agent = "build"
    const next = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, goals: h.goals,
      now: Date.now, failGoalRead: () => ++reads <= (fault === "unavailable goal" ? 6 : fault === "transient goal" ? 2 : 0) })
    try {
      const { switchAgent, switchModel, prompt } = next.ctx.session
      const ids: Array<string | undefined> = []
      Object.assign(next.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => { ids.push(i.id); return prompt(i) },
        switchAgent: (i: Parameters<typeof switchAgent>[0]) => {
          switches++
          return fault === "agent" ? Effect.fail(new Error("refused")) : switchAgent(i)
        },
        switchModel: () => { switches++; return Effect.fail(new Error("refused")) },
      })
      if (fault === "manual goal" || fault === "unavailable goal") {
        await waitUntil(() => stored().status === "paused", 900)
        assert.deepEqual(stored().pendingInstruction, receipt)
        assert.equal(stored().autonomy.phase, "blocked")
        assert.equal(next.automations.size, 0)
        assert.equal(switches, 0)
        assert.equal(session.agent, "build")
        if (fault === "manual goal") assert.deepEqual(next.goals.get(sessionID), manual)
        assert.equal(reads, fault === "manual goal" ? 1 : 6)
        assert.deepEqual([next.prompts.length, next.commands.length, next.interruptedSessions.length], [0, 0, 0])
        next.goals.delete(sessionID)
        await next.callRpc("control", { missionID: id, action: "resume" })
      } else if (fault !== "transient goal") {
        await waitUntil(() => stored().status === "idle", 900)
        assert.equal(switches, 1)
        assert.equal(stored().runs[0].status, "failed")
        assert.equal(stored().pendingInstruction, undefined)
        assert.deepEqual(ids, [])
        Object.assign(next.ctx.session, { switchAgent, switchModel })
        assert.equal((await next.callTool("codenomad_mission_tick", args, sessionID)).outcome, "fired")
        assert.equal(next.prompts.length, 1)
        return
      }
      await waitUntil(() => !stored().pendingInstruction)
      assert.deepEqual(ids, [receipt.messageID])
      assert.deepEqual(next.prompts.map(p => p.text), [rule.prompt])
      assert.equal(stored().runs[0].id, runID)
      assert.equal(stored().runs.length, 1)
    } finally { await next.dispose() }
  })
}

it("keeps the opening activity boundary out of public tool responses", async () => {
  const { h, create } = await setup()
  try {
    const m = await create()
    const doc = [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    doc.autonomy.openingSince = doc.autonomy.since - 10
    const result = await h.callTool("mission_read", { missionID: m.id }, m.sessionID)
    assert.equal(result.mission.autonomy.since, doc.autonomy.since)
    assert.equal(result.mission.autonomy.openingSince, undefined)
    assert.equal(result.tree[0].autonomy.openingSince, undefined)
    assert.ok(doc.autonomy.openingSince)
  } finally { await h.dispose() }
})

for (const stage of ["opening", "preflight", "quota", "one read", "quota child"]) {
  it(`rechecks a temporarily unavailable admission inventory (${stage})`, async () => {
    let entered = false, scans = 0
    const opening = stage === "opening" || stage === "preflight"
    const { h, create } = await setup({ now: Date.now, failPrompt: () => { entered = true; return opening ? "hang" : false } })
    const parentID = stage === "quota child" ? (await create()).id : undefined
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID, schedules: [rule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    try {
      await waitUntil(() => entered)
      if (!opening) {
        await tick
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429, message: "Busy" } })
        await waitUntil(() => stored().autonomy.phase === "quota")
        stored().autonomy.retryAt = Date.now() - 1
      }
    } finally { await h.dispose() }
    const { runID } = await tick
    const receipt = stored().pendingInstruction
    let armed = false
    const next = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions,
      now: Date.now, reconcileRetryDelayMs: 10, failStorageScan: () => {
        if (!armed) return false
        const skip = stage === "opening" ? 1 : 0
        return ++scans > skip && scans <= skip + (stage === "one read" ? 1 : 2)
      } })
    try {
      const { get, context, prompt } = next.ctx.session
      let sentID: string | undefined
      Object.assign(next.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => {
          if (!opening && input.sessionID === sessionID) armed = true
          return get(input)
        },
        context: (input: Parameters<typeof context>[0]) => { armed = true; return context(input) },
        prompt: (input: Parameters<typeof prompt>[0]) => { sentID = input.id; return prompt(input) },
      })
      await waitUntil(() => stored().autonomy.phase === "working" && !stored().pendingInstruction, 900)
      assert.ok(scans >= 2)
      assert.equal(stored().runs[0].id, runID)
      assert.equal(stored().autonomy.turns, opening ? 0 : 1)
      assert.equal(next.prompts.filter(p => p.sessionID === sessionID).length, 1)
      if (opening) assert.equal(sentID, receipt.messageID)
    } finally { await next.dispose() }
  })
}

for (const completion of ["before receipt", "after receipt", "another Location", "during Resume", "foreign work"]) {
  it(`preserves background ownership through opening delivery (${completion})`, async () => {
    let now = Date.now(), entered = false
    const { h } = await setup({ now: () => ++now, failPrompt: () => { entered = true; return "hang" } })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
    const ticking = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    try {
      await waitUntil(() => entered)
      if (completion === "during Resume") await h.callRpc("control", { missionID: id, action: "pause" })
    } finally { await h.dispose() }
    const { runID } = await ticking
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const options = { autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => ++now }
    const next = await createMockPluginHarness(options)
    const finish = (target: typeof next) => Effect.runPromise(target.idleHooks[0]!({ sessionID, background: [] }))
    const { prompt } = next.ctx.session
    const session = h.sessions.get(sessionID)!
    Object.assign(next.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
      prompt(input).pipe(Effect.tap(() => Effect.promise(async () => {
        session.time = { busy: DateTime.makeUnsafe(++now) }
        const background = [{ sessionID: completion === "foreign work" ? "ses_other" : sessionID, kind: "shell" }]
        await Effect.runPromise(next.idleHooks[0]!({ sessionID, background }))
        session.time.idle = DateTime.makeUnsafe(++now)
        if (completion === "before receipt") await finish(next)
      }))) })
    const peers = [next]
    try {
      if (completion === "during Resume") await next.callRpc("control", { missionID: id, action: "resume" })
      await waitUntil(() => !stored().pendingInstruction)
      if (completion !== "before receipt" && completion !== "foreign work") {
        if (completion === "another Location") peers.push(await createMockPluginHarness(options))
        await setImmediate()
        assert.ok(stored().autonomy.backgroundAt)
        assert.equal(stored().autonomy.turns, 0)
        assert.deepEqual(peers.flatMap(p => p.prompts.map(row => row.text)), [rule.prompt])
        await finish(peers.at(-1)!)
      }
      await waitUntil(() => stored().autonomy.turns === 1, 600)
      await setImmediate()
      assert.equal(stored().autonomy.backgroundAt, undefined)
      assert.equal(stored().runs[0].id, runID)
      assert.equal(stored().runs.length, 1)
      assert.equal(peers.flatMap(p => p.prompts).length, 2)
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const stage of ["refused", "retained", "foreign", "provider", "recognized"]) {
  it(`isolates workers of a refused autonomous opening (${stage})`, async () => {
    let time = Date.now(), accepted = false
    const now = () => ++time
    const { h } = await setup({ now })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const sid = "ses_worker"
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) =>
      prompt(i).pipe(Effect.tap(() => Effect.sync(() => { accepted = true })), Effect.andThen(Effect.never)) })
    const fire = (peer: typeof h) => peer.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    const tick = fire(h)
    try {
      await waitUntil(() => accepted)
      h.sessions.set(sid, { id: sid, title: "Worker", projectID: stored().projectID,
        parentID: stage === "foreign" ? "ses_other" : sessionID, time: { busy: DateTime.makeUnsafe(now()) } })
      await h.callTool("mission_task", { action: "create", key: "w", status: "running", sessionID: sid }, sessionID)
      if (stage === "retained") await h.callTool("mission_task", { action: "create", key: "next", blockedBy: ["w"] }, sessionID)
    } finally { await h.dispose() }
    const { runID } = await tick
    const receipt = stored().pendingInstruction
    assert.equal(receipt.runID, runID)
    let refused = false
    const peer = await createMockPluginHarness({ autonomous: true, now, storageData: h.storageData, sessions: h.sessions,
      deliveredMessageID: stage === "recognized" || stage === "provider" ? receipt.messageID : undefined,
      failPrompt: () => {
        if (refused || stage === "provider" || stage === "recognized") return false
        refused = true
        return true
      } })
    try {
      await waitUntil(() => !stored().pendingInstruction)
      if (stage === "recognized") {
        assert.equal(stored().nodes[0].status, "running")
        assert.deepEqual(peer.interruptedSessions, [])
        assert.equal(refused, false)
        return
      }
      if (stage === "provider") await peer.emitSessionEvent("session.execution.failed", {
        sessionID, error: { status: 400, message: "Failed" },
      })
      await waitUntil(() => stored().status === "idle")
      const failed = structuredClone(stored())
      assert.equal(failed.runs[0].status, "failed")
      assert.equal(failed.schedules[0].enabled, true)
      if (stage !== "provider") assert.equal(failed.schedules[0].lastOutcome, "failed")
      assert.equal((await fire(peer)).outcome, "fired")
      const late = peer.callTool("mission_report", { outcome: "completed", summary: "Old result" }, sid)
      if (stage === "retained") {
        assert.equal((await late).report.late, true)
        assert.equal(stored().nodes[0].status, "cancelled")
      } else {
        await assert.rejects(late)
        assert.equal(stored().nodes.length, 0)
      }
      assert.equal(failed.nodes[0].status, "cancelled")
      assert.deepEqual(peer.interruptedSessions, stage === "foreign" ? [] : [sid])
      assert.equal(stored().runs[1].status, "running")
      assert.deepEqual(stored().runs[0], failed.runs[0])
    } finally { await peer.dispose() }
  })
}
