import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn, setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { missionDocKey } from "./schema"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil } from "./test-harness"
import { brief, schedules, runtimeFor, suspendedOpening } from "./test-opening-control"

async function setupCrossingFinish(options: {
  now: () => number
  beforeGoalRead?: () => Promise<void>
  failStorageGet?: (key: string) => boolean
  child?: boolean
  queuedPrompt?: boolean
  work?: boolean
}) {
  const h = await createMockPluginHarness({
    autonomous: true, skipStartupReconcile: true, now: options.now,
    beforeGoalRead: options.beforeGoalRead, failStorageGet: options.failStorageGet,
  })
  const root = await h.callRpc("create", { ...brief, schedules })
  const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
  const child = options.child ? await h.callRpc("create", { ...brief, parentID: m.id, schedules }) : undefined
  const peer = runtimeFor(h, m, options.now)
  const doc = () => h.storageData.get(missionDocKey(peer.store.projectToken, m.id)) as any
  const sid = m.sessionID, id = m.schedules[0].automationID
  const { prompt } = h.ctx.session
  let calls = 0, created = 0, visible = false
  Object.assign(h.ctx.session, {
    prompt: (i: Parameters<typeof prompt>[0]) => {
      const first = ++calls === 1
      if (first) return Effect.never
      const accept = prompt(i).pipe(Effect.map(() => { created = options.now() }))
      return options.queuedPrompt ? accept : accept.pipe(Effect.andThen(Effect.fail(new Error("lost"))))
    },
    context: () => Effect.succeed(visible
      ? [{ type: "user", id: doc().pendingInstruction?.messageID ?? m.pendingInstruction?.messageID, time: { created: DateTime.makeUnsafe(created) } }] : []),
  })
  const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
  await waitUntil(() => calls === 1)
  await suspendCalendar(h, root.id)
  await tick
  const receipt = doc().pendingInstruction
  Object.assign(h.ctx.session, {
    context: () => Effect.succeed(visible
      ? [{ type: "user", id: receipt.messageID, time: { created: DateTime.makeUnsafe(created) } }] : []),
  })
  const idle = (working: boolean) => Effect.runPromise(h.idleHooks[0]!({
    sessionID: sid, background: working ? [{ sessionID: sid, kind: "shell" }] : [],
  }))
  const session = h.sessions.get(sid)!
  const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
  if (!options.queuedPrompt) {
    await resume()
    await delay(20)
    session.time = { busy: DateTime.makeUnsafe(options.now()), idle: DateTime.makeUnsafe(options.now()) }
    if (options.work !== false) {
      await idle(true)
      await nextTurn()
    }
  }
  return { h, root, m, child, peer, doc, sid, receipt, session, idle, resume, setVisible: (v: boolean) => { visible = v }, created: () => created }
}

function pauseAfterScan(peer: MissionRuntimeV3, gate: Promise<void>, onScan?: () => void) {
  const orig = peer.store.withReadRetry.bind(peer.store)
  peer.store.withReadRetry = () => {
    peer.store.withReadRetry = orig
    const retryStore = orig()
    const find = retryStore.findOwnerBySessionID.bind(retryStore)
    retryStore.findOwnerBySessionID = async (...args) => {
      const found = await find(...args)
      onScan?.()
      await gate
      return found
    }
    return retryStore
  }
}

for (const mode of ["unavailable", "same-ms", "changed", "during-synthetic", "during-child-wait"]) {
  it(`r4: wake reentrant idle (${mode})`, async () => {
    let time = Date.now(), freeze = false, onGoal: (() => Promise<void>) | undefined
    const now = () => freeze ? time : ++time
    const s = await setupCrossingFinish({ now, beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { h, peer, doc, sid, session, idle, setVisible } = s
      const { get, synthetic } = h.ctx.session
      const oldWait = doc().autonomy.backgroundAt
      let reads = 0, release!: () => void, side: Promise<void> | undefined
      const gate = new Promise<void>(resolve => { release = resolve })
      Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
        if (input.sessionID !== sid) return get(input)
        const first = ++reads === 1
        return get(input).pipe(Effect.tap(() => first ? Effect.promise(() => gate) : Effect.void))
      } })
      const firstHook = idle(false)
      try {
        await waitUntil(() => reads > 0, 600)
        setVisible(true)
        await waitUntil(() => !doc().pendingInstruction, 600)
        if (mode === "same-ms") {
          time = oldWait
          freeze = true
        }
        if (mode === "unavailable" || mode === "same-ms" || mode === "changed") {
          onGoal = async () => {
            onGoal = undefined
            await peer.handleSessionIdle(sid, 1)
            if (mode === "unavailable") {
              let fail = 3
              Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) =>
                fail-- > 0 ? Effect.fail(new Error("offline")) : get(i) })
            }
            if (mode === "changed") {
              let swapped = false
              Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
                if (swapped) return get(i)
                swapped = true
                return Effect.promise(async () => {
                  session.time = { busy: DateTime.makeUnsafe(time + 50), idle: DateTime.makeUnsafe(time + 51) }
                  await peer.handleSessionIdle(sid, 1)
                }).pipe(Effect.andThen(get(i)), Effect.map(info => ({ ...info, time: { ...info.time, busy: DateTime.makeUnsafe(time - 1) } })))
              } })
            }
          }
        }
        if (mode === "during-synthetic") {
          Object.assign(h.ctx.session, { synthetic: (i: Parameters<typeof synthetic>[0]) => {
            Object.assign(h.ctx.session, { synthetic })
            return Effect.promise(async () => {
              side = peer.handleSessionIdle(sid, 1)
              await nextTurn()
            }).pipe(Effect.andThen(synthetic(i)))
          } })
        }
        if (mode === "during-child-wait") {
          await h.callRpc("create", { ...brief, parentID: s.m.id, schedules })
          const { set } = h.ctx.storage
          Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
            const next = args[1] as any
            if (next.id === s.m.id && next.autonomy?.phase === "children") {
              Object.assign(h.ctx.storage, { set })
              return set(...args).pipe(Effect.tap(() => Effect.sync(() => { side = peer.handleSessionIdle(sid, 1) })))
            }
            return set(...args)
          } })
        }
      } finally { release() }
      await firstHook
      await nextTurn()
      await side
      await nextTurn()
      if (mode === "unavailable") {
        await waitUntil(() => doc().status === "paused", 600)
        assert.deepEqual([doc().status, doc().autonomy.turns, h.prompts.length], ["paused", 0, 1])
      } else if (mode === "same-ms") {
        assert.ok(doc().autonomy.backgroundAt > oldWait)
        assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
      } else if (mode === "changed") {
        await waitUntil(() => h.prompts.length === 2, 600)
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
      } else if (mode === "during-child-wait") {
        await waitUntil(() => doc().autonomy.backgroundAt !== undefined, 600)
        assert.deepEqual([doc().autonomy.phase, doc().autonomy.turns, h.prompts.length], ["children", 0, 1])
      } else {
        await waitUntil(() => h.prompts.length === 2 && doc().autonomy.backgroundAt !== undefined, 600)
        assert.deepEqual([doc().autonomy.turns, h.prompts.length], [1, 2])
      }
    } finally { await s.h.dispose() }
  })
}

for (const mode of ["after-prompt", "outage-after-confirm", "during-confirm"]) {
  it(`r4: replaced opening idle (${mode})`, async () => {
    let time = Date.now(), onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    const queuedPrompt = mode === "after-prompt"
    const s = await setupCrossingFinish({ now, queuedPrompt, beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { h, m, peer, doc, sid, session, idle, resume, setVisible } = s
      const { get } = h.ctx.session
      const { set } = h.ctx.storage
      let reads = 0, outageFails = 0, release!: () => void, hold2!: () => void, idle1!: Promise<void>, idle2!: Promise<void>, scanned = false
      const gate = new Promise<void>(resolve => { release = resolve })
      const gate2 = new Promise<void>(resolve => { hold2 = resolve })
      if (queuedPrompt) {
        // Seed backgroundAt before resume so attempt 0 confirms immediately with read.proof === undefined.
        const h2 = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
        try {
          const { peer: p2, sid: s2, current, resume: res2 } = await suspendedOpening(h2, now, true)
          assert.ok(current().autonomy.backgroundAt)
          const { prompt: pPrompt, get: pGet } = h2.ctx.session
          Object.assign(h2.ctx.session, {
            context: () => Effect.succeed([]),
            prompt: (i: Parameters<typeof pPrompt>[0]) => pPrompt(i).pipe(Effect.andThen(Effect.promise(async () => {
              h2.sessions.get(s2)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
              Object.assign(h2.ctx.session, { get: (input: Parameters<typeof pGet>[0]) => {
                if (input.sessionID !== s2) return pGet(input)
                const first = ++reads === 1
                return pGet(input).pipe(Effect.tap(() => first ? Effect.promise(() => gate) : Effect.void))
              } })
              idle1 = Effect.runPromise(h2.idleHooks[0]!({ sessionID: s2, background: [] }))
              await waitUntil(() => reads > 0, 600)
              pauseAfterScan(p2, gate2, () => { scanned = true })
              idle2 = p2.handleSessionIdle(s2, 0)
              await waitUntil(() => scanned, 600)
            }))),
          })
          try {
            await res2()
            await waitUntil(() => !current().pendingInstruction, 600)
            await nextTurn()
            hold2()
            await idle2
            release()
            await idle1
            await waitUntil(() => h2.prompts.length === 3, 600)
            assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h2.prompts.length], [undefined, 1, 3])
          } finally { hold2(); release() }
        } finally { await h2.dispose() }
        return
      }
      Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID !== sid) return get(i)
        const n = ++reads
        if (outageFails > 0) { outageFails--; return Effect.fail(new Error("offline")) }
        return get(i).pipe(Effect.tap(() => n === 1 ? Effect.promise(() => gate) : Effect.void))
      } })
      idle1 = idle(false)
      try {
        await waitUntil(() => reads > 0, 600)
        onGoal = async () => {
          onGoal = undefined
          pauseAfterScan(peer, gate2, () => { scanned = true })
          idle2 = peer.handleSessionIdle(sid, 0)
          await waitUntil(() => scanned, 600)
        }
        if (mode === "during-confirm") {
          Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
            const next = args[1] as any
            if (next.id === m.id && !next.pendingInstruction) {
              Object.assign(h.ctx.storage, { set })
              hold2()
              return Effect.promise(() => idle2).pipe(Effect.andThen(set(...args)))
            }
            return set(...args)
          } })
        }
        setVisible(true)
        await waitUntil(() => !doc().pendingInstruction, 600)
        await nextTurn()
        if (mode === "outage-after-confirm") outageFails = 3
        hold2()
        await idle2
      } finally { hold2(); release() }
      await idle1
      await nextTurn()
      if (mode === "during-confirm") {
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
      } else {
        await waitUntil(() => h.prompts.length === 2, 850)
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
      }
    } finally { await s.h.dispose() }
  })
}

for (const mode of ["joined-released", "pending-assert", "later-unavailable", "post-confirm-renewal", "deferred-budget"]) {
  it(`r4: idle order (${mode})`, async () => {
    let time = Date.now(), target = "", failures = 0, onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    if (mode === "joined-released") {
      const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
        beforeGoalRead: async () => { await onGoal?.() } })
      let release0!: () => void, release1!: () => void
      const gate0 = new Promise<void>(resolve => { release0 = resolve })
      const gate1 = new Promise<void>(resolve => { release1 = resolve })
      try {
        const root = await h.callRpc("create", { ...brief, schedules })
        const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
        await h.callRpc("create", { ...brief, parentID: m.id, schedules })
        const peer = runtimeFor(h, m, now)
        const current = () => h.storageData.get(missionDocKey(peer.store.projectToken, m.id)) as any
        const sid = m.sessionID, id = m.schedules[0].automationID
        const { prompt } = h.ctx.session
        Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.andThen(Effect.never)) })
        const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
        await waitUntil(() => h.prompts.length === 1)
        const created = now()
        const busy = now()
        h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(busy), idle: DateTime.makeUnsafe(now()) }
        await peer.handleSessionIdle(sid, 1)
        await suspendCalendar(h, root.id)
        await tick
        const saved = current().pendingInstruction
        let visible = false, getReads = 0, scanned = false, idle1!: Promise<void>
        const { get } = h.ctx.session
        Object.assign(h.ctx.session, {
          prompt: () => Effect.fail(new Error("lost")),
          context: () => Effect.succeed(visible ? [{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }] : []),
        })
        await h.callRpc("control", { missionID: root.id, action: "resume" })
        await delay(20)
        await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sid)
        let usageGoal = false
        onGoal = async () => {
          onGoal = undefined
          usageGoal = true
          await gate0
        }
        visible = true
        const usage = peer.resolveSessionContext(sid, true)
        await waitUntil(() => usageGoal, 600)
        pauseAfterScan(peer, gate1, () => { scanned = true })
        idle1 = peer.handleSessionIdle(sid, 1)
        await waitUntil(() => scanned, 600)
        await waitUntil(() => !current().pendingInstruction, 600)
        // idle1 (owned=true) joins openingReads behind ownsExecution (read.checks=1, no observeIdle) and returns false immediately.
        release1()
        await idle1
        // F2 clears backgroundAt and completes (releasing its own order handle while idle1 already released its own).
        await peer.handleSessionIdle(sid, 0)
        assert.equal(current().autonomy.backgroundAt, undefined)
        release0()
        await usage
        await nextTurn()
        assert.equal(current().autonomy.backgroundAt, undefined)
      } finally { release0(); release1(); await h.dispose() }
      return
    }
    const s = await setupCrossingFinish({
      now, child: mode === "later-unavailable",
      beforeGoalRead: async () => { await onGoal?.() },
      failStorageGet: key => key === target && failures++ < 4,
    })
    try {
      const { h, m, peer, doc, sid, idle, setVisible } = s
      const { get } = h.ctx.session
      const oldWait = doc().autonomy.backgroundAt
      const oldSince = doc().autonomy.since
      let reads = 0, release!: () => void, t2: Promise<void> | undefined, releaseT2!: () => void, scanned = false
      const gate = new Promise<void>(resolve => { release = resolve })
      const gateT2 = new Promise<void>(resolve => { releaseT2 = resolve })
      if (mode === "post-confirm-renewal") {
        pauseAfterScan(peer, gate, () => { scanned = true })
        const idle1 = peer.handleSessionIdle(sid, 0)
        try {
          await waitUntil(() => scanned, 600)
          setVisible(true)
          await waitUntil(() => !doc().pendingInstruction, 600)
          await idle(true)
          const newWait = doc().autonomy.backgroundAt
          assert.ok(newWait > oldWait)
          release()
          await idle1
          await nextTurn()
          assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [newWait, 0, 1])
        } finally { release() }
        return
      }
      if (mode === "later-unavailable") {
        await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sid)
      }
      Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID !== sid) return get(i)
        const n = ++reads
        if (n === 1) return get(i).pipe(Effect.tap(() => Effect.promise(() => gate)))
        return get(i)
      } })
      const idle1 = idle(false)
      try {
        await waitUntil(() => reads > 0, 600)
        if (mode === "pending-assert") {
          let holdScan!: () => void, assertEntered = false
          const scanGate = new Promise<void>(resolve => { holdScan = resolve })
          onGoal = async () => {
            onGoal = undefined
            const orig = peer.store.assertCoordinator.bind(peer.store)
            peer.store.assertCoordinator = async (...args) => {
              peer.store.assertCoordinator = orig
              assertEntered = true
              await gateT2
              return orig(...args)
            }
            pauseAfterScan(peer, scanGate, () => { scanned = true })
            t2 = peer.handleSessionIdle(sid, 1)
            await waitUntil(() => scanned, 600)
          }
          setVisible(true)
          await waitUntil(() => !doc().pendingInstruction, 600)
          await nextTurn()
          holdScan()
          await waitUntil(() => assertEntered, 600)
          release()
          await idle1
          await nextTurn()
          assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
          releaseT2()
          await t2
          await nextTurn()
          assert.ok(doc().autonomy.backgroundAt > oldWait)
          assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
          return
        }
        setVisible(true)
        await waitUntil(() => !doc().pendingInstruction, 600)
        if (mode === "later-unavailable") {
          let fails = 3
          const curGet = h.ctx.session.get
          Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
            if (fails > 0) {
              const first = fails-- === 3
              return (first ? Effect.promise(() => gateT2) : Effect.void).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
            }
            return curGet(i)
          } })
          t2 = peer.handleSessionIdle(sid, 1)
          await waitUntil(() => fails === 2, 600)
        }
        if (mode === "deferred-budget") {
          let held = false, injected = false, sGetDone = false, left = 0, releaseScan!: () => void, t2Scanned = false
          const scanGate = new Promise<void>(resolve => { releaseScan = resolve })
          const curGet = h.ctx.session.get
          const { get: sGet } = h.ctx.storage
          pauseAfterScan(peer, scanGate, () => { t2Scanned = true })
          t2 = peer.handleSessionIdle(sid, 1)
          await waitUntil(() => t2Scanned, 600)
          Object.assign(h.ctx.storage, { get: (key: string) => {
            if (key === missionDocKey(peer.store.projectToken, m.id)) {
              if (!injected) {
                injected = true
                Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
                  if (!held) {
                    held = true
                    return Effect.promise(() => gateT2).pipe(Effect.andThen(curGet(i)),
                      Effect.map(info => ({ ...info, time: { ...info.time, busy: DateTime.makeUnsafe(oldSince) } })))
                  }
                  return curGet(i)
                } })
                releaseScan()
                return Effect.promise(() => waitUntil(() => held, 600)).pipe(Effect.andThen(sGet(key)), Effect.tap(() => Effect.sync(() => { sGetDone = true })))
              }
              if (left > 0) {
                left--
                return Effect.fail(new Error("storage down"))
              }
            }
            return sGet(key)
          } })
          try {
            release()
            await idle1
            await waitUntil(() => sGetDone, 600)
            await delay(20)
            left = 4
            releaseT2()
            await t2
            await waitUntil(() => h.prompts.length === 2, 950)
            assert.equal(left, 0)
            assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
          } finally { releaseScan() }
          return
        }
        release()
        await idle1
        await nextTurn()
        releaseT2()
        await t2
        await nextTurn()
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [oldWait, 0, 1])
      } finally { release(); releaseT2() }
    } finally { await s.h.dispose() }
  })
}

it("r4: owned renewal crosses confirmation with advanced since", async () => {
  let time = Date.now(), onGoal: (() => Promise<void>) | undefined
  const now = () => ++time
  const s = await setupCrossingFinish({ now, work: false, beforeGoalRead: async () => { await onGoal?.() } })
  try {
    const { h, peer, doc, sid, session, setVisible } = s
    session.time = { busy: DateTime.makeUnsafe(now()) }
    const oldSince = doc().autonomy.since
    let release!: () => void, scanned = false, renewal!: Promise<void>
    const gate = new Promise<void>(resolve => { release = resolve })
    onGoal = async () => {
      onGoal = undefined
      pauseAfterScan(peer, gate, () => { scanned = true })
      renewal = peer.handleSessionIdle(sid, 1)
      await waitUntil(() => scanned, 600)
    }
    try {
      setVisible(true)
      await waitUntil(() => !doc().pendingInstruction, 600)
      assert.ok(doc().autonomy.since > oldSince)
    } finally { release() }
    await renewal
    await waitUntil(() => !!doc().autonomy.backgroundAt, 600)
    assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
  } finally { await s.h.dispose() }
})

it("r4: unloaded Location preserves peer opening idle", async () => {
  let time = Date.now(), onGoal: (() => Promise<void>) | undefined
  const now = () => ++time
  const s = await setupCrossingFinish({ now, beforeGoalRead: async () => { await onGoal?.() } })
  try {
    const { h, m, peer, doc, sid, setVisible } = s
    const acA = new AbortController()
    const peerA = runtimeFor(h, m, now, acA.signal)
    const { get } = h.ctx.session
    let reads = 0, release1!: () => void, release2!: () => void, releaseScan!: () => void, scanned = false, peerB!: Promise<void>
    const gate1 = new Promise<void>(resolve => { release1 = resolve })
    const gate2 = new Promise<void>(resolve => { release2 = resolve })
    const scanGate = new Promise<void>(resolve => { releaseScan = resolve })
    Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
      if (i.sessionID !== sid) return get(i)
      const n = ++reads
      if (n === 1) return get(i).pipe(Effect.tap(() => Effect.promise(() => gate1)))
      return get(i)
    } })
    const idleA = peerA.handleSessionIdle(sid, 0)
    try {
      await waitUntil(() => reads === 1, 600)
      onGoal = async () => {
        onGoal = undefined
        pauseAfterScan(peer, scanGate, () => { scanned = true })
        peerB = peer.handleSessionIdle(sid, 0)
        await waitUntil(() => scanned, 600)
      }
      setVisible(true)
      await waitUntil(() => !doc().pendingInstruction, 600)
      // peerB joins openingReads behind idleA after confirmation, then idleA loops to verify peerB.
      let peerBRead = false
      Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID !== sid || peerBRead) return get(i)
        peerBRead = true
        return get(i).pipe(Effect.tap(() => Effect.promise(() => gate2)))
      } })
      releaseScan()
      await peerB
      release1()
      await waitUntil(() => peerBRead, 600)
      // Abort Location A while it is verifying peerB's idle.
      acA.abort()
    } finally { releaseScan(); release1(); release2() }
    await idleA
    await waitUntil(() => h.prompts.length === 2, 850)
    assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
  } finally { await s.h.dispose() }
})

for (const mode of ["recovers", "renewed"]) {
  it(`r4: lost clear reply with failed readback wakes on retry (${mode})`, async () => {
    let time = Date.now(), target = "", readFails = 0, setFails = 0
    const now = () => ++time
    const s = await setupCrossingFinish({
      now, failStorageGet: key => key === target && readFails > 0 && (readFails--, true),
    })
    try {
      const { h, m, peer, doc, sid, idle, setVisible } = s
      const { get } = h.ctx.session
      const { set } = h.ctx.storage
      let reads = 0, release!: () => void
      const gate = new Promise<void>(resolve => { release = resolve })
      Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID !== sid) return get(i)
        const first = ++reads === 1
        return get(i).pipe(Effect.tap(() => first ? Effect.promise(() => gate) : Effect.void))
      } })
      const finish = idle(false)
      try {
        await waitUntil(() => reads > 0, 600)
        setVisible(true)
        await waitUntil(() => !doc().pendingInstruction, 600)
        Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
          const next = args[1] as any
          if (next.id === m.id && next.autonomy.backgroundAt === undefined && doc().autonomy.backgroundAt && !setFails++) {
            target = missionDocKey(peer.store.projectToken, m.id)
            readFails = 4
            return set(...args).pipe(Effect.andThen(Effect.fail(new Error("lost write"))))
          }
          return set(...args)
        } })
      } finally { release() }
      await finish
      await nextTurn()
      assert.equal(setFails, 1)
      assert.equal(doc().autonomy.backgroundAt, undefined)
      if (mode === "renewed") {
        await idle(true)
        const newWait = doc().autonomy.backgroundAt
        await delay(500)
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [newWait, 0, 1])
      } else {
        await waitUntil(() => h.prompts.length === 2, 850)
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
      }
    } finally { await s.h.dispose() }
  })
}
