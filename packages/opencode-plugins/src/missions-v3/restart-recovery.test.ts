import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime as Time, Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { missionDocKey } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, waitUntil, type MockHarnessOptions } from "./test-harness"

const brief = { title: "Check", objective: "Verify" }

async function fixture(kind: "queued" | "repair" | "window" | "confirmed", options: MockHarnessOptions, interrupted = false) {
  let t = 1_760_000_000_000, missing = false
  const now = () => ++t
  const first = await createMockPluginHarness({
    now, skipStartupReconcile: true, failGoalRead: () => { const fail = missing; missing = false; return fail },
  })
  const { storageData, goals } = first
  const m = await first.callRpc("create", { ...brief, profiles: { coordinator: { agent: "build" } } })
  const sid: string = m.sessionID
  const child = await first.callRpc("create", { ...brief, parentID: m.id })
  try {
    const reply = await first.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
    assert.equal(reply.waitingForChildren, true)
    const command = first.ctx.session.command
    Object.assign(first.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== "resume" || kind === "confirmed" ? command(i) : kind === "queued" ? Effect.void
        : command(i).pipe(Effect.andThen(Effect.sync(() => { missing = kind === "window" })),
          Effect.andThen(Effect.fail(new Error("synthetic refused")))),
      context: () => Effect.fail(new Error("unavailable")),
    })
    const result = await first.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
    assert.equal(result.notifiedParent, kind === "queued" || kind === "confirmed")
    if (interrupted) {
      const count = first.rpcEvents.length
      await first.emitUserInterrupt(sid)
      await waitUntil(() => first.rpcEvents.length > count)
    }
  } finally { await first.dispose() }

  const h = await createMockPluginHarness({ ...options, now, goals, storageData, skipStartupReconcile: true })
  for (const [id, info] of first.sessions) h.sessions.set(id, info)
  const kv = h.ctx.storage
  const store = new MissionStoreV3({
    get: key => Effect.runPromise(kv.get(key)),
    set: (key, value) => Effect.runPromise(kv.set(key, value)),
    remove: key => Effect.runPromise(kv.remove(key)),
    scan: input => Effect.runPromise(kv.scan(input)),
  }, m.projectID, m.projectCanonical, now)
  if (kind === "queued") {
    const doc = (await h.callRpc("document", { missionID: m.id })).mission
    doc.goal.childWait.queuedIn = "previous-daemon"
    storageData.set(missionDocKey(store.projectToken, m.id), doc)
  }
  const pause = { ...goals.get(sid)!, status: "paused" as const, reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() }
  goals.set(sid, pause)
  const runtime = new MissionRuntimeV3(h.ctx, store, { now })
  const recover = () => runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
  return { h, sid, pause, recover, child, read: () => store.get(m.id), now, missionID: m.id }
}

for (const fault of ["confirmation", "session", "profile", "last goal", "persistent"]) {
  it(`retries a missing restart verification within the startup budget (${fault})`, async () => {
    let restoring = false, reads = 0, sessions = 0
    const { h, recover, sid, read } = await fixture("queued", {
      failGoalRead: () => {
        if (!restoring) return false
        reads++
        return fault === "confirmation" && reads === 2 || fault === "last goal" && reads === 3
      },
      failSessionGet: () => {
        if (!restoring) return false
        sessions++
        return fault === "persistent" || fault === "session" && sessions === 1 || fault === "profile" && sessions === 2
      },
    })
    try {
      restoring = true
      const persistent = fault === "persistent"
      assert.equal(await recover(), persistent ? 0 : 1)
      assert.equal(h.goals.get(sid)?.status, persistent ? "paused" : "active")
      assert.equal((await read())?.goal?.restartResumes, persistent ? 0 : 1)
      if (persistent) assert.equal(sessions, 3)
      else {
        assert.ok(sessions >= (fault === "profile" ? 4 : fault === "session" ? 3 : 2))
        assert.equal(await recover(), 0)
      }
      assert.equal(h.commands.length, persistent ? 0 : 1)
    } finally { await h.dispose() }
  })
}

for (const kind of ["queued", "repair", "window"] as const) for (const lost of [false, true]) {
  for (const delivered of [false, true]) it(`confirms restart delivery (${kind}, lost read: ${lost}, delivered: ${delivered})`, async () => {
    let missing = false, checks = 0
    const { h, sid, recover, read, child } = await fixture(kind, {
      failGoalRead: () => { const once = missing; missing = false; return once },
    })
    try {
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => command(i).pipe(
          Effect.andThen(Effect.sync(() => { missing = lost })), Effect.andThen(Effect.fail(new Error("synthetic refused")))),
        context: () => Effect.sync(() => {
          checks++
          const active = h.goals.get(sid)!
          return delivered ? [{ type: "synthetic", metadata: { goalID: active.id }, time: { created: Time.makeUnsafe(active.updatedAt) } }] : []
        }),
      })
      await recover()
      await h.emitGoalChanged(sid, h.goals.get(sid)!)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      await recover()
      const doc = await read()
      assert.ok(checks > 0)
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.equal(doc?.goal?.status, "active")
      assert.equal(doc?.goal?.childWait, undefined)
      assert.equal(doc?.goal?.childResult, child.id)
      assert.equal(doc?.goal?.restartResumes, 1)
      assert.equal(h.prompts.length, delivered ? 0 : 1)
      assert.deepEqual(h.commands.map(c => c.text), ["resume"])
    } finally { await h.dispose() }
  })
}

it("retains the restart delivery when the native context is temporarily unavailable", async () => {
  const { h, sid, recover, read } = await fixture("queued", {})
  try {
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.andThen(Effect.fail(new Error("lost")))),
      context: () => Effect.fail(new Error("offline")),
    })
    await recover()
    assert.ok((await read())?.goal?.childWait)
    assert.equal(h.prompts.length, 0)
    Object.assign(h.ctx.session, { context: () => Effect.succeed([]) })
    await recover()
    assert.equal((await read())?.goal?.childWait, undefined)
    assert.deepEqual(h.prompts.map(msg => msg.sessionID), [sid])
    assert.deepEqual(h.commands.map(c => c.text), ["resume"])
  } finally { await h.dispose() }
})

for (const mode of ["missing", "delivered", "interrupted", "replacement", "later activation"]) {
  it(`rechecks a confirmed wake only on a legitimate tick (${mode})`, async () => {
    const { h, sid, recover, read, missionID, now } = await fixture("confirmed", {})
    try {
      await h.callRpc("update", { missionID, schedules: [
        { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1h" } },
      ] })
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.andThen(Effect.fail(new Error("lost")))),
        context: () => Effect.fail(new Error("offline")),
      })
      await recover()
      const before = (await read())!
      const active = h.goals.get(sid)!
      assert.equal(before.goal?.childWait?.resumeAt, active.updatedAt)
      assert.equal(before.goal?.status, "active")
      if (mode === "interrupted") {
        const events = h.rpcEvents.length
        await h.emitUserInterrupt(sid)
        await waitUntil(() => h.rpcEvents.length > events)
      }
      if (mode === "replacement") h.goals.set(sid, { ...active, id: "replacement" })
      if (mode === "later activation") h.goals.set(sid, { ...active, updatedAt: now() })
      let checks = 0
      Object.assign(h.ctx.session, { context: () => Effect.sync(() => {
        checks++
        return mode === "delivered" ? [
          { type: "synthetic", metadata: { goalID: active.id }, time: { created: Time.makeUnsafe(active.updatedAt) } },
        ] : []
      }) })
      const id = before.schedules[0]!.automationID!
      const args = (h.automations.get(id)!.action as { args: Record<string, unknown> }).args
      const tick = (origin: string) => h.callTool("codenomad_mission_tick", args, sid, origin)
      assert.equal((await tick("aut_obsolete")).outcome, "skipped")
      assert.equal(checks, 0)
      assert.equal((await tick(id)).reason, "already-running")
      assert.equal((await tick(id)).reason, "already-running")
      const eligible = mode === "missing" || mode === "delivered"
      const after = await read()
      assert.equal(checks, eligible ? 1 : 0)
      assert.equal(!!after?.goal?.childWait, !eligible)
      assert.deepEqual(after?.runs, before.runs)
      assert.equal(h.prompts.length, mode === "missing" ? 1 : 0)
      assert.deepEqual(h.commands.map(c => c.text), ["resume"])
    } finally { await h.dispose() }
  })
}

for (const kind of ["queued", "confirmed"] as const) for (const activated of [true, false]) {
  it(`recovers a refused restart after the read budget is exhausted (${kind}, activated: ${activated})`, async () => {
    let offline = false
    const { h, sid, recover, read, child } = await fixture(kind, { failGoalRead: () => offline })
    try {
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => (activated ? command(i) : Effect.void).pipe(
          Effect.andThen(Effect.sync(() => { offline = true })), Effect.andThen(Effect.fail(new Error("lost")))),
      })
      await recover()
      assert.ok((await read())?.goal?.childWait)
      assert.equal(h.prompts.length, 0)
      offline = false
      Object.assign(h.ctx.session, { command })
      await recover()
      await recover()
      const doc = await read()
      assert.equal(doc?.goal?.childWait, undefined)
      assert.equal(doc?.goal?.childResult, child.id)
      assert.equal(doc?.goal?.restartResumes, 1)
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.equal(h.prompts.length, activated ? 1 : 0)
      assert.deepEqual(h.commands.map(c => c.text), ["resume"])
    } finally { await h.dispose() }
  })
}

it("keeps the retry bound when an unavailable session check echoes idle", async () => {
  const { h, sid, recover, missionID } = await fixture("queued", {})
  try {
    await h.callRpc("update", { missionID, schedules: [
      { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1h" } },
    ] })
    let checks = 0
    Object.assign(h.ctx.session, {
      get: () => Effect.promise(async () => {
        if (++checks <= 5) await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      }).pipe(Effect.andThen(Effect.fail(new Error("offline")))),
    })
    assert.equal(await recover(), 0)
    assert.equal(checks, 3)
    assert.deepEqual(h.commands, [])
  } finally { await h.dispose() }
})

for (const scheduled of [false, true]) for (const loss of ["none", "first", "all"]) {
  it(`retains the child result through refusals before and after activation (scheduled: ${scheduled}, loss: ${loss})`, async () => {
    let missing = false, restored = false, attempts = 0, checks = 0
    const { h, sid, pause, recover, read, child, missionID } = await fixture("confirmed", {
      failGoalRead: () => { const once = missing; missing = false; return once },
    })
    try {
      if (scheduled) await h.callRpc("update", { missionID, schedules: [
        { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1h" } },
      ] })
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => {
          if (i.text !== "resume") return command(i)
          attempts++
          return (restored ? command(i) : Effect.void).pipe(
            Effect.andThen(Effect.sync(() => { missing = loss === "all" || (loss === "first" && attempts === 1) })),
            Effect.andThen(Effect.fail(new Error("refused"))),
          )
        },
        context: () => Effect.sync(() => { checks++; return [] }),
      })
      await recover()
      const before = await read()
      assert.equal(before?.goal?.childResult, child.id)
      assert.equal(before?.goal?.status, "paused")
      assert.equal(before?.goal?.restartResumes, 0)
      assert.equal(h.goals.get(sid)?.status, "paused")
      assert.equal(checks, 0)
      assert.equal(h.prompts.length, 0)
      assert.equal(attempts, loss === "all" ? 3 : loss === "first" ? 2 : 1)
      restored = true
      if (scheduled) {
        const id = before!.schedules[0]!.automationID!
        const args = (h.automations.get(id)!.action as { args: Record<string, unknown> }).args
        const result = await h.callTool("codenomad_mission_tick", args, sid, id)
        assert.equal(result.reason, "already-running")
      } else await h.emitGoalChanged(sid, pause)
      await recover()
      const after = await read()
      assert.deepEqual(after?.runs, before?.runs)
      assert.equal(after?.goal?.status, "active")
      assert.equal(after?.goal?.restartResumes, 1)
      assert.equal(after?.goal?.childResult, child.id)
      assert.equal(after?.goal?.childWait, undefined)
      assert.equal(checks, 1)
      assert.deepEqual(h.prompts.map(msg => msg.sessionID), [sid])
    } finally { await h.dispose() }
  })
}

for (const missing of [false, true]) for (const change of ["replacement", "user pause", "manual activation"]) {
  it(`rejects a later ${change} after a refused restart (lost read: ${missing})`, async () => {
    let fail = false, checks = 0, attempts = 0
    const { h, sid, pause, recover, read, now } = await fixture("confirmed", {
      failGoalRead: () => { const once = fail; fail = false; return once },
    })
    try {
      Object.assign(h.ctx.session, {
        command: () => Effect.sync(() => { attempts++; fail = missing }).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
        context: () => Effect.sync(() => { checks++; return [] }),
      })
      await recover()
      const before = attempts
      h.goals.set(sid, {
        ...pause, updatedAt: now(),
        ...(change === "replacement" ? { id: "another" } : {}),
        ...(change === "user pause" ? { reason: "Paused by the user" } : {}),
        ...(change === "manual activation" ? { status: "active" as const, reason: undefined } : {}),
      })
      await recover()
      assert.equal(attempts, before)
      assert.equal((await read())?.goal?.restartResumes, 0)
      assert.equal(checks, 0)
      assert.deepEqual(h.prompts, [])
    } finally { await h.dispose() }
  })
}

for (const change of ["replacement", "user pause", "different boot", "different timestamp"]) {
  it(`rechecks the exact restart pause after switching the coordinator profile (${change})`, async () => {
    const { h, sid, recover, pause, now, read } = await fixture("queued", {})
    try {
      h.sessions.get(sid)!.agent = "other"
      let switched = false
      Object.assign(h.ctx.session, {
        switchAgent: () => Effect.sync(() => {
          switched = true
          h.goals.set(sid, {
            ...pause,
            ...(change === "replacement" ? { id: "another" } : {}),
            ...(change === "user pause" ? { reason: "Paused by the user" } : {}),
            ...(change === "different boot" ? { boot: "another-boot" } : {}),
            ...(change === "different timestamp" ? { updatedAt: now() } : {}),
          })
        }),
      })
      await recover()
      assert.equal(switched, true)
      assert.deepEqual(h.commands, [])
      assert.equal(h.goals.get(sid)?.status, "paused")
      assert.equal((await read())?.goal?.restartResumes, 0)
    } finally { await h.dispose() }
  })
}

for (const kind of ["repair", "window"] as const) for (const mode of ["resume", "interrupted", "replacement", "manual", "stale"]) {
  it(`recovers only the activated child wake on restart (${kind}, ${mode})`, async () => {
    const { h, sid, pause, recover, child, read } = await fixture(kind, {}, mode === "interrupted")
    try {
      if (mode === "replacement") h.goals.set(sid, { ...pause, id: "replacement" })
      if (mode === "manual") h.goals.set(sid, { ...pause, reason: "Paused by the user" })
      const before = await read()
      if (mode === "stale") h.goals.set(sid, { ...pause, updatedAt: before!.goal!.childWait!.pausedAt! })
      assert.equal(await recover(), mode === "resume" ? 1 : 0)
      assert.equal(await recover(), 0)
      const after = await read()
      assert.deepEqual(after?.runs, before?.runs)
      assert.equal(after?.goal?.childResult, child.id)
      assert.equal(!!after?.goal?.childWait, mode !== "resume")
      assert.deepEqual(h.commands.map(c => c.text), mode === "resume" ? ["resume"] : [])
      assert.deepEqual(h.prompts, [])
    } finally { await h.dispose() }
  })
}
