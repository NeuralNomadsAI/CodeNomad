import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { createMockPluginHarness, waitUntil } from "./test-harness"
import { runtimeFor, suspendedOpening, delayOwnerScan } from "./test-opening-control"

for (const mode of ["context", "completion", "session", "unavailable", "step", "step completion", "offline step completion", "suspended completion"]) {
  it(`delivery: a single peer idle during opening verification (${mode})`, async () => {
    let failures = 0, now = Date.now()
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now,
      failSessionGet: () => {
        if (!failures) return false
        failures--
        return true
      } })
    try {
      const done = mode.endsWith("completion")
      const held = done && mode !== "suspended completion"
      const { peer, sid, runID, saved, current, visible, resume } = await suspendedOpening(h, () => ++now, held)
      const before = current().autonomy.backgroundAt
      assert.equal(!!before, held)
      const session = h.sessions.get(sid)!
      session.time = { ...session.time, idle: DateTime.makeUnsafe(++now) }
      const observations: Array<number | undefined> = []
      let reads = 0, nested = false
      Object.assign(h.ctx.session, { context: () => {
        if (++reads !== 1) {
          nested ||= !observations.length
          return visible
        }
        return Effect.promise(async () => {
          await peer.handleSessionIdle(sid, done ? 0 : 1)
          observations.push(current().autonomy.backgroundAt)
          if (mode === "session") failures = 3
          if (mode === "unavailable") failures = 9
        }).pipe(Effect.andThen(["context", "completion", "offline step completion"].includes(mode) ? Effect.fail(new Error("offline")) : visible))
      } })
      if (mode.includes("step")) {
        await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1,
          tokens: { input: 3, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
        await waitUntil(() => current().autonomy.tokens === 5)
        assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.cost], [!done, 0.1])
      }
      if (mode === "suspended completion") {
        await peer.handleSessionIdle(sid, 1)
        assert.equal(current().autonomy.backgroundAt, undefined)
      }
      assert.equal(h.prompts.length, 1)
      await resume()
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      assert.equal(nested, false)
      assert.deepEqual(observations, [before])
      if (mode === "completion") assert.equal(reads, 2)
      assert.equal(failures, 0)
      if (mode === "unavailable") {
        assert.deepEqual([reads, current().status, current().pendingInstruction, current().autonomy.backgroundAt, h.prompts.length],
          [3, "paused", saved, undefined, 1])
        assert.equal(current().acknowledgedOpeningID, saved.messageID)
        Object.assign(h.ctx.session, { context: () => Effect.succeed([]) })
        await resume()
        await waitUntil(() => h.prompts.length > 1, 600)
        assert.deepEqual([current().pendingInstruction, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
        return
      }
      assert.deepEqual([current().runs[0].id, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [runID, !done, Number(done), 1 + Number(done)])
      if (!done) await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { await h.dispose() }
  })
}

for (const publication of ["once", "empty", "offline", "after resume", "prior busy", "wait read", "wait write", "end read", "end write",
  "end read exhausted", "end write exhausted", "exhausted"]) {
  it(`delivery: work after suspension keeps the opening proof through completion (${publication})`, async () => {
    let time = Date.now(), failures = 0, writes = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failSessionGet: () => { if (!failures) return false; failures--; return true },
      failStorageSet: () => { if (!writes) return false; writes--; return true } })
    try {
      const { peer, sid, runID, saved, current, resume, created } = await suspendedOpening(h, now)
      const { prompt } = h.ctx.session
      let reads = 0, ended = false
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        context: () => {
          if (++reads === 1 || (!ended && ["empty", "offline", "after resume"].includes(publication))) {
            return Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
          }
          return publication === "offline" ? Effect.fail(new Error("offline")) : Effect.succeed([])
        },
        prompt: (i: Parameters<typeof prompt>[0]) => { attempts.push(i.id); return prompt(i) },
      })
      const session = h.sessions.get(sid)!
      const prior = publication === "prior busy"
      session.time = { busy: DateTime.makeUnsafe(prior ? created - 1 : now()) }
      if (publication === "wait read") failures = 3
      if (publication === "wait write") writes = 2
      if (publication === "exhausted") failures = 12
      await peer.handleSessionIdle(sid, 1)
      if (publication === "exhausted") {
        await waitUntil(() => current().status === "paused", 600)
        assert.deepEqual([failures, current().pendingInstruction, current().acknowledgedOpeningID, current().autonomy.openingSince],
          [0, saved, saved.messageID, created])
        assert.deepEqual([attempts, current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [[], undefined, 0, 1])
        return
      }
      assert.deepEqual([failures, writes], [0, 0])
      await waitUntil(() => !!current().acknowledgedOpeningID || current().status === "paused", 600)
      assert.deepEqual([current().status, current().pendingInstruction, current().acknowledgedOpeningID, current().autonomy.openingSince],
        ["running", saved, saved.messageID, created])
      if (prior) {
        await resume()
        await waitUntil(() => !current().pendingInstruction, 800)
        await nextTurn()
        assert.deepEqual([attempts, current().autonomy.openingSince, current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
          [[], created, undefined, 0, 1])
        return
      }
      assert.ok(current().autonomy.backgroundAt)
      ended = true
      session.time.idle = DateTime.makeUnsafe(now())
      const late = publication === "after resume"
      if (publication === "end read") failures = 3
      if (publication === "end write") writes = 2
      if (publication === "end read exhausted") failures = 12
      if (publication === "end write exhausted") writes = 8
      if (!late) await peer.handleSessionIdle(sid, 0)
      if (publication.endsWith(" exhausted")) {
        await waitUntil(() => current().status === "paused", 800)
        assert.deepEqual([current().pendingInstruction, current().acknowledgedOpeningID, !!current().autonomy.backgroundAt],
          [saved, saved.messageID, true])
      }
      assert.deepEqual([failures, writes, current().autonomy.turns, h.prompts.length], [0, 0, 0, 1])
      if (!publication.startsWith("end ")) assert.equal(!!current().autonomy.backgroundAt, late)
      await resume()
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      if (late) await peer.handleSessionIdle(sid, 0)
      await waitUntil(() => h.prompts.length === 2, 600)
      await nextTurn()
      assert.deepEqual(attempts, [])
      assert.deepEqual([current().runs[0].id, current().pendingInstruction, current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [runID, undefined, undefined, 1, 2])
    } finally { await h.dispose() }
  })
}

for (const delayed of [true, false]) {
  it(`delivery: work replacing an old idle gets its own execution check (delayed: ${delayed})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const { get } = h.ctx.session
      session.time = { busy: DateTime.makeUnsafe(created - 1), idle: DateTime.makeUnsafe(created) }
      let nested = false, delivered = false
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
        get: (i: Parameters<typeof get>[0]) => {
          if (delivered) return get(i)
          if (nested) throw new Error("recursive session check")
          nested = true
          const next = Effect.promise(async () => {
            session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
            await peer.handleSessionIdle(sid, 1)
            delivered = true
          })
          return delayed ? get(i).pipe(Effect.tap(() => next)) : next.pipe(Effect.andThen(get(i)))
        },
      })
      await peer.handleSessionIdle(sid, 1)
      await waitUntil(() => current().acknowledgedOpeningID === saved.messageID, 600)
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([delivered, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [true, true, 0, 1])
      await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
    } finally { await h.dispose() }
  })
}

for (const work of ["old", "new", "none", "same millisecond", "new same millisecond"]) {
  it(`delivery: an undated requeue keeps only work from its own dispatch (${work})`, async () => {
    let time = Date.now(), frozen = false
    const now = () => frozen ? time : ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume } = await suspendedOpening(h, now, work !== "none", () => {
        frozen = work.endsWith("same millisecond")
      })
      const session = h.sessions.get(sid)!
      session.time = { ...session.time, idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, { context: () => Effect.succeed([]) })
      if (work !== "none") {
        assert.ok(current().autonomy.backgroundAt)
        await peer.handleSessionIdle(sid, 0)
      }
      const { prompt } = h.ctx.session
      const held = work.startsWith("new")
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
        attempts.push(i.id)
        if (frozen) assert.equal(current().autonomy.backgroundAt, time)
        frozen = false
        session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
        return prompt(i).pipe(Effect.tap(() => held ? Effect.promise(() => peer.handleSessionIdle(sid, 1)) : Effect.void))
      } })
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([attempts, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [[saved.messageID], held, Number(!held), held ? 2 : 3])
      if (held) await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 3])
    } finally { await h.dispose() }
  })
}

for (const recognized of [false, true]) for (const ownerFails of [false, true]) {
  it(`delivery: a second idle overtaking the opening reservation still settles (recognized: ${recognized}, ownerFails: ${ownerFails})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    let entered!: () => void, release!: () => void
    const waiting = new Promise<void>(resolve => { entered = resolve })
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const { peer: peer1, sid, saved, current, resume, created } = await suspendedOpening(h, now)
      const peer2 = runtimeFor(h, current(), now)
      const session = h.sessions.get(sid)!
      session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
      })
      if (recognized) {
        await peer2.handleSessionIdle(sid, 1)
        await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !!current().autonomy.backgroundAt, 600)
      }
      const { assertCoordinator } = peer1.store
      let held = false
      peer1.store.assertCoordinator = (...args) => {
        if (held) return assertCoordinator.apply(peer1.store, args)
        held = true
        entered()
        return gate.then(() => {
          if (ownerFails) throw new Error("transient owner failure")
          return assertCoordinator.apply(peer1.store, args)
        })
      }
      const first = peer1.handleSessionIdle(sid, 1)
      await waiting
      await peer2.handleSessionIdle(sid, 0)
      release()
      await first
      await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !current().autonomy.backgroundAt, 800)
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
    } finally { release(); await h.dispose() }
  })
}

for (const mode of ["aborted caller", "failed replacement"]) {
  it(`delivery: an unresolved opening idle never leaves an orphan read entry (${mode})`, async () => {
    let time = Date.now(), failures = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failSessionGet: () => { if (!failures) return false; failures--; return true } })
    try {
      const { sid, saved, current, resume, created } = await suspendedOpening(h, now)
      const ac1 = new AbortController()
      const peer1 = runtimeFor(h, current(), now, ac1.signal)
      const peer2 = runtimeFor(h, current(), now)
      const session = h.sessions.get(sid)!
      session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
      })
      if (mode === "aborted caller") {
        failures = 3
        await peer1.handleSessionIdle(sid, 1)
        ac1.abort()
        await nextTurn()
        assert.equal(current().autonomy.backgroundAt, undefined)
        await peer2.handleSessionIdle(sid, 1)
        await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !!current().autonomy.backgroundAt, 800)
        await peer2.handleSessionIdle(sid, 0)
      } else {
        const recordBackground = peer1.autonomy.recordOpeningBackground.bind(peer1.autonomy)
        let replaced = false
        peer1.autonomy.recordOpeningBackground = async (doc, owned) => {
          const applied = await recordBackground(doc, owned)
          if (!applied && !replaced) {
            replaced = true
            failures = 3
            await peer2.handleSessionIdle(sid, 0)
          }
          return applied
        }
        await peer1.handleSessionIdle(sid, 1)
        ac1.abort()
        await nextTurn()
        assert.equal(replaced, true)
        assert.ok(current().autonomy.backgroundAt)
        await peer2.handleSessionIdle(sid, 0)
        await waitUntil(() => !current().autonomy.backgroundAt, 800)
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
    } finally { await h.dispose() }
  })
}

for (const stage of ["after drain", "before session check"]) {
  it(`delivery: restoreInstruction refreshes stale document before clearing pre-dispatch work (${stage})`, async () => {
    let time = Date.now(), published = false, armed = false, injected = false
    let peer!: MissionRuntimeV3, sid = "", busy = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      beforeGoalRead: async () => {
        if (stage !== "before session check" || !armed || injected) return
        injected = true
        await peer.handleSessionIdle(sid, 1)
        h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(busy) }
      } })
    let entered!: () => void, release!: () => void
    const waiting = new Promise<void>(resolve => { entered = resolve })
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const opening = await suspendedOpening(h, now)
      peer = opening.peer
      sid = opening.sid
      const { saved, current, resume } = opening
      busy = now()
      const createdLater = now()
      const session = h.sessions.get(sid)!
      session.time = {}
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID,
          time: published ? { created: DateTime.makeUnsafe(createdLater) } : undefined }]),
      })
      if (stage === "after drain") {
        const { get } = h.ctx.session
        let paused = false, loaded = false
        const { get: storageGet } = h.ctx.storage
        Object.assign(h.ctx.storage, {
          get: (key: string) => storageGet(key).pipe(Effect.tap(() => Effect.sync(() => {
            if (paused && key.endsWith(`/${current().id}`)) loaded = true
          }))),
        })
        Object.assign(h.ctx.session, {
          get: (i: Parameters<typeof get>[0]) => {
            if (!paused && i.sessionID === sid) {
              paused = true
              entered()
              return Effect.promise(() => gate).pipe(
                Effect.andThen(get(i)),
                Effect.map(info => ({ ...info, time: { ...info.time } })),
                Effect.tap(() => Effect.sync(() => {
                  published = true
                  session.time = { busy: DateTime.makeUnsafe(busy) }
                })),
              )
            }
            return get(i)
          },
        })
        const first = peer.handleSessionIdle(sid, 1)
        await waiting
        const resuming = resume()
        await waitUntil(() => loaded, 600)
        await nextTurn()
        release()
        await first
        await resuming
      } else {
        published = true
        armed = true
        await resume()
        assert.equal(injected, true)
      }
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.openingSince, current().autonomy.backgroundAt, current().autonomy.turns], [createdLater, undefined, 0])
    } finally { release(); await h.dispose() }
  })
}

it("delivery: rememberOpening merges a lower-revision snapshot without losing proof or newer idle", async () => {
  let time = Date.now(), stage = 0
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  let entered!: () => void, release!: () => void
  const waiting = new Promise<void>(resolve => { entered = resolve })
  const gate = new Promise<void>(resolve => { release = resolve })
  try {
    const { peer, sid, saved, current, resume } = await suspendedOpening(h, now)
    const peer2 = runtimeFor(h, current(), now)
    const busy = now(), createdLater = now()
    const session = h.sessions.get(sid)!
    session.time = { busy: DateTime.makeUnsafe(busy), idle: DateTime.makeUnsafe(now()) }
    Object.assign(h.ctx.session, {
      context: () => {
        if (stage === 0) return Effect.succeed([{ type: "user", id: saved.messageID }])
        if (stage === 1) {
          stage = 2
          entered()
          return Effect.promise(() => gate).pipe(Effect.andThen(Effect.succeed([{ type: "user", id: saved.messageID,
            time: { created: DateTime.makeUnsafe(createdLater) } }])))
        }
        return Effect.succeed([])
      },
    })
    await peer.handleSessionIdle(sid, 1)
    await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !!current().autonomy.backgroundAt, 600)
    stage = 1
    // Start a reader holding the current revision before a newer revision updates the acknowledgement.
    const reading = peer.handleSessionIdle(sid, 1)
    await waiting
    await peer2.handleSessionIdle(sid, 0)
    await h.callRpc("control", { missionID: current().id, action: "pause" })
    release()
    await reading
    await resume()
    await waitUntil(() => !current().pendingInstruction, 800)
    assert.deepEqual([current().autonomy.openingSince, current().autonomy.backgroundAt], [createdLater, undefined])
  } finally { release(); await h.dispose() }
})

it("delivery: acceptsOpeningSignal re-reads opening acknowledgement after assertCoordinator", async () => {
  let time = Date.now(), contextReads = 0
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  let entered!: () => void, release!: () => void
  const waiting = new Promise<void>(resolve => { entered = resolve })
  const gate = new Promise<void>(resolve => { release = resolve })
  try {
    const { peer: peer1, sid, saved, current, resume, created } = await suspendedOpening(h, now, true)
    const peer2 = runtimeFor(h, current(), now)
    const session = h.sessions.get(sid)!
    session.time = { ...session.time, idle: DateTime.makeUnsafe(now()) }
    Object.assign(h.ctx.session, {
      context: () => ++contextReads === 1
        ? Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
        : Effect.succeed([]),
    })
    const { assertCoordinator } = peer2.store
    let held = false
    peer2.store.assertCoordinator = (...args) => {
      if (held) return assertCoordinator.apply(peer2.store, args)
      held = true
      entered()
      return gate.then(() => assertCoordinator.apply(peer2.store, args))
    }
    const completion = peer2.handleSessionIdle(sid, 0)
    await waiting
    await peer1.handleSessionIdle(sid, 1)
    await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !!current().autonomy.backgroundAt, 600)
    release()
    await completion
    await waitUntil(() => !current().autonomy.backgroundAt, 800)
    await resume()
    await waitUntil(() => !current().pendingInstruction, 800)
    await nextTurn()
    assert.deepEqual([contextReads, current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [1, undefined, 1, 2])
  } finally { release(); await h.dispose() }
})

it("delivery: a completion queued ahead of the opening wait write wins", async () => {
  let time = Date.now()
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  let release!: () => void
  const gate = new Promise<void>(resolve => { release = resolve })
  try {
    const { peer, sid, current, visible, resume } = await suspendedOpening(h, now)
    h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
    let completion: Promise<void> | undefined, scans = 0
    const { scan } = h.ctx.storage
    Object.assign(h.ctx.session, { context: () => Effect.promise(async () => {
      await peer.handleSessionIdle(sid, 1)
      Object.assign(h.ctx.session, { context: () => visible })
      // Hold the peer's ownership check under the project lock while the
      // first observation returns to the reader and queues its write.
      // findOwnerBySessionID reuses the warm _epoch snapshot (0 scans),
      // so assertCoordinator is the first scan.
      Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof scan>) =>
        ++scans === 1 ? Effect.promise(() => gate).pipe(Effect.andThen(scan(...args))) : scan(...args) })
      completion = peer.handleSessionIdle(sid, 0)
      await waitUntil(() => scans === 1)
      void nextTurn().then(release)
    }).pipe(Effect.andThen(visible)) })
    await resume()
    await waitUntil(() => !current().pendingInstruction, 600)
    await completion
    await nextTurn()
    assert.ok(completion)
    assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
  } finally { release(); await h.dispose() }
})

for (const mode of ["later message", "later execution", "current execution", "peer proof"]) {
  it(`delivery: opening retry fences an earlier observation (${mode})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, runID, saved, current, resume } = await suspendedOpening(h, now)
      let created = DateTime.makeUnsafe(now()), reads = 0
      const session = h.sessions.get(sid)!
      if (mode === "current execution") session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, { context: () => {
        if (++reads === 1) return Effect.promise(async () => {
          await peer.handleSessionIdle(sid, 1)
          if (mode === "later message") {
            created = DateTime.makeUnsafe(now())
            session.time = { idle: DateTime.makeUnsafe(now()) }
          }
          if (mode === "later execution") session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
        }).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
        return Effect.succeed(mode === "peer proof" && reads > 2 ? [] : [{ type: "user", id: saved.messageID, time: { created } }])
      } })
      await resume()
      if (mode === "peer proof") {
        await waitUntil(() => reads === 1)
        await peer.resolveSessionContext(sid, true)
        await nextTurn()
        assert.equal(reads, 2)
        assert.ok(current().autonomy.backgroundAt)
        // An unbound step would need another context read to prove delivery.
        await peer.autonomy.queueUsage(work => work(), sid, now(), 5, 0.1)
        assert.deepEqual([reads, current().autonomy.tokens, current().autonomy.cost], [2, 5, 0.1])
      }
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      const held = mode === "peer proof" || mode === "current execution"
      assert.equal(reads, 2)
      assert.equal(current().runs.at(-1).id, runID)
      assert.deepEqual([current().status, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        ["running", held, Number(!held), held ? 1 : 2])
    } finally { await h.dispose() }
  })
}

for (const owned of [true, false]) for (const overlap of owned ? [true, false] : [true, false, "graceful", "renewal", "stale renewal"]) {
  it(`delivery: idle crossing opening confirmation (owned: ${owned}, overlap: ${overlap})`, async () => {
    let time = Date.now(), onGoal: (() => Promise<void>) | undefined, finish: (() => void) | undefined
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now, !owned)
      if (!owned) assert.ok(current().autonomy.backgroundAt)
      if (overlap === "graceful") await h.callRpc("control", { missionID: current().id, action: "pause", graceful: true })
      const session = h.sessions.get(sid)!
      session.time = { busy: session.time?.busy ?? DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      let hook: Promise<void> | undefined, hookActive = false, confirmed = false, held = false
      const crossing = overlap === "renewal" || overlap === "stale renewal"
      let release!: () => void, checking = false
      const gate = new Promise<void>(resolve => { release = resolve })
      const hold = new Promise<void>(resolve => { finish = resolve })
      const baseGet = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof baseGet>[0]) => {
          if (hookActive) confirmed ||= !current().pendingInstruction
          if (crossing && hookActive && confirmed && !held) { held = true; return Effect.promise(() => hold).pipe(Effect.andThen(baseGet(input))) }
          return baseGet(input)
        },
        context: () => {
          if (hookActive) confirmed ||= !current().pendingInstruction
          return Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
        },
      })
      onGoal = async () => {
        onGoal = undefined
        if (overlap) delayOwnerScan(h)
        hookActive = true
        hook = peer.handleSessionIdle(sid, Number(owned)).finally(() => { hookActive = false })
        if (!overlap) await hook
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction && (!crossing || held), 600)
      if (crossing) {
        const { get } = h.ctx.session
        Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
          Object.assign(h.ctx.session, { get })
          checking = true
          return Effect.promise(() => gate).pipe(Effect.andThen(get(input)), Effect.map(info => overlap === "stale renewal"
            ? { ...info, time: { busy: DateTime.makeUnsafe(created - 1) } } : info))
        } })
        const renewal = Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid }] }))
        try {
          await waitUntil(() => checking)
          finish?.()
          await hook
          await nextTurn()
          assert.deepEqual([current().autonomy.turns, h.prompts.length], [0, 1])
        } finally { finish?.(); release() }
        await renewal
      }
      await hook
      await nextTurn()
      assert.ok(hook)
      assert.equal(confirmed, !!overlap)
      if (overlap === "graceful") assert.ok(created <= DateTime.toEpochMillis(session.time.busy!) &&
        DateTime.toEpochMillis(session.time.busy!) < current().autonomy.since)
      const waiting = owned || overlap === "renewal"
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [waiting, Number(!waiting), waiting ? 1 : 2])
      if (waiting) await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { finish?.(); await h.dispose() }
  })
}
