import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, waitUntil, type MockHarnessOptions } from "./test-harness"
import { calendarRule, setup } from "./test-autonomy"

it("restores a quota retry despite an earlier background wait but never restarts a user-paused Mission", async () => {
  const now = Date.now()
  const h = await createMockPluginHarness({ autonomous: true, now: () => now, skipStartupReconcile: true })
  const first = await h.callRpc("create", { title: "Quota", objective: "Check" })
  const second = await h.callRpc("create", { title: "Stopped", objective: "Check" })
  try {
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: first.sessionID, background: [{ sessionID: first.sessionID, kind: "shell" }] }))
    await h.emitSessionEvent("session.execution.failed", { sessionID: first.sessionID, error: { status: 429 } })
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: second.sessionID, reason: "user" })
    await waitUntil(() => h.rpcEvents.filter(e => (e.data as any).missionID === second.id).length > 1)
    assert.equal((await h.callRpc("document", { missionID: first.id })).mission.autonomy.phase, "quota")
  } finally { await h.dispose() }
  // Expire the deadline without moving this process's boot time past the background notice.
  for (const doc of h.storageData.values()) {
    if ((doc as any)?.id === first.id) (doc as any).autonomy.retryAt = now - 1
  }
  const restored = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => now })
  try {
    await waitUntil(() => restored.prompts.length > 0)
    assert.deepEqual(restored.prompts.map(p => p.sessionID), [first.sessionID])
    assert.equal((await restored.callRpc("document", { missionID: second.id })).mission.status, "paused")
  } finally { await restored.dispose() }
})

for (const reason of ["inactivity", "quota", "user", "provider", "peer quota", "startup quota", "admission quota"]) {
  it(`prioritizes the detailed execution event during idle confirmation (${reason})`, async () => {
    let now = Date.now(), entered = false, reads = 0
    const { h } = await setup({ now: () => ++now })
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
    await h.dispose()
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(++now) }
    const options = { autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => ++now }
    const next = await createMockPluginHarness(options)
    const { get } = next.ctx.session
    let release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    Object.assign(next.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
      if (++reads !== (reason === "startup quota" ? 1 : reason === "admission quota" ? 3 : 2)) return get(input)
      entered = true
      return Effect.promise(() => gate).pipe(Effect.andThen(get(input)))
    } })
    const peer = reason === "peer quota" ? await createMockPluginHarness({ ...options, skipStartupReconcile: true }) : next
    try {
      if (reason === "admission quota") {
        await waitUntil(() => reads === 1)
        session.time.idle = DateTime.makeUnsafe(++now)
      }
      await waitUntil(() => entered)
      session.time.idle = DateTime.makeUnsafe(++now)
      const quota = reason.endsWith("quota")
      session.outcome = quota || reason === "provider" ? "failed" : "interrupted"
      if (session.outcome === "failed") {
        await peer.emitSessionEvent("session.execution.failed", { sessionID, error: { status: quota ? 429 : 400, message: "Rejected" } })
      } else await peer.emitSessionEvent("session.execution.interrupted", { sessionID, reason })
      await setImmediate()
      release()
      await waitUntil(() => stored().autonomy.phase !== "working")
      const doc = stored()
      assert.equal(doc.status, quota ? "running" : reason === "user" ? "paused" : "idle")
      assert.equal(doc.runs[0].status, quota || reason === "user" ? "running" : "failed")
      if (quota) assert.equal(doc.autonomy.attempts, 1)
      if (reason === "provider") assert.equal(doc.runs[0].summary, "Rejected")
      assert.equal(next.prompts.length, 0)
    } finally { release(); await next.dispose(); if (peer !== next) await peer.dispose() }
  })
}

for (const fault of ["agent", "model", "manual goal", "unavailable", "one-time"]) {
  it(`settles a refused continuation profile without overriding admission safeguards (${fault})`, async () => {
    const { h, idle, read } = await setup()
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true,
        schedules: fault === "one-time" ? [] : [calendarRule] })
      const coordinator = fault === "model" ? { model: { providerID: "demo", id: "work" } } : { agent: "build" }
      await h.callRpc("update", { missionID: id, profiles: { coordinator } })
      let attempts = 0
      const refuse = () => { attempts++; return Effect.fail(new Error("refused")) }
      const { switchAgent, switchModel } = h.ctx.session
      Object.assign(h.ctx.session, { switchAgent: refuse, switchModel: refuse })
      if (fault === "manual goal") h.goals.set(sessionID, {
        id: "independent", objective: "Manual", status: "active", updatedAt: Date.now(), boot: "manual", rounds: 0, maxRounds: 10,
      })
      if (fault === "unavailable") Object.assign(h.ctx.session, { get: () => Effect.fail(new Error("offline")) })
      await idle(sessionID)
      const doc = await read(id)
      const failed = fault === "agent" || fault === "model"
      assert.equal(doc.status, failed ? "idle" : "paused")
      assert.equal(doc.runs[0].status, failed ? "failed" : "running")
      assert.equal(attempts, failed || fault === "one-time" ? 1 : 0)
      assert.equal(h.prompts.length, 1)
      assert.equal(h.automations.size, failed ? 1 : 0)
      if (failed) {
        Object.assign(h.ctx.session, { switchAgent, switchModel })
        assert.equal((await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)).outcome, "fired")
      }
    } finally { await h.dispose() }
  })
}

for (const change of ["same execution", "new execution", "different parent", "idle", "persistent refusal"]) {
  it(`limits worker interruption recovery to the reserved execution (${change})`, async () => {
    const { h, idle, read } = await setup()
    try {
      const m = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
      const sid = "ses_worker"
      const busy = DateTime.makeUnsafe(Date.now())
      h.sessions.set(sid, { id: sid, title: "Worker", projectID: m.projectID, parentID: m.sessionID, time: { busy } })
      await h.callTool("mission_task", { action: "create", key: "w", status: "running", sessionID: sid }, m.sessionID)
      let attempts = 0
      Object.assign(h.ctx.session, { interrupt: () => Effect.sync(() => {
        attempts++
        const worker = h.sessions.get(sid)!
        if (change === "different parent") worker.parentID = "ses_other"
        if (change === "new execution") worker.time = { busy: DateTime.makeUnsafe(Date.now() + 100) }
        if (change === "idle") worker.time = { busy, idle: DateTime.makeUnsafe(Date.now() + 100) }
        return { interrupted: change !== "persistent refusal" && attempts > 1 }
      }) })
      for (let i = 0; i < 6; i++) await idle(m.sessionID)
      const after = await read(m.id)
      assert.equal(after.status, "idle")
      assert.equal(after.nodes[0].status, "cancelled")
      assert.equal(after.runs[0].status, "failed")
      assert.equal(attempts, change === "same execution" || change === "persistent refusal" ? 2 : 1)
      assert.equal(h.automations.size, 1)
    } finally { await h.dispose() }
  })
}

for (const failures of [1, 2]) it(`settles an overdue quota after unavailable activity reads (${failures})`, async () => {
  const { h } = await setup({ now: Date.now })
  const m = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
  const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
  try {
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, message: "Busy" } })
    await waitUntil(() => stored().autonomy.phase === "quota")
  } finally { await h.dispose() }
  stored().autonomy.retryAt = Date.now() - 1
  let reads = 0
  const next = await createMockPluginHarness({ autonomous: true, now: Date.now, storageData: h.storageData, sessions: h.sessions,
    reconcileRetryDelayMs: 10, failSessionGet: id => id === m.sessionID && ++reads <= failures })
  try {
    await waitUntil(() => stored().status !== "running" || next.prompts.length > 0, 6500)
    if (failures === 1) {
      assert.equal(stored().autonomy.phase, "working")
      assert.equal(next.prompts.length, 1)
      assert.equal(stored().runs.length, 1)
      return
    }
    assert.equal(reads, 2)
    assert.equal(stored().status, "idle")
    assert.equal(stored().runs[0].status, "failed")
    assert.equal(next.prompts.length, 0)
    assert.equal(next.automations.size, 1)
    const tick = await next.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: calendarRule.id }, m.sessionID)
    assert.equal(tick.outcome, "fired")
    assert.equal(next.prompts.length, 1)
  } finally { await next.dispose() }
})

for (const stage of ["ready", "transient", "second hook", "session read", "persistent", "one time", "child",
  "peer", "lost receipt", "paused", "new deadline", "busy again", "stalled"]) {
  it(`rechecks an overdue quota after the busy execution returns to idle (${stage})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, create, idle } = await setup({ now })
    const parentID = stage === "child" ? (await create()).id : undefined
    const scheduled = stage !== "one time"
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID,
      start: true, schedules: scheduled ? [calendarRule] : [] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    try {
      if (stage === "stalled") for (let i = 0; i < 5; i++) await idle(sessionID)
      await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
      await waitUntil(() => stored().autonomy.phase === "quota")
    } finally { await h.dispose() }
    const before = structuredClone(stored())
    time = before.autonomy.retryAt
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(now()) }
    let reads = 0, activity = 0, writes = 0, deliveries = 0
    const persistent = stage === "persistent" || stage === "one time"
    const competing = stage === "peer" || stage === "lost receipt"
    const failures = persistent || competing ? 4 : stage === "ready" || stage === "session read" ? 0 : 2
    const reload = () => createMockPluginHarness({ autonomous: true, sessions: h.sessions, storageData: h.storageData,
      now, reconcileRetryDelayMs: 40,
      failSynthetic: () => { deliveries++; return false },
      failStorageSet: key => stage === "lost receipt" && deliveries > 0 && key.endsWith("/" + id) && ++writes <= 2,
      failSessionGet: sid => sid === sessionID && ++activity > 1 && stage === "session read" && activity <= 3,
      failGoalRead: sid => sid === sessionID && ++reads <= failures })
    const next = await reload()
    const peers = [next]
    const sent = () => peers.flatMap(p => p.prompts.filter(row => row.sessionID === sessionID))
    const hook = (host = next) => Effect.runPromise(host.idleHooks[0]!({ sessionID, background: [] }))
    try {
      if (competing) peers.push(await reload())
      await waitUntil(() => activity >= peers.length && peers.every(p => p.automations.size === Number(scheduled)))
      await setImmediate()
      assert.equal(sent().length, 0)
      for (const host of peers) await hook(host)
      if (stage !== "ready") {
        assert.equal(reads, stage === "session read" ? 0 : 2 * peers.length)
        assert.equal(stored().autonomy.phase, "quota")
        assert.equal(stored().autonomy.turns, before.autonomy.turns)
        assert.equal(sent().length, 0)
      }
      session.time!.idle = DateTime.makeUnsafe(now())
      session.outcome = "succeeded"
      await next.emitSessionIdle(sessionID)
      if (stage === "paused") await next.callRpc("control", { missionID: id, action: "pause", graceful: true })
      if (stage === "new deadline") await next.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
      if (stage === "busy again") session.time = { busy: DateTime.makeUnsafe(now()) }
      if (stage === "second hook") {
        await hook()
        assert.equal(reads, 2)
        assert.equal(sent().length, 0)
      }
      if (stage === "paused" || stage === "new deadline" || stage === "busy again") {
        await new Promise(resolve => setTimeout(resolve, 95))
        assert.equal(sent().length, 0)
        assert.equal(reads, 2)
        if (stage === "paused") return assert.equal(stored().status, "paused")
        if (stage === "new deadline") return assert.ok(stored().autonomy.retryAt > time)
        await hook()
      }
      await waitUntil(() => stored().status !== "running" || stored().autonomy.phase === "working", 600)
      assert.equal(stored().runs[0].id, before.runs[0].id)
      assert.equal(stored().autonomy.attempts, 1)
      assert.equal(stored().autonomy.retryAt, undefined)
      if (persistent || stage === "stalled") {
        assert.equal(sent().length, 0)
        assert.equal(reads, persistent ? 4 : 3)
        assert.equal(stored().status, scheduled ? "idle" : "paused")
        assert.equal(stored().autonomy.phase, persistent ? "error" : "stalled")
        if (scheduled) {
          assert.equal(stored().runs[0].status, "failed")
          const tick = await next.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
          assert.equal(tick.outcome, "fired")
          assert.equal(sent().length, 1)
        }
      } else {
        if (competing) await new Promise(resolve => setTimeout(resolve, 95))
        if (stage === "lost receipt") assert.ok(writes > 2)
        assert.equal(reads, failures + 1)
        assert.equal(sent().length, 1)
        assert.equal(stored().autonomy.turns, 1)
        assert.equal(stored().autonomy.phase, "working")
      }
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const timing of ["before hook", "between", "after publication", "reload before deadline", "reload after deadline",
  "peers", "fallback", "read failed", "child", "old background", "later quota", "new deadline", "new turn",
  "new pass", "new execution", "paused", "interrupt"]) {
  it(`settles only the quota deadline that observed a busy execution (${timing})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, create, idle } = await setup({ now })
    const parentID = timing === "child" ? (await create()).id : undefined
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID,
      start: true, schedules: [calendarRule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const session = h.sessions.get(sessionID)!
    const quota = (host: typeof h) => host.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
    try {
      await idle(sessionID)
      if (timing === "old background") {
        await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [{ sessionID, kind: "shell" }] }))
      }
      await quota(h)
      await waitUntil(() => stored().autonomy.phase === "quota")
    } finally { await h.dispose() }
    const runID = stored().runs[0].id
    const deadline = stored().autonomy.retryAt
    time = deadline - 120
    session.time = { busy: DateTime.makeUnsafe(now()) }
    let reads = 0
    const peers: (typeof h)[] = []
    const reload = async () => {
      const peer = await createMockPluginHarness({ autonomous: true, sessions: h.sessions, storageData: h.storageData, now,
        failSessionGet: sid => sid === sessionID && ++reads === 2 && timing === "read failed" })
      peers.push(peer)
      await waitUntil(() => peer.automations.size === 1)
      return peer
    }
    const hook = (host: typeof h) => Effect.runPromise(host.idleHooks[0]!({ sessionID, background: [] }))
    const sent = () => peers.flatMap(p => p.prompts.filter(row => row.sessionID === sessionID))
    const publish = async (host: typeof h) => {
      session.time!.idle = DateTime.makeUnsafe(now())
      session.outcome = "succeeded"
      if (timing !== "fallback") await host.emitSessionIdle(sessionID)
    }
    try {
      let peer = await reload()
      if (timing === "peers") await reload()
      if (timing !== "before hook") await hook(peer)
      if (timing === "after publication") await publish(peer)
      assert.equal(sent().length, 0)
      time = deadline
      if (timing === "reload before deadline") {
        await peer.dispose()
        peer = await reload()
      }
      await waitUntil(() => reads >= (timing === "peers" ? 2 : 1), 600)
      await setImmediate()
      if (timing === "reload after deadline") {
        await peer.dispose()
        peer = await reload()
        await waitUntil(() => reads >= 2, 600)
      }
      if (timing === "before hook") await hook(peer)
      if (timing === "paused") await peer.callRpc("control", { missionID: id, action: "pause", graceful: true })
      if (timing === "interrupt") await peer.emitUserInterrupt(sessionID)
      if (timing === "new deadline") await quota(peer)
      if (timing === "later quota") stored().autonomy.retryAt = deadline - 1
      if (timing === "new pass") stored().runs[0].id = "replacement"
      if (timing === "new turn") stored().autonomy.turns++
      if (timing === "new execution") session.time = { busy: DateTime.makeUnsafe(now()) }
      if (timing !== "after publication") await publish(peer)
      if (timing === "peers") await publish(peers[1]!)
      if (timing.startsWith("new ") || timing === "later quota" || timing === "paused" || timing === "interrupt") {
        await new Promise(resolve => setTimeout(resolve, 70))
        assert.equal(sent().length, 0)
        if (timing === "new deadline") assert.ok(stored().autonomy.retryAt > deadline)
        if (timing === "paused" || timing === "interrupt") assert.equal(stored().status, "paused")
        return
      }
      await waitUntil(() => stored().autonomy.phase === "working", 600)
      await peer.emitSessionIdle(sessionID)
      await new Promise(resolve => setTimeout(resolve, 55))
      assert.deepEqual(sent().map(p => (p as any).metadata), [{ missionID: id, runID, turn: 2 }])
      assert.equal(stored().autonomy.retryAt, undefined)
      assert.equal(stored().autonomy.attempts, 1)
      assert.equal(stored().autonomy.turns, 2)
      await peer.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      const tick = await peer.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      assert.equal(tick.outcome, "fired")
      assert.notEqual(tick.runID, runID)
    } finally { for (const host of peers) await host.dispose() }
  })
}

for (const fault of ["lost reservation reply", "restore refused"]) {
  it(`repairs a child quota reservation without replaying delivery (${fault})`, async () => {
    const { h, create } = await setup({ now: Date.now })
    const parent = await create()
    const { sessionID, id } = await h.callRpc("create", { title: "Check", objective: "Verify",
      parentID: parent.id, start: true, schedules: [calendarRule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    try {
      await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429, message: "Busy" } })
      await waitUntil(() => stored().autonomy.phase === "quota")
    } finally { await h.dispose() }
    let failed = false, checks = 0
    stored().autonomy.retryAt = Date.now() + 50
    const options = { autonomous: true, now: Date.now, storageData: h.storageData, sessions: h.sessions, reconcileRetryDelayMs: 10 }
    const active = await createMockPluginHarness({ ...options,
      failGoalRead: sid => sid === sessionID && fault === "restore refused" && ++checks <= 2 })
    try {
      const { set } = active.ctx.storage
      Object.assign(active.ctx.storage, { set: (...args: Parameters<typeof set>) => {
        const phase = (args[1] as any)?.autonomy?.phase
        if (failed || !args[0].endsWith(`/${id}`) || (fault === "restore refused" ? !checks || phase !== "quota" : phase !== "working")) return set(...args)
        failed = true
        const error = Effect.fail(new Error("receipt unavailable"))
        return fault === "restore refused" ? error : set(...args).pipe(Effect.andThen(error))
      } })
      await waitUntil(() => failed && active.prompts.some(p => p.sessionID === sessionID), 700)
      const peer = await createMockPluginHarness(options)
      try {
        await waitUntil(() => peer.automations.size === 1)
        await setImmediate()
        assert.equal(stored().autonomy.turns, 1)
        assert.equal(stored().autonomy.retryAt, undefined)
        assert.equal([...active.prompts, ...peer.prompts].filter(p => p.sessionID === sessionID).length, 1)
      } finally { await peer.dispose() }
    } finally { await active.dispose() }
  })
}

for (const mode of ["none", "one write", "two writes", "another Location", "edited", "later idle", "child notice", "accounted"]) {
  it(`recovers an accepted ordinary continuation without another delivery (${mode})`, async () => {
    let now = Date.now(), writes = 0, deliveries = 0, armed = false
    const failures = mode === "none" ? 0 : mode === "one write" ? 1 : 2
    const options = { autonomous: true, now: () => ++now,
      failSynthetic: () => { deliveries++; return false },
      failStorageSet: (key: string) => armed && deliveries === 1 && key.endsWith(`/${id}`) && ++writes <= failures }
    const { h, idle } = await setup(options)
    const { id, sessionID, runs } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const reload = () => createMockPluginHarness({ ...options, storageData: h.storageData, sessions: h.sessions })
    const peers = [h]
    try {
      const session = h.sessions.get(sessionID)!
      if (mode === "child notice") {
        const child = await h.callRpc("create", { title: "Child", objective: "Verify", parentID: id })
        await idle(sessionID)
        armed = true
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID).catch(() => undefined)
      } else {
        session.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
        armed = true
        await idle(sessionID)
      }
      assert.equal(deliveries, 1)
      if (failures === 2) {
        assert.equal(writes, 2)
        assert.equal(stored().autonomy.turns, 0)
      }
      if (mode === "edited") await h.callRpc("update", { missionID: id, title: "Updated" })
      if (mode === "accounted") {
        await h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
          tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
        await waitUntil(() => stored().autonomy.tokens === 10)
      }
      if (mode === "later idle") session.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
      if (mode !== "another Location") await h.dispose()
      const next = await reload()
      peers.push(next)
      await waitUntil(() => next.automations.size === 1 && stored().autonomy.turns > 0, 700)
      await setImmediate()
      const expected = mode === "later idle" ? 2 : 1
      assert.equal(deliveries, expected)
      assert.equal(stored().autonomy.turns, expected)
      assert.equal(stored().autonomy.stalls, expected - 1)
      assert.ok(stored().autonomy.progress)
      if (mode === "accounted") assert.deepEqual([stored().autonomy.tokens, stored().autonomy.cost], [10, 0.1])
      assert.equal(stored().autonomy.phase, "working")
      assert.equal(stored().runs[0].id, runs[0].id)
      const turns = peers.flatMap(p => p.prompts.map(row => (row as any).metadata?.turn).filter(Boolean))
      assert.deepEqual(turns, expected === 1 ? [1] : [1, 2])
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const stage of ["busy", "one write", "two writes", "reload", "idle before repair"]) {
  it(`two quota timers deliver once despite a lost write (${stage})`, async () => {
    const { h, create } = await setup({ now: Date.now })
    const m = await create()
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    try {
      await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, message: "Busy" } })
      await waitUntil(() => stored().autonomy.phase === "quota")
    } finally { await h.dispose() }
    let deliveries = 0, writes = 0
    const deadline = Date.now() + 120
    stored().autonomy.retryAt = deadline
    const options: MockHarnessOptions = {
      autonomous: true, storageData: h.storageData, sessions: h.sessions, now: Date.now,
      failSynthetic: () => {
        if (stage === "busy") h.sessions.get(m.sessionID)!.time = { busy: DateTime.makeUnsafe(Date.now()) }
        deliveries++
        return false
      },
      failStorageSet: key => deliveries > 0 && key.endsWith(`/${m.id}`) && ++writes <= (stage === "one write" ? 1 : 2),
    }
    const a = await createMockPluginHarness(options)
    if (stage === "reload" || stage === "idle before repair") {
      try {
        await waitUntil(() => writes === 2)
        if (stage === "idle before repair") await Effect.runPromise(a.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
      } finally { await a.dispose() }
    }
    const b = await createMockPluginHarness(options)
    try {
      await waitUntil(() => writes > 0 && Date.now() > deadline + 60)
      assert.equal(deliveries, stage === "idle before repair" ? 2 : 1)
      assert.equal(stored().autonomy.phase, "working")
      assert.equal(stored().autonomy.turns, deliveries)
    } finally { await a.dispose(); await b.dispose() }
  })
}

for (const stage of ["failure", "quota", "inactivity", "earlier", "later", "replacement", "paused", "persistent"]) {
  it(`recovers a terminal after three failed session reads (${stage})`, async () => {
    let time = Date.now(), reads = 0, armed = false
    const now = () => ++time
    const { h, read } = await setup({ now, reconcileRetryDelayMs: 35,
      failSessionGet: () => armed && (++reads <= 3 || stage === "persistent") })
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const session = h.sessions.get(sessionID)!
      const prior = DateTime.makeUnsafe(now())
      const { runID } = await tick()
      session.time = { busy: stage === "earlier" ? prior : DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      session.outcome = stage === "inactivity" ? "interrupted" : "failed"
      armed = true
      if (stage === "inactivity") await h.emitSessionEvent("session.execution.interrupted", { sessionID, reason: stage })
      else await h.emitSessionEvent("session.execution.failed", { sessionID, error: {
        status: stage === "quota" ? 429 : 400, message: "Provider rejected",
      } })
      await waitUntil(() => reads === 3)
      if (stage === "later") session.time = { busy: DateTime.makeUnsafe(now()) }
      if (stage === "replacement") {
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        assert.equal((await tick()).outcome, "fired")
      }
      if (stage === "paused") await h.callRpc("control", { missionID: id, action: "pause", graceful: true })
      if (["failure", "quota", "inactivity"].includes(stage)) {
        await waitUntil(() => stored().autonomy.phase !== "working", 700)
        const doc = await read(id)
        assert.equal(doc.runs[0].id, runID)
        if (stage === "quota") {
          assert.equal(doc.autonomy.phase, "quota")
          assert.equal(doc.autonomy.attempts, 1)
          assert.equal(h.prompts.length, 1)
        } else {
          assert.equal(doc.status, "idle")
          assert.equal(doc.runs[0].status, "failed")
          assert.match(doc.runs[0].summary, stage === "failure" ? /Provider rejected/ : /inactivity/)
          assert.equal((await tick()).outcome, "fired")
        }
      } else {
        await new Promise(resolve => setTimeout(resolve, 155))
        assert.equal(stored().status, stage === "paused" ? "paused" : "running")
        assert.equal(stored().runs.at(-1).status, "running")
        assert.equal(stored().autonomy.turns, 0)
        if (stage === "persistent") assert.ok(reads <= 5)
      }
    } finally { await h.dispose() }
  })
}

it("recovers from a transient storage write error after quota retry delivery without duplicating an active retry on reload", async () => {
  let failWrite = false
  let now = Date.now()
  const h = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => now,
    failStorageSet: () => failWrite,
  })
  try {
    const m = await h.callRpc("create", { title: "Quota", objective: "Check" })
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, type: "provider.quota", message: "Busy" } })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    await waitUntil(() => stored()?.autonomy?.phase === "quota")
    // Force an immediate cooldown timer on a replacement harness, then fail the post-synthetic save.
    stored().autonomy.retryAt = now - 1
    await h.dispose()
    const reloaded = await createMockPluginHarness({
      autonomous: true,
      storageData: h.storageData,
      sessions: h.sessions,
      now: () => now,
      failStorageSet: () => failWrite,
    })
    try {
      failWrite = true
      await waitUntil(() => reloaded.prompts.length === 1)
      await new Promise(resolve => setTimeout(resolve, 25))
      assert.equal((await reloaded.callRpc("document", { missionID: m.id })).mission.autonomy.phase, "quota")
      failWrite = false
      // Reload while the delivered retry is still busy executing: must not send a duplicate retry.
      h.sessions.get(m.sessionID)!.time = { busy: DateTime.makeUnsafe(now) }
      await reloaded.dispose()
      const reloadedBusy = await createMockPluginHarness({
        autonomous: true,
        storageData: h.storageData,
        sessions: h.sessions,
        now: () => now,
      })
      try {
        await new Promise(resolve => setTimeout(resolve, 25))
        assert.equal(reloadedBusy.prompts.length, 0)
        // Once the executing retry goes idle, idle() advances cleanly out of quota.
        await Effect.runPromise(reloadedBusy.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
        const after = (await reloadedBusy.callRpc("document", { missionID: m.id })).mission
        assert.equal(after.autonomy.phase, "working")
        assert.equal(reloadedBusy.prompts.length, 1)
      } finally { await reloadedBusy.dispose() }
    } finally { await reloaded.dispose() }
  } finally { await h.dispose() }
})
