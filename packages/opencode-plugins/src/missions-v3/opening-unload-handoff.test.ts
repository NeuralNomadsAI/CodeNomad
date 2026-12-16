import assert from "node:assert/strict"
import { it } from "node:test"
import { setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect, type Schema } from "effect"
import { deliveryOwner } from "./autonomy"
import { readOpeningAck, retainOpeningProof, writeOpeningAck } from "./opening-ack"
import { MissionRuntimeV3 } from "./runtime"
import { MissionNativeBridge } from "./runtime-helpers"
import {
  idleReads, nextObservation, openingReads, releaseOpeningRead, withInstructionLock,
  type OpeningIdle, type OpeningRead,
} from "./runtime-locks"
import { type MissionDocV3 } from "./schema"
import { openingDispatches } from "./store"
import { createMockPluginHarness, harnessStore, waitUntil, type MockHarness } from "./test-harness"
import { openingAcks, runtimeFor, setupPendingOpening } from "./test-opening-unload"

it("retains poppedIdle on non-abandoned release via read.retainIdle without duplicating or resurrecting cleared ack", async () => {
  let time = Date.now(), takeOvers = 0, discarded = 0, explicitRetains = 0
  const now = () => ++time
  const s = await setupPendingOpening(now, false)
  const ackKey = `${s.projectToken}:${s.m.id}`
  const makeIdle = (): OpeningIdle => ({
    at: now(), observed: nextObservation(), owned: false,
    adopt: () => undefined, discard: () => { discarded++ },
    record: async () => false, replay: async () => undefined,
    takeOver: () => { takeOvers++; return true },
  })
  try {
    // 1. Non-abandoned release with retain=undefined uses read.retainIdle installed by retainOpeningProof.
    const idle1 = makeIdle()
    const read1: OpeningRead = { restoring: true, proof: { created: s.created }, idle: idle1 }
    openingReads.set(s.readKey, read1)
    retainOpeningProof({
      projectToken: s.projectToken, doc: s.doc(), saved: s.saved, read: read1, poppedIdle: idle1,
      owner: deliveryOwner(s.doc()), interrupted: false, openingStart: () => s.created,
    })
    assert.equal(openingAcks().get(ackKey)?.idle, undefined)
    read1.restoring = false
    assert.equal(releaseOpeningRead(s.readKey, read1, false), false)
    assert.equal(takeOvers, 0)
    assert.equal(discarded, 1)
    assert.equal(openingAcks().get(ackKey)?.idle, idle1)

    // 2. When explicit retain is provided, read.retainIdle is not duplicated.
    openingAcks().delete(ackKey)
    const idle2 = makeIdle()
    const read2: OpeningRead = { restoring: true, proof: { created: s.created }, idle: idle2 }
    openingReads.set(s.readKey, read2)
    retainOpeningProof({
      projectToken: s.projectToken, doc: s.doc(), saved: s.saved, read: read2, poppedIdle: idle2,
      owner: deliveryOwner(s.doc()), interrupted: false, openingStart: () => s.created,
    })
    read2.restoring = false
    releaseOpeningRead(s.readKey, read2, false, () => { explicitRetains++ })
    assert.equal(explicitRetains, 1)
    assert.equal(openingAcks().get(ackKey)?.idle, undefined)

    // 3. If the opening ack was cleared (invalidated/completed), read.retainIdle does not resurrect it.
    openingAcks().delete(ackKey)
    const idle3 = makeIdle()
    const read3: OpeningRead = { restoring: true, proof: { created: s.created }, idle: idle3 }
    openingReads.set(s.readKey, read3)
    retainOpeningProof({
      projectToken: s.projectToken, doc: s.doc(), saved: s.saved, read: read3, poppedIdle: idle3,
      owner: deliveryOwner(s.doc()), interrupted: false, openingStart: () => s.created,
    })
    openingAcks().delete(ackKey)
    read3.restoring = false
    releaseOpeningRead(s.readKey, read3, false)
    assert.equal(openingAcks().has(ackKey), false)
  } finally {
    openingReads.delete(s.readKey)
    openingAcks().delete(ackKey)
  }
})

for (const mode of ["confirmed-valid", "confirmed-stale", "confirmed-no-busy", "confirmed-idleReads"] as const) {
  it(`verifies opening takeover after confirmInstruction advances since (${mode})`, async () => {
    let time = Date.now(), failB = true, onIdleCalls = 0
    const now = () => ++time
    const s = await setupPendingOpening(now, false)
    const idleReadKey = `${s.projectToken}:${s.m.id}`
    let a: MockHarness | undefined, b: MockHarness | undefined
    try {
      a = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        failGoalRead: () => true,
      })
      Object.assign(a.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
      })
      await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await waitUntil(() => openingReads.get(s.readKey)?.restoring === true && !openingReads.get(s.readKey)?.result, 800)

      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const bGet = b.ctx.session.get
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([]),
        get: (i: Parameters<typeof bGet>[0]) => failB ? Effect.fail(new Error("session offline")) : bGet(i),
      })
      const dispatchAt = now() + 50
      time = dispatchAt + 20
      b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(dispatchAt + 5), idle: DateTime.makeUnsafe(dispatchAt + 15) }
      await runtimeFor(b, s.m, now).handleSessionIdle(s.sid, 0)
      assert.ok(openingReads.get(s.readKey)?.idle)

      const cur = s.doc()
      s.put({
        ...cur,
        revision: cur.revision + 1,
        pendingInstruction: undefined,
        ...(mode === "confirmed-idleReads" ? { adoptedMarkerID: "marker_other" } : {}),
        autonomy: { ...cur.autonomy!, since: dispatchAt, openingSince: dispatchAt, backgroundAt: undefined },
      })
      if (mode === "confirmed-stale") {
        b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(dispatchAt - 10), idle: DateTime.makeUnsafe(dispatchAt + 15) }
      } else if (mode === "confirmed-no-busy") {
        b.sessions.get(s.sid)!.time = { idle: DateTime.makeUnsafe(dispatchAt + 15) }
      }
      if (mode !== "confirmed-valid") {
        idleReads.set(idleReadKey, { renewed: false, onIdle: () => { onIdleCalls++ } })
      }
      failB = false
      await a.dispose()
      await waitUntil(() => !openingReads.has(s.readKey), 1000)

      if (mode === "confirmed-valid") {
        await waitUntil(() => s.doc().autonomy!.turns === 1, 1500)
        assert.equal(b.prompts.length, 1)
      } else {
        await delay(100)
        assert.equal(s.doc().autonomy!.turns, 0)
        assert.equal(b.prompts.length, 0)
        assert.equal(onIdleCalls, 0)
        assert.equal(idleReads.get(idleReadKey)?.renewed, false)
      }
    } finally {
      idleReads.delete(idleReadKey)
      await a?.dispose(); await b?.dispose()
    }
  })
}

for (const variant of ["pending", "confirmed", "confirmed-new-wait"] as const) {
  it(`preserves acknowledged paused wait on takeover after Resume (${variant})`, async () => {
    let time = Date.now(), failB = true
    const now = () => ++time
    const s = await setupPendingOpening(now, true)
    const wait = s.doc().autonomy!.backgroundAt!
    const replacedWait = wait + 50
    let a: MockHarness | undefined, b: MockHarness | undefined
    try {
      const cur = s.doc()
      s.put({
        ...cur, revision: cur.revision + 1, acknowledgedOpeningID: s.saved.messageID,
        autonomy: { ...cur.autonomy!, openingSince: s.created },
      })

      a = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        failGoalRead: () => true,
      })
      Object.assign(a.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
      })
      await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await waitUntil(() => openingReads.get(s.readKey)?.restoring === true && !openingReads.get(s.readKey)?.result, 800)

      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const bGet = b.ctx.session.get
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([]),
        get: (i: Parameters<typeof bGet>[0]) => failB ? Effect.fail(new Error("session offline")) : bGet(i),
      })
      b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy), idle: DateTime.makeUnsafe(now()) }
      await runtimeFor(b, s.m, now).handleSessionIdle(s.sid, 0)
      assert.ok(openingReads.get(s.readKey)?.idle)

      // Pause stamps pausedWait; Resume (and optional confirmation) goes through the real store
      // so store normalization strips acknowledgedOpeningID once pendingInstruction is cleared.
      const storeB = harnessStore(b, s.m)
      const pausedDoc = await storeB.update(s.m.id, undefined, doc => ({ ...doc, status: "paused" }))
      new MissionNativeBridge(a.ctx, harnessStore(a, s.m), now).releaseOpening(pausedDoc)
      const pausedIdle = readOpeningAck(s.projectToken, pausedDoc)?.idle
      assert.equal(pausedIdle?.pausedWait, wait)
      const resumedSince = now()
      await storeB.update(s.m.id, undefined, doc => ({
        ...doc,
        status: "running",
        pendingInstruction: variant === "pending" ? doc.pendingInstruction : undefined,
        autonomy: {
          ...doc.autonomy!,
          phase: "working",
          since: resumedSince,
          backgroundAt: variant === "confirmed-new-wait" ? replacedWait : wait,
        },
      }))
      assert.equal(s.doc().acknowledgedOpeningID, variant === "pending" ? s.saved.messageID : undefined)
      openingReads.get(s.readKey)!.idle = pausedIdle
      failB = false
      await a.dispose()

      if (variant === "confirmed") {
        await waitUntil(() => s.doc().autonomy!.backgroundAt === undefined && s.doc().autonomy!.turns === 1, 1500)
        assert.equal(b.prompts.length, 1)
      } else if (variant === "confirmed-new-wait") {
        await waitUntil(() => !openingReads.has(s.readKey), 1000)
        await delay(100)
        assert.equal(s.doc().autonomy!.turns, 0)
        assert.equal(s.doc().autonomy!.backgroundAt, replacedWait)
        assert.equal(b.prompts.length, 0)
      } else {
        await waitUntil(() => !s.doc().pendingInstruction && s.doc().autonomy!.backgroundAt === undefined, 1500)
        assert.equal(s.doc().autonomy!.backgroundAt, undefined)
      }
    } finally {
      await a?.dispose(); await b?.dispose()
    }
  })
}

for (const kind of ["child-match", "child-mismatch", "root-match", "root-mismatch"] as const) {
  it(`honors attested DeliveryOwner for joined idle recordOpeningBackground and matchesOpeningCompletion (${kind})`, async () => {
    let time = Date.now(), pinned = false
    const now = () => ++time
    const asRoot = kind.startsWith("root-")
    const matching = kind.endsWith("-match")
    const s = await setupPendingOpening(now, true)
    const ackKey = `${s.projectToken}:${s.m.id}`
    let b: MockHarness | undefined
    try {
      openingAcks().delete(ackKey)
      if (asRoot) {
        const cur = s.doc()
        s.put({ ...cur, revision: cur.revision + 1, parentID: null, rootID: cur.id, autoReport: false })
        s.sessions.get(s.sid)!.parentID = undefined
      }
      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const beforePin = s.doc()
      assert.equal(beforePin.nativeParentSessionID, undefined)
      if (asRoot) {
        assert.equal(beforePin.parentID, null)
        assert.equal(s.sessions.get(s.sid)!.parentID, undefined)
      }
      const targetPin = asRoot ? (matching ? null : "sess_other_parent") : (matching ? s.root.sessionID : "sess_other_parent")
      const bGet = b.ctx.session.get
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
        get: (i: Parameters<typeof bGet>[0]) => {
          if (!pinned) {
            pinned = true
            const cur = s.doc()
            s.put({ ...cur, revision: cur.revision + 1, nativeParentSessionID: targetPin })
          }
          return bGet(i)
        },
      })
      // Unconfirmed dispatch carries inherited parent (without any openingAck) when joined idle runs.
      openingDispatches.set(s.saved.messageID, {
        at: s.created, created: s.created, confirmed: true, refused: false,
        inherited: asRoot ? undefined : s.root.sessionID,
      })
      b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy), idle: DateTime.makeUnsafe(now()) }
      await runtimeFor(b, s.m, now).handleSessionIdle(s.sid, 0)
      assert.equal(pinned, true)
      assert.equal(s.doc().autonomy!.backgroundAt === undefined, matching)

      const owner = deliveryOwner(beforePin)
      if (!asRoot) owner.inherited = s.root.sessionID
      const confirmed: MissionDocV3 = {
        ...s.doc(), revision: s.doc().revision + 1, pendingInstruction: undefined,
        autonomy: { ...s.doc().autonomy!, backgroundAt: beforePin.autonomy!.backgroundAt },
      }
      const bridge = new MissionNativeBridge(b.ctx, harnessStore(b, s.m), now)
      assert.equal(
        bridge.matchesOpeningCompletion(beforePin, confirmed, s.busy, { owned: false, wait: beforePin.autonomy!.backgroundAt, owner }),
        matching,
      )
    } finally {
      openingDispatches.delete(s.saved.messageID)
      openingAcks().delete(ackKey)
      await b?.dispose()
    }
  })
}

it("memorizes undated exact message as delivery proof without authorizing activity", async () => {
  let time = Date.now()
  const now = () => ++time
  const s = await setupPendingOpening(now, false)
  const ackKey = `${s.projectToken}:${s.m.id}`
  let a: MockHarness | undefined
  try {
    // Remove the independent dispatch boundary (openingSince) and advance since past s.busy
    // so an undated exact message alone cannot authorize earlier activity.
    const resumed = s.put({
      ...s.doc(), revision: s.doc().revision + 1,
      autonomy: { ...s.doc().autonomy!, openingSince: undefined, since: s.busy + 50 },
    })
    assert.equal(resumed.autonomy!.openingSince, undefined)
    openingAcks().delete(ackKey)
    a = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
    })
    Object.assign(a.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: s.saved.messageID }]),
    })
    a.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy) }
    openingReads.set(s.readKey, { restoring: true })
    const bridge = new MissionNativeBridge(a.ctx, harnessStore(a, s.m), now)
    const accepted = await bridge.acceptsOpeningSignal(resumed, s.busy)
    assert.equal(accepted, false)
    const ack = readOpeningAck(s.projectToken, resumed)
    assert.ok(ack, "undated exact message must be memorized as delivery proof")
    assert.equal(ack.created, undefined)
    assert.equal(ack.at, undefined)
  } finally {
    openingReads.delete(s.readKey)
    openingDispatches.delete(s.saved.messageID)
    openingAcks().delete(ackKey)
    await a?.dispose()
  }
})

for (const present of [true, false] as const) {
  it(`attests and memorizes proof on unconfirmed dispatch.at + ownsExecution without read.idle (${present ? "found" : "absent"})`, async () => {
    let time = Date.now(), enteredGet = false
    const now = () => ++time
    let hitGet!: () => void, releaseGet!: () => void
    const waitGet = new Promise<void>(r => { hitGet = r })
    const gateGet = new Promise<void>(r => { releaseGet = r })
    const s = await setupPendingOpening(now, false)
    const ackKey = `${s.projectToken}:${s.m.id}`
    const aController = new AbortController()
    let a: MockHarness | undefined, b: MockHarness | undefined
    try {
      a = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const storeA = harnessStore(a, s.m)
      const realGet = storeA.get.bind(storeA)
      storeA.get = async (id, retry) => {
        if (id === s.m.id && openingReads.has(s.readKey) && !enteredGet) {
          enteredGet = true
          hitGet()
          await gateGet
          throw new Error("storage offline")
        }
        return realGet(id, retry)
      }
      void new MissionRuntimeV3(a.ctx, storeA, { now, signal: aController.signal }).reconcileStartup({ missionIDs: [s.m.id] })
      await waitGet

      // Unconfirmed dispatch.at exists while restoreInstruction is suspended outside store.lock.
      const dispatchAt = now() + 50
      openingDispatches.set(s.saved.messageID, { at: dispatchAt, monotonicAt: nextObservation(), confirmed: false, refused: false })
      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed(present ? [{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }] : []),
      })
      b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy) }
      await new MissionNativeBridge(b.ctx, harnessStore(b, s.m), now).ownsExecution(s.doc(), s.busy)

      aController.abort()
      await a.dispose()
      releaseGet()
      await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)

      const ack = readOpeningAck(s.projectToken, s.doc())
      if (present) {
        assert.ok(ack, "dated proof found by ownsExecution must survive Location A unload")
        assert.equal(ack.created, s.created)
        assert.equal(ack.inherited, s.root.sessionID)
      } else {
        assert.equal(ack, undefined, "absent context read must never memorize opening proof")
      }
    } finally {
      releaseGet()
      aController.abort()
      openingReads.delete(s.readKey)
      openingDispatches.delete(s.saved.messageID)
      openingAcks().delete(ackKey)
      await a?.dispose(); await b?.dispose()
    }
  })
}

for (const mode of ["cleared-by-confirm", "replaced-wait", "replay-clear-unavailable"] as const) {
  it(`handles wait clear/replacement on opening takeover and replay clear-unavailable (${mode})`, async () => {
    let time = Date.now(), failB = true, confirmedDuringCheck = false, clearFailed = false
    const now = () => ++time
    const s = await setupPendingOpening(now, true)
    const wait = s.doc().autonomy!.backgroundAt!
    const replacedWait = wait + 50
    let a: MockHarness | undefined, b: MockHarness | undefined
    try {
      a = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        failGoalRead: () => true,
      })
      Object.assign(a.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
      })
      await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await waitUntil(() => openingReads.get(s.readKey)?.restoring === true && !openingReads.get(s.readKey)?.result, 800)

      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const bGet = b.ctx.session.get
      const bSet = b.ctx.storage.set
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
        get: (i: Parameters<typeof bGet>[0]) => {
          if (failB) return Effect.fail(new Error("session offline"))
          if (mode === "replay-clear-unavailable" && !confirmedDuringCheck) {
            confirmedDuringCheck = true
            const cur = s.doc()
            s.put({
              ...cur, revision: cur.revision + 1, pendingInstruction: undefined, acknowledgedOpeningID: undefined,
              autonomy: { ...cur.autonomy!, since: s.created, openingSince: s.created, backgroundAt: wait },
            })
          }
          return bGet(i)
        },
      })
      Object.assign(b.ctx.storage, {
        set: (key: string, value: Schema.Json) => {
          const next = value as unknown as MissionDocV3
          if (mode === "replay-clear-unavailable" && key === s.key && !clearFailed
            && !next.pendingInstruction && next.autonomy?.backgroundAt === undefined && next.autonomy?.turns === 0) {
            clearFailed = true
            return bSet(key, value).pipe(Effect.andThen(Effect.fail(new Error("clear response lost"))))
          }
          return bSet(key, value)
        },
      })
      b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy), idle: DateTime.makeUnsafe(now()) }
      await runtimeFor(b, s.m, now).handleSessionIdle(s.sid, 0)
      assert.ok(openingReads.get(s.readKey)?.idle)

      if (mode !== "replay-clear-unavailable") {
        await harnessStore(b, s.m).update(s.m.id, undefined, doc => ({
          ...doc,
          pendingInstruction: undefined,
          autonomy: {
            ...doc.autonomy!,
            since: s.created,
            openingSince: s.created,
            backgroundAt: mode === "cleared-by-confirm" ? undefined : replacedWait,
          },
        }))
      }
      failB = false
      await a.dispose()
      await waitUntil(() => !openingReads.has(s.readKey), 1000)

      if (mode === "replaced-wait") {
        await delay(100)
        assert.equal(s.doc().autonomy!.turns, 0)
        assert.equal(s.doc().autonomy!.backgroundAt, replacedWait)
        assert.equal(b.prompts.length, 0)
      } else {
        await waitUntil(() => s.doc().autonomy!.turns === 1, 1500)
        assert.equal(b.prompts.length, 1)
        if (mode === "replay-clear-unavailable") assert.equal(clearFailed, true)
      }
    } finally {
      openingReads.delete(s.readKey)
      openingDispatches.delete(s.saved.messageID)
      await a?.dispose(); await b?.dispose()
    }
  })
}

for (const outcome of ["matching-pin", "different-parent", "adopted"] as const) {
  it(`honors dispatch.inherited without existingAck on first child move during ownsExecution (${outcome})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const s = await setupPendingOpening(now, false)
    const ackKey = `${s.projectToken}:${s.m.id}`
    let b: MockHarness | undefined
    try {
      openingAcks().delete(ackKey)
      const beforeMove = s.doc()
      assert.equal(beforeMove.nativeParentSessionID, undefined)
      const dispatchAt = now() + 50
      const cur = s.doc()
      const mutated = outcome === "adopted"
        ? { ...cur, revision: cur.revision + 1, adoptedMarkerID: "marker_other" }
        : {
          ...cur, revision: cur.revision + 1, parentID: null, rootID: cur.id, autoReport: false,
          nativeParentSessionID: outcome === "matching-pin" ? s.root.sessionID : "sess_other_parent",
        }
      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
      })
      b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy) }
      const peer = new MissionNativeBridge(b.ctx, harnessStore(b, s.m), now)
      await withInstructionLock(s.projectToken, s.m.id, s.saved, async () => {
        openingDispatches.set(s.saved.messageID, {
          at: dispatchAt, monotonicAt: nextObservation(), confirmed: false, refused: false, inherited: s.root.sessionID,
        })
        s.put(mutated)
        await peer.ownsExecution(beforeMove, s.busy)
      })

      const ack = readOpeningAck(s.projectToken, s.doc())
      if (outcome === "matching-pin") {
        assert.ok(ack, "attested dispatch.inherited must memorize proof across first child move without existingAck")
        assert.equal(ack.created, s.created)
        assert.equal(ack.nativeParentSessionID, s.root.sessionID)
      } else {
        assert.equal(ack, undefined)
      }
    } finally {
      openingReads.delete(s.readKey)
      openingDispatches.delete(s.saved.messageID)
      openingAcks().delete(ackKey)
      await b?.dispose()
    }
  })
}

for (const outcome of ["matching-pin", "different-parent", "adopted"] as const) {
  it(`preserves prior.opening.owner inherited filiation when takeover recreates idleOwner (${outcome})`, async () => {
    let time = Date.now(), failB = true, takeOverScans = 0, moved = false
    const now = () => ++time
    const s = await setupPendingOpening(now, true)
    const ackKey = `${s.projectToken}:${s.m.id}`
    let a: MockHarness | undefined, b: MockHarness | undefined
    try {
      a = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        failGoalRead: () => true,
      })
      Object.assign(a.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
      })
      await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await waitUntil(() => openingReads.get(s.readKey)?.restoring === true && !openingReads.get(s.readKey)?.result, 800)

      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const bGet = b.ctx.session.get
      const bScan = b.ctx.storage.scan
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
        get: (i: Parameters<typeof bGet>[0]) => failB ? Effect.fail(new Error("session offline")) : bGet(i),
      })
      Object.assign(b.ctx.storage, {
        scan: (i: Parameters<typeof bScan>[0]) => {
          if (!failB) {
            takeOverScans++
            // Scan 1 is findOwnerBySessionID (unpinned doc -> idleOwner recreated from prior.opening.owner).
            // Scan 2 is assertCoordinator inside acceptsOpeningSignal (after first child move or adoption).
            if (takeOverScans === 2 && !moved) {
              moved = true
              const cur = s.doc()
              const mutated = outcome === "adopted"
                ? { ...cur, revision: cur.revision + 1, adoptedMarkerID: "marker_other" }
                : {
                  ...cur, revision: cur.revision + 1, parentID: null, rootID: cur.id, autoReport: false,
                  nativeParentSessionID: outcome === "matching-pin" ? s.root.sessionID : "sess_other_parent",
                }
              s.put(mutated)
            }
          }
          return bScan(i)
        },
      })
      b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy), idle: DateTime.makeUnsafe(now()) }
      await runtimeFor(b, s.m, now).handleSessionIdle(s.sid, 0)
      assert.equal(openingReads.get(s.readKey)?.idle?.owner?.inherited, s.root.sessionID)

      // Clear OpeningAck so only prior.opening.owner carries inherited filiation into takeover.
      openingAcks().delete(ackKey)
      failB = false
      await a.dispose()
      await waitUntil(() => moved, 1000)

      if (outcome === "matching-pin") {
        await waitUntil(() => s.doc().autonomy!.backgroundAt === undefined, 1500)
      } else {
        await delay(100)
        assert.notEqual(s.doc().autonomy!.backgroundAt, undefined)
      }
    } finally {
      openingReads.delete(s.readKey)
      openingDispatches.delete(s.saved.messageID)
      openingAcks().delete(ackKey)
      await a?.dispose(); await b?.dispose()
    }
  })
}

it("preserves pausedWait on a single idle identity across releaseOpening, retainIdle, and same-observed writeOpeningAck", async () => {
  let time = Date.now()
  const now = () => ++time
  const s = await setupPendingOpening(now, true)
  const ackKey = `${s.projectToken}:${s.m.id}`
  const wait = s.doc().autonomy!.backgroundAt!
  let a: MockHarness | undefined
  try {
    const acknowledged = s.put({ ...s.doc(), revision: s.doc().revision + 1, acknowledgedOpeningID: s.saved.messageID })
    const paused = s.put({ ...acknowledged, status: "paused", revision: acknowledged.revision + 1 })
    const observed = nextObservation()
    const idle: OpeningIdle = {
      at: now(), observed, owned: false,
      adopt: () => undefined, discard: () => undefined,
      record: async () => false, replay: async () => undefined, takeOver: () => true,
    }
    const read: OpeningRead = { restoring: true, proof: { created: s.created }, idle }
    openingReads.set(s.readKey, read)
    retainOpeningProof({
      projectToken: s.projectToken, doc: acknowledged, saved: s.saved, read, poppedIdle: idle,
      owner: deliveryOwner(acknowledged), interrupted: false, openingStart: () => s.created,
    })

    a = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
    })
    new MissionNativeBridge(a.ctx, harnessStore(a, s.m), now).releaseOpening(paused)
    assert.equal(idle.pausedWait, wait)
    assert.equal(readOpeningAck(s.projectToken, paused)?.idle, idle)

    // Non-abandoned release invoking read.retainIdle must keep pausedWait intact.
    read.restoring = false
    releaseOpeningRead(s.readKey, read, false)
    assert.equal(readOpeningAck(s.projectToken, paused)?.idle?.pausedWait, wait)

    // Even a distinct OpeningIdle with the same observed and no pausedWait cannot clobber pausedWait,
    // regardless of write order.
    const unstamped: OpeningIdle = { ...idle, pausedWait: undefined }
    writeOpeningAck(s.projectToken, paused, { idle: unstamped })
    assert.equal(readOpeningAck(s.projectToken, paused)?.idle?.pausedWait, wait)

    openingAcks().delete(ackKey)
    writeOpeningAck(s.projectToken, paused, { idle: { ...idle, pausedWait: undefined } })
    writeOpeningAck(s.projectToken, paused, { idle: { ...idle, pausedWait: wait } })
    assert.equal(readOpeningAck(s.projectToken, paused)?.idle?.pausedWait, wait)
  } finally {
    openingReads.delete(s.readKey)
    openingAcks().delete(ackKey)
    await a?.dispose()
  }
})
