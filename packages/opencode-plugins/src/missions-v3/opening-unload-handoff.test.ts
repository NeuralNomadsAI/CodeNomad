import assert from "node:assert/strict"
import { it } from "node:test"
import { setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect, type Schema } from "effect"
import { deliveryOwner } from "./autonomy"
import { readOpeningAck, retainOpeningProof, type OpeningAck } from "./opening-ack"
import { MissionRuntimeV3 } from "./runtime"
import { MissionNativeBridge } from "./runtime-helpers"
import { hubSlot } from "./runtime-hub"
import {
  idleReads, nextObservation, openingReadKey, openingReads, releaseOpeningRead,
  type OpeningIdle, type OpeningRead,
} from "./runtime-locks"
import { missionDocKey, type MissionDocV3 } from "./schema"
import { openingDispatches } from "./store"
import { createMockPluginHarness, harnessStore, tickArgs, waitUntil, type MockHarness } from "./test-harness"

const brief = { title: "Review", objective: "Verify" }
const schedules = [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }]

function runtimeFor(h: MockHarness, root: { projectID: string; projectCanonical: string }, now?: () => number, signal?: AbortSignal) {
  return new MissionRuntimeV3(h.ctx, harnessStore(h, root), { now, signal })
}

function openingAcks() {
  return hubSlot("helpers.openingAcknowledgements", () => new Map<string, OpeningAck>())
}

async function setupPendingOpening(now: () => number, withBackground: boolean, asRoot = false) {
  const setup = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  try {
    const root = await setup.callRpc("create", { ...brief, schedules })
    const m = asRoot ? root : await setup.callRpc("create", { ...brief, schedules, parentID: root.id })
    const sid: string = m.sessionID
    const autoID: string = m.schedules[0].automationID
    const store = harnessStore(setup, m)
    const key = missionDocKey(store.projectToken, m.id)
    const doc = () => setup.storageData.get(key) as MissionDocV3
    const { prompt } = setup.ctx.session
    Object.assign(setup.ctx.session, {
      prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.andThen(Effect.never)),
    })
    const tick = setup.callTool("codenomad_mission_tick", tickArgs(setup, autoID), sid, autoID)
    await waitUntil(() => setup.prompts.length === 1)
    const created = now()
    const busy = now()
    if (withBackground) {
      setup.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(busy) }
      await runtimeFor(setup, m, now).handleSessionIdle(sid, 1)
      assert.ok(doc().autonomy!.backgroundAt! > busy && busy > created)
    }
    await setup.callRpc("update", { missionID: root.id, scheduleEnabled: false })
    const { runID } = await tick
    await waitUntil(() => !!doc().pendingInstruction, 800)
    const saved = doc().pendingInstruction!
    assert.equal(saved.runID, runID)
    return {
      root, m, sid, runID, saved, created, busy, key,
      projectToken: store.projectToken,
      readKey: openingReadKey(store.projectToken, m.id, saved),
      sessions: setup.sessions,
      storageData: setup.storageData,
      doc,
    }
  } finally {
    await setup.dispose()
  }
}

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

for (const mode of ["confirmed-valid", "confirmed-stale", "confirmed-idleReads"] as const) {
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
      s.storageData.set(s.key, {
        ...cur,
        revision: cur.revision + 1,
        pendingInstruction: undefined,
        ...(mode === "confirmed-idleReads" ? { adoptedMarkerID: "marker_other" } : {}),
        autonomy: { ...cur.autonomy!, since: dispatchAt, openingSince: dispatchAt, backgroundAt: undefined },
      } as unknown as Schema.Json)
      if (mode === "confirmed-stale") {
        b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(dispatchAt - 10), idle: DateTime.makeUnsafe(dispatchAt + 15) }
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

for (const alreadyConfirmed of [false, true] as const) {
  it(`preserves acknowledged paused wait on takeover after Resume (${alreadyConfirmed ? "confirmed" : "pending"})`, async () => {
    let time = Date.now(), failB = true
    const now = () => ++time
    const s = await setupPendingOpening(now, true)
    const wait = s.doc().autonomy!.backgroundAt!
    let a: MockHarness | undefined, b: MockHarness | undefined
    try {
      const cur = s.doc()
      s.storageData.set(s.key, {
        ...cur, revision: cur.revision + 1, acknowledgedOpeningID: s.saved.messageID,
        autonomy: { ...cur.autonomy!, openingSince: s.created },
      } as unknown as Schema.Json)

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

      // Simulate Pause (stamping pausedWait) followed by Resume (advancing since while keeping wait & ack ID).
      const pausedDoc: MissionDocV3 = { ...s.doc(), status: "paused", revision: s.doc().revision + 1 }
      new MissionNativeBridge(a.ctx, harnessStore(a, s.m), now).releaseOpening(pausedDoc)
      const pausedIdle = readOpeningAck(s.projectToken, pausedDoc)?.idle
      assert.equal(pausedIdle?.pausedWait, wait)
      const resumedSince = now() + 100
      s.storageData.set(s.key, {
        ...pausedDoc, status: "running", revision: pausedDoc.revision + 1,
        pendingInstruction: alreadyConfirmed ? undefined : pausedDoc.pendingInstruction,
        autonomy: { ...pausedDoc.autonomy!, since: resumedSince },
      } as unknown as Schema.Json)
      openingReads.get(s.readKey)!.idle = pausedIdle
      failB = false
      await a.dispose()

      if (alreadyConfirmed) {
        await waitUntil(() => s.doc().autonomy!.backgroundAt === undefined && s.doc().autonomy!.turns === 1, 1500)
        assert.equal(b.prompts.length, 1)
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
    const s = await setupPendingOpening(now, true, asRoot)
    const ackKey = `${s.projectToken}:${s.m.id}`
    let b: MockHarness | undefined
    try {
      openingAcks().delete(ackKey)
      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const beforePin = s.doc()
      assert.equal(beforePin.nativeParentSessionID, undefined)
      const targetPin = asRoot ? (matching ? null : "sess_other_parent") : (matching ? s.root.sessionID : "sess_other_parent")
      const bGet = b.ctx.session.get
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
        get: (i: Parameters<typeof bGet>[0]) => {
          if (!pinned) {
            pinned = true
            const cur = s.doc()
            s.storageData.set(s.key, {
              ...cur, revision: cur.revision + 1, nativeParentSessionID: targetPin,
            } as unknown as Schema.Json)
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
    // Advance since past s.busy (as after Resume) so an undated message cannot authorize s.busy.
    const resumed: MissionDocV3 = {
      ...s.doc(), revision: s.doc().revision + 1,
      autonomy: { ...s.doc().autonomy!, since: s.busy + 50 },
    }
    s.storageData.set(s.key, resumed as unknown as Schema.Json)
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
