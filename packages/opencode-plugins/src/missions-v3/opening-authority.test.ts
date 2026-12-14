import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import {
  datedOpeningProof, decideOpeningIdleAction, decideOpeningIdleOutcome,
  decideOpeningSignalAction, fencedByOpeningDispatch,
} from "./opening-tracker"
import { nextObservation } from "./runtime-locks"
import { MissionRuntimeV3 } from "./runtime"
import { missionDocKey } from "./schema"
import { openingDispatches } from "./store"
import {
  createMockPluginHarness, harnessStore, suspendCalendar, tickArgs, waitUntil, type MockHarness,
} from "./test-harness"

const brief = { title: "Opening authority", objective: "Verify dispatch authority" }
const schedules = [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }]

async function suspendedOpening(h: MockHarness, now: () => number) {
  const root = await h.callRpc("create", { ...brief, schedules })
  const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
  const sid = m.sessionID as string
  const id = m.schedules[0].automationID as string
  const store = harnessStore(h, m)
  const controller = new AbortController()
  const peer = new MissionRuntimeV3(h.ctx, store, { now, signal: controller.signal })
  const current = () => h.storageData.get(missionDocKey(store.projectToken, m.id)) as any
  const { prompt } = h.ctx.session
  Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.andThen(Effect.never)) })
  const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
  await waitUntil(() => h.prompts.length === 1)
  await suspendCalendar(h, root.id)
  await tick
  const saved = current().pendingInstruction as { sessionID: string; runID: string; messageID: string; text: string }
  Object.assign(h.ctx.session, { prompt, context: () => Effect.succeed([]) })
  return { root, m, sid, store, peer, saved, current, disposePeer: () => controller.abort() }
}

it("opening authority: pure decisions separate receipt, dated proof, and dispatch event", () => {
  // Undated receipt without dispatch must still read context; a dispatch event verifies directly.
  assert.equal(decideOpeningIdleAction({ dispatchAt: undefined, confirmed: false, provedCreated: undefined }), "context")
  assert.equal(decideOpeningIdleAction({ dispatchAt: 200, confirmed: false, provedCreated: undefined }), "record")
  assert.equal(decideOpeningIdleAction({ dispatchAt: undefined, confirmed: true, provedCreated: undefined }), "record")
  assert.equal(decideOpeningIdleAction({ dispatchAt: undefined, confirmed: false, provedCreated: 150 }), "record")

  assert.equal(decideOpeningSignalAction({ dispatchAt: undefined, provedCreated: undefined }), "context")
  assert.equal(decideOpeningSignalAction({ dispatchAt: 200, provedCreated: undefined }), "verify")
  assert.equal(decideOpeningSignalAction({ dispatchAt: undefined, provedCreated: 150 }), "verify")

  // Monotonic fence distinguishes a dated proof earlier than dispatch from an undated receipt or later date.
  assert.equal(datedOpeningProof(undefined, { created: undefined }, { created: 120 }, { created: 180 }), 120)
  assert.equal(fencedByOpeningDispatch(10, { at: 200, monotonicAt: 20 }, undefined), true)
  assert.equal(fencedByOpeningDispatch(10, { at: 200, monotonicAt: 20 }, 200), true)
  assert.equal(fencedByOpeningDispatch(10, { at: 200, monotonicAt: 20 }, 199), false)
  assert.equal(fencedByOpeningDispatch(20, { at: 200, monotonicAt: 20 }, undefined), false)

  // Replacement dispatch during verifiedOpeningStart fences pre-requeue observations.
  assert.deepEqual(
    decideOpeningIdleOutcome({
      idleAt: 250, idleObserved: 15, sample: { busyAt: 210 },
      beforeDispatch: { at: 200 },
      afterDispatch: { at: 200, monotonicAt: 20 },
      provedCreated: undefined,
      latestBoundary: 200,
    }),
    { kind: "unproved" },
  )

  // Deletion of the dispatch during verifiedOpeningStart still honors the prior monotonic fence.
  assert.deepEqual(
    decideOpeningIdleOutcome({
      idleAt: 250, idleObserved: 15, sample: { busyAt: 210 },
      beforeDispatch: { at: 200, monotonicAt: 20 },
      afterDispatch: undefined,
      provedCreated: undefined,
      latestBoundary: 200,
    }),
    { kind: "unproved" },
  )

  // Dated earlier proof survives dispatch replacement and authorizes recording.
  assert.deepEqual(
    decideOpeningIdleOutcome({
      idleAt: 250, idleObserved: 15, sample: { busyAt: 190 },
      beforeDispatch: { at: 200, monotonicAt: 20 },
      afterDispatch: { at: 300, monotonicAt: 30 },
      provedCreated: 180,
      latestBoundary: 180,
    }),
    { kind: "record", start: 190 },
  )

  // Execution predating a raised boundary after dispatch replacement is rejected.
  assert.deepEqual(
    decideOpeningIdleOutcome({
      idleAt: 350, idleObserved: 35, sample: { busyAt: 250 },
      beforeDispatch: { at: 200, monotonicAt: 20 },
      afterDispatch: { at: 300, monotonicAt: 30 },
      provedCreated: undefined,
      latestBoundary: 300,
    }),
    { kind: "reject" },
  )
})

for (const mode of ["post-dispatch", "pre-dispatch"] as const) {
  it(`opening authority: refreshes dispatch after assertCoordinator for non-idle signals (${mode})`, async () => {
    let time = Date.now(), contextReads = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    let messageID = ""
    let disposePeer: (() => void) | undefined
    try {
      const opening = await suspendedOpening(h, now)
      const { sid, store, peer, saved, current } = opening
      disposePeer = opening.disposePeer
      messageID = saved.messageID
      assert.equal(openingDispatches.has(messageID), false)
      Object.assign(h.ctx.session, {
        context: () => {
          contextReads++
          return Effect.succeed([])
        },
      })
      const beforeDispatch = time
      const origAssert = store.assertCoordinator.bind(store)
      store.assertCoordinator = (async (...args: Parameters<typeof origAssert>) => {
        store.assertCoordinator = origAssert
        const owner = await origAssert(...args)
        const dispatchAt = now()
        openingDispatches.set(messageID, { at: dispatchAt, monotonicAt: nextObservation() })
        h.sessions.get(sid)!.time = {
          busy: DateTime.makeUnsafe(mode === "post-dispatch" ? dispatchAt + 1 : beforeDispatch),
        }
        return owner
      }) as typeof store.assertCoordinator

      peer.autonomy.track(current())
      await peer.autonomy.queueUsage(
        work => work(),
        sid,
        mode === "post-dispatch" ? beforeDispatch + 10 : beforeDispatch,
        5,
        0.1,
      )
      if (mode === "post-dispatch") {
        assert.equal(current().autonomy.tokens, 5)
        assert.equal(contextReads, 0)
      } else {
        assert.equal(current().autonomy.tokens, 0)
        assert.equal(contextReads, 1)
      }
    } finally {
      disposePeer?.()
      if (messageID) openingDispatches.delete(messageID)
      await h.dispose()
    }
  })
}

for (const mode of ["joined-post-dispatch", "stale-pre-dispatch"] as const) {
  it(`opening authority: refreshes dispatch after assertCoordinator for idle signals (${mode})`, async () => {
    let time = Date.now(), freeze = false, contextReads = 0
    const now = () => (freeze ? time : ++time)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    let messageID = ""
    let disposePeer: (() => void) | undefined
    try {
      const opening = await suspendedOpening(h, now)
      const { sid, store, peer, saved, current } = opening
      disposePeer = opening.disposePeer
      messageID = saved.messageID
      assert.equal(openingDispatches.has(messageID), false)
      Object.assign(h.ctx.session, {
        context: () => {
          contextReads++
          return Effect.succeed([])
        },
      })
      let dispatched: { at: number; monotonicAt: number; idle?: boolean } | undefined
      const origAssert = store.assertCoordinator.bind(store)
      store.assertCoordinator = (async (...args: Parameters<typeof origAssert>) => {
        store.assertCoordinator = origAssert
        const owner = await origAssert(...args)
        const dispatchAt = now()
        dispatched = { at: dispatchAt, monotonicAt: nextObservation() }
        openingDispatches.set(messageID, dispatched)
        h.sessions.get(sid)!.time = {
          busy: DateTime.makeUnsafe(mode === "joined-post-dispatch" ? now() : dispatchAt),
        }
        if (mode === "joined-post-dispatch") {
          await peer.handleSessionIdle(sid, 1)
        }
        return owner
      }) as typeof store.assertCoordinator

      if (mode === "stale-pre-dispatch") {
        now()
        freeze = true
      }
      await peer.handleSessionIdle(sid, 1)
      freeze = false

      assert.ok(dispatched !== undefined)
      assert.equal(contextReads, 0)
      assert.equal(current().pendingInstruction?.messageID, messageID)
      if (mode === "joined-post-dispatch") {
        assert.ok(current().autonomy.backgroundAt !== undefined)
        assert.equal(dispatched.idle, true)
      } else {
        assert.equal(current().autonomy.backgroundAt, undefined)
        assert.equal(dispatched.idle, undefined)
      }
    } finally {
      disposePeer?.()
      if (messageID) openingDispatches.delete(messageID)
      await h.dispose()
    }
  })
}

for (const mode of ["fenced-without-proof", "dated-earlier-proof"] as const) {
  it(`opening authority: handles dispatch replacement during verifiedOpeningStart (${mode})`, async () => {
    let time = Date.now(), freeze = false
    const now = () => (freeze ? time : ++time)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    let messageID = ""
    let disposePeer: (() => void) | undefined
    try {
      const opening = await suspendedOpening(h, now)
      const { sid, peer, saved, current } = opening
      disposePeer = opening.disposePeer
      messageID = saved.messageID
      const createdAt = now()
      const busyAt = now()
      const initialAt = now()
      const initial: { at: number; created?: number; idle?: boolean } = mode === "dated-earlier-proof"
        ? { at: initialAt, created: createdAt }
        : { at: initialAt }
      let replacement: { at: number; monotonicAt: number; idle?: boolean } | undefined
      openingDispatches.set(messageID, initial)
      h.sessions.get(sid)!.time = {
        busy: DateTime.makeUnsafe(mode === "dated-earlier-proof" ? busyAt : initialAt),
      }
      const { get } = h.ctx.session
      Object.assign(h.ctx.session, {
        get: (i: Parameters<typeof get>[0]) => {
          if (i.sessionID !== sid) return get(i)
          Object.assign(h.ctx.session, { get })
          replacement = {
            at: mode === "dated-earlier-proof" ? now() : initialAt,
            monotonicAt: nextObservation(),
          }
          openingDispatches.set(messageID, replacement)
          return get(i)
        },
      })

      if (mode === "fenced-without-proof") freeze = true
      await peer.handleSessionIdle(sid, 1)
      freeze = false

      assert.ok(replacement !== undefined)
      assert.equal(initial.idle, undefined)
      if (mode === "dated-earlier-proof") {
        assert.ok(current().autonomy.backgroundAt !== undefined)
        assert.equal(replacement.idle, true)
      } else {
        assert.equal(current().autonomy.backgroundAt, undefined)
        assert.equal(replacement.idle, undefined)
      }
    } finally {
      disposePeer?.()
      if (messageID) openingDispatches.delete(messageID)
      await h.dispose()
    }
  })
}

it("opening authority: refreshed dispatch during assertCoordinator never bypasses pause or interruption", async () => {
  let time = Date.now()
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  let messageID = ""
  let disposePeer: (() => void) | undefined
  try {
    const opening = await suspendedOpening(h, now)
    const { m, sid, store, peer, saved, current } = opening
    disposePeer = opening.disposePeer
    messageID = saved.messageID
    const origAssert = store.assertCoordinator.bind(store)
    store.assertCoordinator = (async (...args: Parameters<typeof origAssert>) => {
      store.assertCoordinator = origAssert
      const owner = await origAssert(...args)
      const dispatchAt = now()
      openingDispatches.set(messageID, { at: dispatchAt, monotonicAt: nextObservation() })
      h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()) }
      await peer.handleSessionIdle(sid, 1)
      await store.update(m.id, undefined, cur => ({ ...cur, status: "paused" }))
      return owner
    }) as typeof store.assertCoordinator

    await peer.handleSessionIdle(sid, 1)

    assert.equal(current().status, "paused")
    assert.equal(current().autonomy.phase, "interrupted")
    assert.equal(current().autonomy.backgroundAt, undefined)
    assert.equal(openingDispatches.get(messageID)?.idle, undefined)
  } finally {
    disposePeer?.()
    if (messageID) openingDispatches.delete(messageID)
    await h.dispose()
  }
})
