import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON } from "./runtime"
import { withMissionLifecycleLock } from "./runtime-locks"
import { missionDocKey, projectTokenFor } from "./schema"
import { waitUntil, type MockHarness } from "./test-harness"
import { brief, daily, finish, idle, pair, read, wait } from "./test-coordination"

// Inject after startup, so the first failed read belongs to the event itself.
function loseEventRead(h: MockHarness, sid: string, retry?: () => Promise<void>) {
  const { get } = h.ctx.session
  let reads = 0
  Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
    if (input.sessionID !== sid) return get(input)
    if (++reads === 1) return Effect.fail(new Error("session unavailable"))
    if (reads === 2 && retry) return Effect.promise(retry).pipe(Effect.andThen(get(input)))
    return get(input)
  } })
  return () => reads
}

for (const [directory, fault] of [
  ["/repo/demo", "none"], ["/repo/peer", "none"], ["/repo/demo", "one read"], ["/repo/peer", "one read"],
  ["/repo/peer", "link changed"], ["/repo/peer", "pass changed"], ["/repo/peer", "foreign marker"], ["/repo/peer", "new wait"],
] as const) {
  it(`${fault === "none" ? "calendar" : "events"}: recovers an autonomous wait once after the sender closes (${directory}, ${fault})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const sid = "ses_adopted"
    a.sessions.set(sid, { id: sid, title: "Child", projectID: p.projectID, location: { directory: "/repo/demo" } })
    const c = await a.callRpc("create", { ...brief, sessionID: sid, parentID: p.id })
    await idle(a, p.sessionID)
    assert.equal((await read(a, p.id)).autonomy.phase, "children")
    let reconciled = false, clearing = false
    const b = await spawn({ skipStartupReconcile: false, beforeGoalRead: async id => { if (id === sid) reconciled = true } })
    Object.assign(b.ctx.location, { directory })
    await waitUntil(() => reconciled)
    const { command } = a.ctx.session
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.sessionID === sid && i.text === "clear"
        ? command(i).pipe(Effect.tap(() => Effect.sync(() => { clearing = true })), Effect.andThen(Effect.never)) : command(i),
    })
    const report = finish(a, c.sessionID)
    await waitUntil(() => clearing)
    await a.dispose()
    await report
    assert.equal((await read(b, p.id)).autonomy.phase, "children")
    const event = (dir: string) => b.emitSessionEvent("session.tool.success", { sessionID: sid }, dir)
    await event("/other/project")
    await setImmediate()
    assert.equal(b.prompts.length, 0)
    const reads = fault !== "none" && loseEventRead(b, sid, async () => {
      if (fault === "foreign marker") b.sessions.get(sid)!.metadata = { "codenomad.mission": { missionID: "different" } }
      if (fault === "link changed" || fault === "pass changed" || fault === "new wait") {
        const doc = await read(b, fault === "link changed" ? c.id : p.id)
        if (fault === "link changed") doc.parentID = null
        else if (fault === "new wait") doc.autonomy.since++
        else doc.runs.at(-1).id = "replacement"
        b.storageData.set(missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), doc.id), doc)
      }
    })
    await event("/repo/demo")
    if (fault !== "none" && fault !== "one read") {
      await setImmediate()
      assert.equal(reads && reads(), 2)
      assert.equal(b.prompts.length, 0)
      assert.equal((await read(b, p.id)).autonomy.phase, "children")
      return
    }
    await waitUntil(() => b.prompts.length === 1, 650)
    if (reads) assert.equal(reads(), 2)
    await event("/repo/demo")
    await setImmediate()
    assert.deepEqual(b.prompts.map(row => row.sessionID), [p.sessionID])
    assert.equal((await read(b, p.id)).autonomy.turns, 1)
    assert.equal(b.commands.length, 0)
  }, { autonomous: true }))
}

for (const autonomous of [true, false]) for (const mode of ["shared", "changed link", "foreign marker"]) {
  it(`admission: recovers only the awaited migrated child sharing an earlier session (${mode}, autonomous: ${autonomous})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const prior = await a.callRpc("create", { ...brief, parentID: p.id })
    await finish(a, prior.sessionID)
    const sid = "ses_shared"
    a.sessions.set(sid, { id: sid, title: "Current", projectID: p.projectID, location: { directory: "/repo/demo" } })
    const c = await a.callRpc("create", { ...brief, sessionID: sid, parentID: p.id })
    // Migration can retain the same coordinator on historical launches.
    const key = (id: string) => missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), id)
    const history = structuredClone(a.storageData.get(key(prior.id))) as any
    const plan = structuredClone(a.storageData.get(key(p.id))) as any
    history.sessionID = plan.nodes[0].sessionID = sid
    a.storageData.set(key(prior.id), history)
    a.storageData.set(key(p.id), plan)
    if (autonomous) await idle(a, p.sessionID)
    else assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
    let reconciled = false, clearing = false
    const b = await spawn({ autonomous, skipStartupReconcile: false, beforeGoalRead: async id => { if (id === sid) reconciled = true } })
    await waitUntil(() => reconciled)
    await setImmediate()
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    const { command } = a.ctx.session
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.sessionID === sid && i.text === "clear"
        ? command(i).pipe(Effect.tap(() => Effect.sync(() => { clearing = true })), Effect.andThen(Effect.never)) : command(i),
    })
    const report = finish(a, sid)
    await waitUntil(() => clearing)
    await a.dispose()
    await report
    const waiting = await read(b, p.id)
    assert.deepEqual(waiting.nodes.map((n: { sessionID: string }) => n.sessionID), [sid, sid])
    assert.deepEqual(autonomous ? waiting.autonomy.waiting : [waiting.goal.childResult], [c.id])
    assert.equal(b.prompts.length, 0)
    const reads = loseEventRead(b, sid, async () => {
      if (mode === "foreign marker") b.sessions.get(sid)!.metadata = { "codenomad.mission": { missionID: prior.id } }
      if (mode === "changed link") {
        const latest = structuredClone(b.storageData.get(key(p.id))) as any
        latest.nodes[1].id = "replacement"
        b.storageData.set(key(p.id), latest)
      }
    })
    const notify = () => b.emitSessionEvent("session.tool.success", { sessionID: sid }, "/repo/demo")
    await notify()
    const deliveries = () => autonomous ? b.prompts.length : b.commands.filter(cmd => cmd.text === "resume").length
    if (mode === "shared") await waitUntil(() => deliveries() === 1, 650)
    await setImmediate()
    assert.equal(reads(), 2)
    if (mode === "shared") await notify()
    await setImmediate()
    assert.equal(deliveries(), Number(mode === "shared"))
    assert.deepEqual(b.storageData.get(key(prior.id)), history)
    if (autonomous) assert.equal((await read(b, p.id)).autonomy.turns, Number(mode === "shared"))
    else assert.equal(b.goals.get(p.sessionID)?.status, mode === "shared" ? "active" : "paused")
  }, { autonomous }))
}

for (const autonomous of [true, false]) for (const move of ["attach", "detach", "change pass", "detach and delete", "reassigned", "changed parent"]) {
  const detaching = move !== "attach" && move !== "change pass"
  const expected = move === "attach" || move === "detach" || move === "detach and delete"
  it(`${["attach", "detach", "change pass"].includes(move) ? "receipts" : "admission"}: a peer revokes the same coordinator through a move (${move}, autonomous: ${autonomous})`, () => pair(async (a, spawn) => {
    const root = await a.callRpc("create", { ...brief, start: false })
    const p = await a.callRpc("create", { ...brief, parentID: detaching ? root.id : null })
    const child = await a.callRpc("create", { ...brief, parentID: p.id })
    if (autonomous) await idle(a, p.sessionID)
    else assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
    const b = await spawn({ autonomous })
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    await a.dispose()
    let moved = false
    loseEventRead(b, p.sessionID, async () => {
      if (move === "change pass") {
        const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
        const next = structuredClone(b.storageData.get(key)) as any
        next.runs.at(-1).id = "replacement"
        b.storageData.set(key, next)
      } else {
        await b.callRpc("update", { missionID: p.id, parentID: move === "attach" ? root.id : null })
        if (detaching && move !== "detach") {
          await b.callRpc("delete", { missionID: root.id, deleteSessions: true })
          if (move === "reassigned") b.sessions.get(p.sessionID)!.metadata = { "codenomad.mission": { missionID: "different" } }
          if (move === "changed parent") {
            const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
            const changed = structuredClone(b.storageData.get(key)) as any
            changed.nativeParentSessionID = "ses_foreign"
            b.storageData.set(key, changed)
          }
        }
      }
      moved = true
    })
    await b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" }, "/repo/demo")
    await waitUntil(() => moved, 600)
    await setImmediate()
    const doc = await read(b, p.id)
    const revoked = autonomous ? doc.autonomy.phase === "interrupted" : !!doc.goal.childWait.interrupted
    assert.equal(revoked, expected)
    if (!expected) return
    assert.equal(doc.runs.at(-1).id, p.runs.at(-1).id)
    if (autonomous) {
      await waitUntil(() => b.interruptedSessions.includes(child.sessionID), 600)
      assert.equal((await read(b, child.id)).status, "paused")
    } else {
      await finish(b, child.sessionID)
      assert.equal(b.goals.get(p.sessionID)?.status, "paused")
      assert.ok(!b.commands.some(c => c.text === "resume"))
    }
    assert.equal(b.prompts.length, 0)
  }, { autonomous }))
}

for (const nested of [false, true]) for (const valid of [true, false]) for (const early of [true, false]) {
  it(`boundary: a peer samples the provisional turn after last detach (nested: ${nested}, valid: ${valid}, early: ${early})`, () => pair(async (a, spawn) => {
    const parentID = nested ? (await a.callRpc("create", { ...brief, start: false })).id : null
    const p = await a.callRpc("create", { ...brief, parentID })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    await idle(a, p.sessionID)
    const b = await spawn({ autonomous: true })
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    const { get } = a.ctx.session
    const sample = async (h: MockHarness) => {
      const { status, autonomy: { phase, turns, stalls, waiting }, runs, nodes } = await read(h, p.id)
      return { status, phase, turns, stalls, waiting, run: runs.at(-1).id, children: nodes.length,
        prompts: a.prompts.length + b.prompts.length }
    }
    const waiting = { status: "running", phase: "children", turns: 0, stalls: 0, waiting: [c.id],
      run: p.runs.at(-1).id, children: 0, prompts: 2 }
    const provisional = { ...waiting, phase: "working", turns: 1, waiting: undefined }
    let observed: Awaited<ReturnType<typeof sample>> | undefined
    let checking = false, released = false, release!: () => void
    const hold = new Promise<void>(resolve => { release = resolve })
    const reads = loseEventRead(b, p.sessionID, async () => {
      observed = await sample(b)
      await hold
      released = true
    })
    Object.assign(a.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
      if (checking || input.sessionID !== p.sessionID) return get(input)
      checking = true
      return Effect.promise(async () => {
        await b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" },
          valid ? "/repo/demo" : "/other/project")
        await waitUntil(() => !!observed, 600)
        if (early) {
          release()
          await setImmediate()
        }
      }).pipe(Effect.andThen(get(input)))
    } })
    try {
      await a.callRpc("update", { missionID: c.id, parentID: null })
      assert.deepEqual(observed, nested ? provisional : waiting)
      assert.equal(released, early)
      assert.ok(reads() >= 2)
      if (!early) assert.deepEqual(await sample(a), waiting)
    } finally { release() }
    const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
    await waitUntil(() => valid ? (a.storageData.get(key) as any).status === "paused" : a.prompts.length + b.prompts.length > 2, 600)
    await setImmediate()
    const saved = await read(a, p.id)
    assert.equal(saved.runs.at(-1).id, p.runs.at(-1).id)
    assert.equal(saved.nodes.length, 0)
    assert.equal(saved.status, valid ? "paused" : "running")
    assert.equal(saved.autonomy.waiting, undefined)
    assert.deepEqual([saved.autonomy.phase, saved.autonomy.turns, saved.autonomy.stalls],
      [valid ? "interrupted" : "working", Number(!valid), 0])
    assert.deepEqual([...a.prompts.slice(2), ...b.prompts].map(row => row.sessionID), valid ? [] : [p.sessionID])
  }, { autonomous: true }))
}

for (const autonomous of [true, false]) for (const valid of [true, false]) {
  it(`identity: detaching the last child during peer interruption verification (valid: ${valid}, autonomous: ${autonomous})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const child = await a.callRpc("create", { ...brief, parentID: p.id })
    if (autonomous) await idle(a, p.sessionID)
    else assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
    const b = await spawn({ autonomous })
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    const deliveries = () => autonomous ? a.prompts.length + b.prompts.length - 2
      : [...a.commands, ...b.commands].filter(c => c.text === "resume").length
    let detached = false, during = -1
    loseEventRead(b, p.sessionID, async () => {
      await a.callRpc("update", { missionID: child.id, parentID: null })
      // Drain the wake scheduled by the detach before rejecting the event.
      await setImmediate()
      await withMissionLifecycleLock(projectTokenFor(p.projectID, p.projectCanonical), p.id, async () => {}, "after-control")
      during = deliveries()
      detached = true
    })
    await b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" },
      valid ? "/repo/demo" : "/other/project")
    await waitUntil(() => detached, 600)
    assert.equal(during, 0)
    if (!valid) await waitUntil(() => deliveries() === 1, 600)
    await setImmediate()
    const saved = await read(b, p.id)
    assert.equal(saved.nodes.length, 0)
    assert.equal(saved.runs.at(-1).id, p.runs.at(-1).id)
    if (autonomous) assert.equal(saved.autonomy.phase, valid ? "interrupted" : "working")
    else assert.equal(b.goals.get(p.sessionID)?.status, valid ? "paused" : "active")
    assert.equal(deliveries(), Number(!valid))
  }, { autonomous }))
}

it("receipts: a peer repairs an unconfirmed root wake after last detach without resending", () => pair(async (a, spawn) => {
  const p = await a.callRpc("create", brief)
  const child = await a.callRpc("create", { ...brief, parentID: p.id })
  await idle(a, p.sessionID)
  const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
  let failures = 0
  const b = await spawn({ autonomous: true, failStorageSet: k => k === key && ++failures <= 2 })
  Object.assign(b.ctx.location, { directory: "/repo/peer" })
  loseEventRead(b, p.sessionID, async () => {
    await a.callRpc("update", { missionID: child.id, parentID: null })
    await setImmediate()
  })
  const foreign = (h: MockHarness) => h.emitSessionEvent("session.execution.interrupted",
    { sessionID: p.sessionID, reason: "user" }, "/other/project")
  await foreign(b)
  await waitUntil(() => failures === 2, 600)
  assert.equal((await read(a, p.id)).autonomy.phase, "children")
  assert.deepEqual(b.prompts.map(row => row.sessionID), [p.sessionID])
  await foreign(a)
  await waitUntil(() => (a.storageData.get(key) as any).autonomy.turns === 1, 600)
  const saved = await read(a, p.id)
  assert.equal(saved.runs.at(-1).id, p.runs.at(-1).id)
  assert.equal(saved.autonomy.phase, "working")
  assert.equal(saved.autonomy.waiting, undefined)
  assert.equal(a.prompts.length + b.prompts.length, 3)
}, { autonomous: true }))

for (const mode of ["survivor", "concurrent report", "foreign marker", "both peers"]) {
  it(`handoff: a verified peer revokes the autonomous child wake once (${mode})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    await idle(a, p.sessionID)
    const b = await spawn({ autonomous: true })
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    if (mode !== "both peers") await a.dispose()
    const interrupt = (directory: string) => b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" }, directory)
    await interrupt("/other/project")
    await setImmediate()
    assert.equal((await read(b, p.id)).autonomy.phase, "children")
    if (mode === "foreign marker") b.sessions.get(p.sessionID)!.metadata = { "codenomad.mission": { missionID: "different" } }
    if (mode === "concurrent report") loseEventRead(b, p.sessionID, async () => { await finish(b, c.sessionID) })
    await interrupt("/repo/demo")
    if (mode === "both peers") await a.emitUserInterrupt(p.sessionID)
    if (mode === "foreign marker") {
      await setImmediate()
      assert.equal((await read(b, p.id)).autonomy.phase, "children")
      return
    }
    await waitUntil(() => [...b.storageData.values()].some(d => (d as any).id === p.id && (d as any).autonomy.phase === "interrupted"), 600)
    if (mode !== "concurrent report") await waitUntil(() => a.interruptedSessions.includes(c.sessionID) || b.interruptedSessions.includes(c.sessionID))
    else assert.equal((await read(b, c.id)).status, "completed")
    const paused = await read(b, p.id)
    await interrupt("/repo/demo")
    await b.emitSessionEvent("session.tool.success", { sessionID: c.sessionID }, "/repo/demo")
    await setImmediate()
    assert.equal((await read(b, p.id)).revision, paused.revision)
    assert.deepEqual([paused.status, paused.autonomy.turns, b.prompts.length, a.prompts.length], ["paused", 0, 0, 2])
    assert.equal([...a.interruptedSessions, ...b.interruptedSessions].filter(id => id === c.sessionID).length,
      mode === "concurrent report" ? 0 : 1)
  }, { autonomous: true }))
}

for (const fault of ["none", "one read", "report during retry", "foreign", "persistent"]) {
  it(`${fault === "none" ? "calendar" : "events"}: a peer honors only a verified cross-directory interruption (${fault})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
    const b = await spawn()
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    await a.dispose()
    const interrupt = (directory: string) => b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" }, directory)
    await interrupt("/other/project")
    await setImmediate()
    assert.ok(!(await read(b, p.id)).goal.childWait.interrupted)
    const reads = fault !== "none" && loseEventRead(b, p.sessionID, async () => {
      if (fault === "report during retry") await finish(b, c.sessionID)
      if (fault === "foreign") b.sessions.get(p.sessionID)!.location = { directory: "/other/project" }
      if (fault === "persistent") throw new Error("still unavailable")
    })
    await interrupt("/repo/demo")
    if (fault === "persistent" || fault === "foreign") {
      await setImmediate()
      assert.equal(reads && reads(), 2)
      assert.ok(!(await read(b, p.id)).goal.childWait.interrupted)
      return
    }
    if (fault === "one read") {
      await setImmediate()
      await finish(b, c.sessionID)
      assert.equal(b.goals.get(p.sessionID)?.status, "paused")
    }
    await waitUntil(() => [...b.storageData.values()].some(d => (d as any)?.goal?.childWait?.interrupted), 600)
    if (fault === "none") await finish(b, c.sessionID)
    assert.equal((await read(b, c.id)).status, "completed")
    assert.equal(b.goals.get(p.sessionID)?.status, "paused")
    assert.equal(b.commands.some(cmd => cmd.text === "resume"), false)
  }))
}

it("calendar: only the owning Location charges an event delivered to both peers", () => pair(async (a, spawn) => {
  const p = await a.callRpc("create", brief)
  const b = await spawn()
  Object.assign(b.ctx.location, { directory: "/repo/peer" })
  const step = { sessionID: p.sessionID, cost: 0.1, tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } }
  for (const host of [a, b]) {
    await Effect.runPromise(host.contextHooks[0]!({ sessionID: p.sessionID, system: [] }))
    await host.emitSessionEvent("session.step.ended", step, "/repo/demo")
  }
  await waitUntil(() => [...a.storageData.values()].some(d => (d as any).autonomy?.tokens > 0))
  await setImmediate()
  assert.equal((await read(b, p.id)).autonomy.tokens, 10)
}, { autonomous: true }))

for (const scheduled of [false, true]) for (const lost of [false, true]) {
  it(`${lost ? "events: " : ""}tracks the receipt first read after the startup inventory when the sender closes (scheduled: ${scheduled})`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: true, schedules: scheduled ? [daily] : [] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const d = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    await a.callTool("mission_report", wait, sid)
    await finish(a, c.sessionID)
    const command = a.ctx.session.command
    let release!: () => void, entered = false, clearing = false, offline = true, checks = 0
    const hold = new Promise<void>(resolve => { release = resolve })
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.sessionID === sid && i.text === "resume"
        ? Effect.promise(() => { entered = true; return hold }).pipe(Effect.andThen(command(i)), Effect.andThen(Effect.fail(new Error("lost"))))
        : i.sessionID === d.sessionID && i.text === "clear"
          ? command(i).pipe(Effect.tap(() => Effect.sync(() => { clearing = true })), Effect.andThen(Effect.never))
          : command(i),
      context: () => Effect.fail(new Error("offline")),
    })
    await a.emitGoalChanged(sid, { ...a.goals.get(sid)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
    assert.ok(entered)
    let independent = false
    const b = await spawn({ skipStartupReconcile: false, reconcileRetryDelayMs: 1,
      beforeGoalRead: async id => { if (id === d.sessionID) independent = true } })
    Object.assign(b.ctx.session, { context: () => Effect.suspend(() => {
      checks++
      return offline ? Effect.fail(new Error("offline")) : Effect.succeed([])
    }) })
    try {
      await waitUntil(() => independent)
      assert.equal((await read(b, p.id)).goal.childWait, undefined)
    } finally { release() }
    await waitUntil(() => checks >= 3)
    const report = finish(a, d.sessionID)
    await waitUntil(() => clearing)
    await a.dispose()
    await report
    const before = await read(b, p.id)
    assert.ok(before.goal.childWait.resumeAt)
    assert.equal(before.goal.childResult, d.id)
    offline = false
    if (lost) Object.assign(b.ctx.location, { directory: "/repo/peer" })
    const reads = lost && loseEventRead(b, d.sessionID)
    const notify = () => lost ? b.emitSessionEvent("session.tool.success", { sessionID: d.sessionID }, "/repo/demo") : b.emitToolSuccess(d.sessionID)
    await notify()
    await waitUntil(() => b.prompts.length > 0, 500)
    if (reads) assert.equal(reads(), 2)
    await notify()
    await setImmediate()
    assert.equal((await read(b, p.id)).goal.childWait, undefined)
    assert.deepEqual(b.prompts.map(msg => msg.sessionID), [sid])
  }))
}
