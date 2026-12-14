import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn, setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect, type Schema } from "effect"
import { deliveryOwner } from "./autonomy"
import { matchesIdleTarget } from "./idle-handoff"
import { readOpeningAck, retainOpeningProof, type OpeningAck } from "./opening-ack"
import { MissionNativeBridge } from "./runtime-helpers"
import { hubSlot } from "./runtime-hub"
import { nextObservation, openingReadKey, openingReads, releaseOpeningRead, type OpeningIdle, type OpeningRead } from "./runtime-locks"
import { MissionRuntimeV3 } from "./runtime"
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

async function setupPendingOpening(now: () => number, withBackground: boolean) {
  const setup = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  try {
    const root = await setup.callRpc("create", { ...brief, schedules })
    const m = await setup.callRpc("create", { ...brief, schedules, parentID: root.id })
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
    assert.equal(doc().status, "running")
    assert.equal(doc().acknowledgedOpeningID, undefined)
    assert.equal(openingDispatches.has(saved.messageID), false)
    return {
      root,
      m,
      sid,
      runID,
      saved,
      created,
      busy,
      key,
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

for (const stage of ["autonomousAdmission", "resolveWaitSince"] as const) {
  it(`preserves dated opening proof when Location A unloads during ${stage} before confirmInstruction`, async () => {
    let time = Date.now(), entered = false, sessionReads = 0
    const now = () => ++time
    let hit!: () => void, release!: () => void
    const waiting = new Promise<void>(resolve => { hit = resolve })
    const gate = new Promise<void>(resolve => { release = resolve })
    const s = await setupPendingOpening(now, true)
    const attempts: Array<string | undefined> = []
    let a: MockHarness | undefined
    let b: MockHarness | undefined
    try {
      a = await createMockPluginHarness({
        autonomous: true,
        skipStartupReconcile: true,
        now,
        sessions: s.sessions,
        storageData: s.storageData,
        beforeGoalRead: async sessionID => {
          if (stage !== "autonomousAdmission" || sessionID !== s.sid || entered) return
          entered = true
          hit()
          await gate
        },
      })
      const aPrompt = a.ctx.session.prompt
      const aGet = a.ctx.session.get
      Object.assign(a.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
        prompt: (i: Parameters<typeof aPrompt>[0]) => {
          attempts.push(i.id)
          return aPrompt(i)
        },
        get: (i: Parameters<typeof aGet>[0]) => {
          if (stage === "resolveWaitSince" && i.sessionID === s.sid && ++sessionReads === 2) {
            hit()
            return Effect.promise(() => gate).pipe(Effect.andThen(aGet(i)))
          }
          return aGet(i)
        },
      })
      await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await waiting
      assert.equal(openingDispatches.get(s.saved.messageID)?.created, s.created)
      assert.deepEqual(s.doc().pendingInstruction, s.saved)
      await a.dispose()
      release()
      await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)
      assert.equal(openingDispatches.has(s.saved.messageID), false)
      assert.deepEqual(s.doc().pendingInstruction, s.saved)
      assert.equal(s.doc().acknowledgedOpeningID, undefined)

      b = await createMockPluginHarness({
        autonomous: true,
        skipStartupReconcile: true,
        now,
        sessions: s.sessions,
        storageData: s.storageData,
      })
      const bPrompt = b.ctx.session.prompt
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([]),
        prompt: (i: Parameters<typeof bPrompt>[0]) => {
          attempts.push(i.id)
          return bPrompt(i)
        },
      })
      const peerB = runtimeFor(b, s.m, now)
      await peerB.reconcileStartup({ missionIDs: [s.m.id] })
      await waitUntil(() => !s.doc().pendingInstruction, 800)
      assert.deepEqual(attempts, [])
      assert.equal(s.doc().autonomy!.openingSince, s.created)
      assert.ok(s.doc().autonomy!.backgroundAt !== undefined)
      assert.equal(s.doc().autonomy!.turns, 0)

      await peerB.handleSessionIdle(s.sid, 0)
      await waitUntil(() => s.doc().autonomy!.backgroundAt === undefined && s.doc().autonomy!.turns === 1, 800)
      assert.deepEqual(attempts, [])
      assert.equal(b.prompts.length, 1)
      assert.equal(s.doc().autonomy!.openingSince, undefined)
      assert.equal(s.doc().autonomy!.turns, 1)
      assert.equal(s.doc().runs[0]!.id, s.runID)
    } finally {
      release()
      await a?.dispose()
      await b?.dispose()
    }
  })
}

it("verifies background-work completion directly on Location B after Location A unloads before confirmInstruction", async () => {
  let time = Date.now(), entered = false
  const now = () => ++time
  let hit!: () => void, release!: () => void
  const waiting = new Promise<void>(resolve => { hit = resolve })
  const gate = new Promise<void>(resolve => { release = resolve })
  const s = await setupPendingOpening(now, true)
  const attempts: Array<string | undefined> = []
  let a: MockHarness | undefined
  let b: MockHarness | undefined
  try {
    a = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now,
      sessions: s.sessions,
      storageData: s.storageData,
      beforeGoalRead: async sessionID => {
        if (sessionID !== s.sid || entered) return
        entered = true
        hit()
        await gate
      },
    })
    Object.assign(a.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
    })
    await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
    await waiting
    await a.dispose()
    release()
    await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)

    b = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now,
      sessions: s.sessions,
      storageData: s.storageData,
    })
    const bPrompt = b.ctx.session.prompt
    const bSet = b.ctx.storage.set
    let confirmedOpeningSince: number | undefined
    Object.assign(b.ctx.storage, {
      set: (key: string, value: Parameters<typeof bSet>[1]) => {
        const doc = value as { id?: string; pendingInstruction?: unknown; autonomy?: { turns?: number; openingSince?: number } }
        if (doc?.id === s.m.id && !doc.pendingInstruction && doc.autonomy?.turns === 0) {
          confirmedOpeningSince = doc.autonomy.openingSince
        }
        return bSet(key, value)
      },
    })
    Object.assign(b.ctx.session, {
      context: () => Effect.succeed([]),
      prompt: (i: Parameters<typeof bPrompt>[0]) => {
        attempts.push(i.id)
        return bPrompt(i)
      },
    })
    b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy), idle: DateTime.makeUnsafe(now()) }
    await runtimeFor(b, s.m, now).handleSessionIdle(s.sid, 0)
    await waitUntil(() => !s.doc().pendingInstruction && s.doc().autonomy!.backgroundAt === undefined && s.doc().autonomy!.turns === 1, 800)
    assert.deepEqual(attempts, [])
    assert.equal(b.prompts.length, 1)
    assert.equal(confirmedOpeningSince, s.created)
    assert.equal(s.doc().autonomy!.openingSince, undefined)
    assert.equal(s.doc().autonomy!.turns, 1)
    assert.equal(s.doc().runs[0]!.id, s.runID)
  } finally {
    release()
    await a?.dispose()
    await b?.dispose()
  }
})

for (const cause of ["context-error", "empty-cancelled"] as const) {
  it(`does not memorize positive opening proof on uncertainty during Location A unload (${cause})`, async () => {
    let time = Date.now(), entered = false
    const now = () => ++time
    let hit!: () => void, release!: () => void
    const waiting = new Promise<void>(resolve => { hit = resolve })
    const gate = new Promise<void>(resolve => { release = resolve })
    const s = await setupPendingOpening(now, false)
    const ackKey = `${s.projectToken}:${s.m.id}`
    const attempts: Array<string | undefined> = []
    let a: MockHarness | undefined
    let b: MockHarness | undefined
    try {
      a = await createMockPluginHarness({
        autonomous: true,
        skipStartupReconcile: true,
        now,
        sessions: s.sessions,
        storageData: s.storageData,
      })
      Object.assign(a.ctx.session, {
        context: () => {
          if (cause === "context-error" && !entered) {
            entered = true
            hit()
            return Effect.promise(() => gate).pipe(Effect.andThen(Effect.fail(new Error("context offline"))))
          }
          return Effect.succeed([])
        },
        prompt: () => {
          if (cause === "empty-cancelled" && !entered) {
            entered = true
            hit()
            return Effect.promise(() => gate).pipe(Effect.andThen(Effect.never))
          }
          return Effect.fail(new Error("unexpected prompt on A"))
        },
      })
      await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await waiting
      await a.dispose()
      release()
      await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)
      assert.equal(openingAcks().has(ackKey), false)

      b = await createMockPluginHarness({
        autonomous: true,
        skipStartupReconcile: true,
        now,
        sessions: s.sessions,
        storageData: s.storageData,
      })
      const bPrompt = b.ctx.session.prompt
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([]),
        prompt: (i: Parameters<typeof bPrompt>[0]) => {
          attempts.push(i.id)
          return bPrompt(i)
        },
      })
      await runtimeFor(b, s.m, now).reconcileStartup({ missionIDs: [s.m.id] })
      await waitUntil(() => !s.doc().pendingInstruction, 800)
      assert.deepEqual(attempts, [s.saved.messageID])
    } finally {
      release()
      await a?.dispose()
      await b?.dispose()
    }
  })
}

it("does not memorize positive opening proof when delivery owner changed before admission", async () => {
  let time = Date.now(), entered = false
  const now = () => ++time
  let hit!: () => void, release!: () => void
  const waiting = new Promise<void>(resolve => { hit = resolve })
  const gate = new Promise<void>(resolve => { release = resolve })
  const s = await setupPendingOpening(now, false)
  const ackKey = `${s.projectToken}:${s.m.id}`
  let a: MockHarness | undefined
  try {
    a = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now,
      sessions: s.sessions,
      storageData: s.storageData,
    })
    Object.assign(a.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]).pipe(
        Effect.tap(() => Effect.promise(async () => {
          if (entered) return
          entered = true
          hit()
          await gate
        })),
      ),
    })
    await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
    await waiting
    const prev = s.doc()
    s.storageData.set(s.key, { ...prev, revision: prev.revision + 1, adoptedMarkerID: "marker_other" } as unknown as Schema.Json)
    release()
    await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)
    await nextTurn()
    assert.equal(openingAcks().has(ackKey), false)
  } finally {
    release()
    await a?.dispose()
  }
})

it("does not bypass a user interruption when Location A unloads during autonomousAdmission", async () => {
  let time = Date.now(), entered = false
  const now = () => ++time
  let hit!: () => void, release!: () => void
  const waiting = new Promise<void>(resolve => { hit = resolve })
  const gate = new Promise<void>(resolve => { release = resolve })
  const s = await setupPendingOpening(now, false)
  const attempts: Array<string | undefined> = []
  let a: MockHarness | undefined
  let b: MockHarness | undefined
  try {
    a = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now,
      sessions: s.sessions,
      storageData: s.storageData,
      beforeGoalRead: async sessionID => {
        if (sessionID !== s.sid || entered) return
        entered = true
        hit()
        await gate
      },
    })
    Object.assign(a.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
    })
    b = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now,
      sessions: s.sessions,
      storageData: s.storageData,
    })
    const bPrompt = b.ctx.session.prompt
    Object.assign(b.ctx.session, {
      context: () => Effect.succeed([]),
      prompt: (i: Parameters<typeof bPrompt>[0]) => {
        attempts.push(i.id)
        return bPrompt(i)
      },
    })
    await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
    await waiting
    await b.emitUserInterrupt(s.sid)
    await waitUntil(() => s.doc().status === "paused", 800)
    await a.dispose()
    release()
    await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)

    await runtimeFor(b, s.m, now).reconcileStartup({ missionIDs: [s.m.id] })
    await nextTurn()
    await nextTurn()
    assert.equal(s.doc().status, "paused")
    assert.equal(s.doc().autonomy!.phase, "interrupted")
    assert.deepEqual(s.doc().pendingInstruction, s.saved)
    assert.deepEqual(attempts, [])
    assert.equal(b.prompts.length, 0)
  } finally {
    release()
    await a?.dispose()
    await b?.dispose()
  }
})

for (const matchingPin of [true, false] as const) {
  it(`preserves attested owner.inherited across nativeParentSessionID pin during autonomousAdmission (${matchingPin ? "same" : "different"} parent)`, async () => {
    let time = Date.now(), hitA1 = false, hitA2 = false, pinned = false, a2Scans = 0
    const now = () => ++time
    let mark1!: () => void, free1!: () => void, mark2!: () => void, free2!: () => void
    const wait1 = new Promise<void>(r => { mark1 = r })
    const gate1 = new Promise<void>(r => { free1 = r })
    const wait2 = new Promise<void>(r => { mark2 = r })
    const gate2 = new Promise<void>(r => { free2 = r })
    const s = await setupPendingOpening(now, false)
    const ackKey = `${s.projectToken}:${s.m.id}`
    const attempts: Array<string | undefined> = []
    let a1: MockHarness | undefined, a2: MockHarness | undefined, b: MockHarness | undefined
    try {
      a1 = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        beforeGoalRead: async sessionID => {
          if (sessionID !== s.sid || hitA1) return
          hitA1 = true; mark1(); await gate1
        },
      })
      Object.assign(a1.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
      })
      await a1.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await wait1
      await a1.dispose()
      free1()
      await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)
      assert.equal(openingAcks().get(ackKey)?.inherited, s.root.sessionID)

      a2 = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        beforeGoalRead: async sessionID => {
          if (sessionID !== s.sid || hitA2) return
          hitA2 = true; mark2(); await gate2
        },
      })
      const a2Get = a2.ctx.storage.get
      const a2Scan = a2.ctx.storage.scan
      Object.assign(a2.ctx.session, { context: () => Effect.succeed([]) })
      Object.assign(a2.ctx.storage, {
        scan: (i: Parameters<typeof a2Scan>[0]) => { a2Scans++; return a2Scan(i) },
        get: (key: string) => a2Get(key).pipe(Effect.tap(() => Effect.sync(() => {
          if (pinned || key !== s.key) return
          pinned = true
          const cur = s.doc()
          const targetParent = matchingPin ? s.root.sessionID : "sess_other_parent"
          s.storageData.set(s.key, { ...cur, revision: cur.revision + 1, parentID: null, nativeParentSessionID: targetParent } as unknown as Schema.Json)
        }))),
      })
      await runtimeFor(a2, s.m, now).reconcileStartup({ missionIDs: [s.m.id] })
      if (matchingPin) {
        await wait2
        await a2.dispose()
        free2()
      }
      await waitUntil(() => pinned && a2Scans >= 2 && !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)
      if (matchingPin) assert.equal(openingAcks().get(ackKey)?.inherited, s.root.sessionID)

      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const bPrompt = b.ctx.session.prompt
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([]),
        prompt: (i: Parameters<typeof bPrompt>[0]) => { attempts.push(i.id); return bPrompt(i) },
      })
      const peerB = runtimeFor(b, s.m, now)
      await peerB.reconcileStartup({ missionIDs: [s.m.id] })
      await waitUntil(() => !s.doc().pendingInstruction, 800)
      if (matchingPin) {
        assert.deepEqual(attempts, [])
        assert.equal(s.doc().autonomy!.openingSince, s.created)
        assert.equal(s.doc().autonomy!.turns, 0)
      } else {
        assert.deepEqual(attempts, [s.saved.messageID])
      }
    } finally {
      free1(); free2()
      await a1?.dispose(); await a2?.dispose(); await b?.dispose()
    }
  })
}

for (const ownerChanged of [false, true] as const) {
  it(`retains peer proof recognized during promptMission before revocation (${ownerChanged ? "invalidated owner" : "valid owner"})`, async () => {
    let time = Date.now(), entered = false, gets = 0
    const now = () => ++time
    let hit!: () => void, release!: () => void
    const waiting = new Promise<void>(r => { hit = r })
    const gate = new Promise<void>(r => { release = r })
    const s = await setupPendingOpening(now, false)
    const ackKey = `${s.projectToken}:${s.m.id}`
    const attempts: Array<string | undefined> = []
    let a: MockHarness | undefined, b: MockHarness | undefined, c: MockHarness | undefined
    const aController = new AbortController()
    try {
      a = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        beforeGoalRead: async sessionID => {
          if (ownerChanged || sessionID !== s.sid || entered) return
          entered = true; hit(); await gate
        },
      })
      const aPrompt = a.ctx.session.prompt
      Object.assign(a.ctx.session, {
        context: () => Effect.succeed([]),
        prompt: (i: Parameters<typeof aPrompt>[0]) => { attempts.push(i.id); return aPrompt(i) },
      })
      if (ownerChanged) {
        const storeA = harnessStore(a, s.m)
        const origGet = storeA.get.bind(storeA)
        storeA.get = async (id, retry) => {
          if (id === s.m.id && openingReads.has(s.readKey) && ++gets === 2 && !entered) {
            entered = true; hit()
            await gate
          }
          return origGet(id, retry)
        }
        void new MissionRuntimeV3(a.ctx, storeA, { now, signal: aController.signal }).reconcileStartup({ missionIDs: [s.m.id] })
      } else {
        await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      }
      await waiting

      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
      })
      b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy) }
      await new MissionNativeBridge(b.ctx, harnessStore(b, s.m), now).ownsExecution(s.doc(), s.busy)
      assert.equal(openingDispatches.get(s.saved.messageID)?.created, s.created)
      assert.equal(openingAcks().get(ackKey)?.created, s.created)

      if (ownerChanged) {
        const cur = s.doc()
        s.storageData.set(s.key, { ...cur, revision: cur.revision + 1, adoptedMarkerID: "marker_other" } as unknown as Schema.Json)
      }
      aController.abort()
      await a.dispose()
      release()
      await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)

      if (ownerChanged) {
        assert.equal(readOpeningAck(s.projectToken, s.doc()), undefined)
        return
      }
      assert.equal(openingAcks().get(ackKey)?.created, s.created)
      c = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const cPrompt = c.ctx.session.prompt
      Object.assign(c.ctx.session, {
        context: () => Effect.succeed([]),
        prompt: (i: Parameters<typeof cPrompt>[0]) => { attempts.push(i.id); return cPrompt(i) },
      })
      await runtimeFor(c, s.m, now).reconcileStartup({ missionIDs: [s.m.id] })
      await waitUntil(() => !s.doc().pendingInstruction, 800)
      assert.deepEqual(attempts, [])
      assert.equal(s.doc().autonomy!.openingSince, s.created)
      assert.equal(s.doc().autonomy!.turns, 0)
    } finally {
      release()
      aController.abort()
      await a?.dispose(); await b?.dispose(); await c?.dispose()
    }
  })
}

for (const variant of ["matching-busyAt", "stale-busyAt", "predating-created", "interrupted"] as const) {
  it(`handles dispatch.background across unload with created authorization and live busyAt recheck (${variant})`, async () => {
    let time = Date.now(), entered = false
    const now = () => ++time
    let hit!: () => void, release!: () => void
    const waiting = new Promise<void>(r => { hit = r })
    const gate = new Promise<void>(r => { release = r })
    const s = await setupPendingOpening(now, false)
    const ackKey = `${s.projectToken}:${s.m.id}`
    const workAt = now()
    const reissueAt = now()
    const recordedBusy = variant === "predating-created" ? s.created - 1 : s.busy
    const attempts: Array<string | undefined> = []
    let a: MockHarness | undefined, b: MockHarness | undefined
    try {
      a = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        beforeGoalRead: async sessionID => {
          if (sessionID !== s.sid || entered) return
          entered = true; hit(); await gate
        },
      })
      s.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(recordedBusy) }
      openingDispatches.set(s.saved.messageID, {
        at: reissueAt, monotonicAt: nextObservation(), refused: true,
        background: { busyAt: recordedBusy, at: workAt },
      })
      Object.assign(a.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
      })
      await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await waiting
      await a.dispose()
      release()
      await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)

      if (variant === "predating-created") assert.equal(openingAcks().get(ackKey)?.background, undefined)
      else assert.equal(openingAcks().get(ackKey)?.background?.busyAt, recordedBusy)

      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const bPrompt = b.ctx.session.prompt
      Object.assign(b.ctx.session, {
        context: () => Effect.succeed([]),
        prompt: (i: Parameters<typeof bPrompt>[0]) => { attempts.push(i.id); return bPrompt(i) },
      })
      if (variant === "interrupted") {
        await b.emitUserInterrupt(s.sid)
        await waitUntil(() => s.doc().status === "paused", 800)
        assert.equal(openingAcks().get(ackKey)?.background, undefined)
        return
      }
      if (variant === "stale-busyAt") s.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(now()) }
      await runtimeFor(b, s.m, now).reconcileStartup({ missionIDs: [s.m.id] })
      await waitUntil(() => !s.doc().pendingInstruction, 800)
      assert.deepEqual(attempts, [])
      assert.equal(s.doc().autonomy!.openingSince, s.created)
      assert.equal(s.doc().autonomy!.turns, 0)
      if (variant === "matching-busyAt") assert.equal(s.doc().autonomy!.backgroundAt, workAt)
      else assert.equal(s.doc().autonomy!.backgroundAt, undefined)
    } finally {
      release()
      await a?.dispose(); await b?.dispose()
    }
  })
}

for (const recovers of [true, false] as const) {
  it(`relays read.idle to a live peer when the last scheduleInstruction reader unloads (${recovers ? "recovers" : "bounded without loop"})`, async () => {
    let time = Date.now(), failB = true, aContextReads = 0, bContextReads = 0
    const now = () => ++time
    const s = await setupPendingOpening(now, true)
    const ackKey = `${s.projectToken}:${s.m.id}`
    const attempts: Array<string | undefined> = []
    let a: MockHarness | undefined, b: MockHarness | undefined
    try {
      a = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        failGoalRead: () => true,
      })
      Object.assign(a.ctx.session, {
        context: () => {
          aContextReads++
          return recovers
            ? Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }])
            : Effect.fail(new Error("context offline"))
        },
      })
      await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await waitUntil(() => aContextReads >= 1 && openingReads.get(s.readKey)?.restoring === true
        && !openingReads.get(s.readKey)?.result && (!recovers || openingAcks().has(ackKey)), 800)

      b = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      })
      const bGet = b.ctx.session.get
      const bPrompt = b.ctx.session.prompt
      Object.assign(b.ctx.session, {
        context: () => {
          bContextReads++
          return recovers ? Effect.succeed([]) : Effect.fail(new Error("context offline"))
        },
        get: (i: Parameters<typeof bGet>[0]) => failB ? Effect.fail(new Error("session offline")) : bGet(i),
        prompt: (i: Parameters<typeof bPrompt>[0]) => { attempts.push(i.id); return bPrompt(i) },
      })
      b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy), idle: DateTime.makeUnsafe(now()) }
      await runtimeFor(b, s.m, now).handleSessionIdle(s.sid, 0)
      const initialBContexts = bContextReads
      assert.ok(openingReads.get(s.readKey)?.idle)
      assert.equal(openingReads.get(s.readKey)?.checks, 0)

      await a.dispose()
      if (recovers) {
        failB = false
        await waitUntil(() => !s.doc().pendingInstruction && s.doc().autonomy!.backgroundAt === undefined && s.doc().autonomy!.turns === 1, 1500)
        assert.deepEqual(attempts, [])
        assert.equal(b.prompts.length, 1)
        assert.equal(s.doc().autonomy!.openingSince, undefined)
        assert.equal(s.doc().autonomy!.turns, 1)
        assert.equal(s.doc().runs[0]!.id, s.runID)
      } else {
        await waitUntil(() => bContextReads > initialBContexts && !openingReads.has(s.readKey), 1000)
        const readsAfterRelease = bContextReads
        await delay(300)
        assert.equal(openingReads.has(s.readKey), false)
        assert.equal(bContextReads, readsAfterRelease)
      }
    } finally {
      await a?.dispose(); await b?.dispose()
    }
  })
}

it("memorizes attested dated peer proof during restoreInstruction initial store.get before try/finally", async () => {
  let time = Date.now(), entered = false
  const now = () => ++time
  let hit!: () => void, release!: () => void
  const waiting = new Promise<void>(r => { hit = r })
  const gate = new Promise<void>(r => { release = r })
  const s = await setupPendingOpening(now, false)
  const ackKey = `${s.projectToken}:${s.m.id}`
  const attempts: Array<string | undefined> = []
  let a: MockHarness | undefined, b: MockHarness | undefined, c: MockHarness | undefined
  const aController = new AbortController()
  try {
    a = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
    })
    const storeA = harnessStore(a, s.m)
    const origGet = storeA.get.bind(storeA)
    storeA.get = async (id, retry) => {
      if (id === s.m.id && openingReads.has(s.readKey) && !entered) {
        entered = true; hit()
        await gate
        throw new Error("storage offline")
      }
      return origGet(id, retry)
    }
    void new MissionRuntimeV3(a.ctx, storeA, { now, signal: aController.signal }).reconcileStartup({ missionIDs: [s.m.id] })
    await waiting

    b = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
    })
    Object.assign(b.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
    })
    b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy) }
    await new MissionNativeBridge(b.ctx, harnessStore(b, s.m), now).ownsExecution(s.doc(), s.busy)
    assert.equal(openingAcks().get(ackKey)?.created, s.created)
    assert.equal(openingAcks().get(ackKey)?.inherited, s.root.sessionID)

    aController.abort()
    await a.dispose()
    release()
    await waitUntil(() => !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)

    c = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
    })
    const cPrompt = c.ctx.session.prompt
    Object.assign(c.ctx.session, {
      context: () => Effect.succeed([]),
      prompt: (i: Parameters<typeof cPrompt>[0]) => { attempts.push(i.id); return cPrompt(i) },
    })
    await runtimeFor(c, s.m, now).reconcileStartup({ missionIDs: [s.m.id] })
    await waitUntil(() => !s.doc().pendingInstruction, 800)
    assert.deepEqual(attempts, [])
    assert.equal(s.doc().autonomy!.openingSince, s.created)
    assert.equal(s.doc().autonomy!.turns, 0)
  } finally {
    release()
    aController.abort()
    await a?.dispose(); await b?.dispose(); await c?.dispose()
  }
})

for (const matchingPin of [true, false] as const) {
  it(`confirms opening when nativeParentSessionID is pinned between admission and confirmInstruction (${matchingPin ? "same" : "different"} parent)`, async () => {
    let time = Date.now(), pinned = false
    const now = () => ++time
    const s = await setupPendingOpening(now, false)
    const attempts: Array<string | undefined> = []
    let a: MockHarness | undefined
    try {
      a = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
        beforeGoalRead: async sessionID => {
          if (sessionID !== s.sid || pinned) return
          pinned = true
          const cur = s.doc()
          const targetParent = matchingPin ? s.root.sessionID : "sess_other_parent"
          s.storageData.set(s.key, { ...cur, revision: cur.revision + 1, parentID: null, nativeParentSessionID: targetParent } as unknown as Schema.Json)
        },
      })
      const aPrompt = a.ctx.session.prompt
      Object.assign(a.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
        prompt: (i: Parameters<typeof aPrompt>[0]) => { attempts.push(i.id); return aPrompt(i) },
      })
      await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
      await waitUntil(() => pinned && !openingDispatches.has(s.saved.messageID) && !openingReads.has(s.readKey), 1000)
      assert.deepEqual(attempts, [])
      if (matchingPin) {
        assert.equal(s.doc().pendingInstruction, undefined)
        assert.equal(s.doc().autonomy!.openingSince, s.created)
        assert.equal(s.doc().autonomy!.turns, 0)
      } else {
        assert.deepEqual(s.doc().pendingInstruction, s.saved)
        assert.equal(readOpeningAck(s.projectToken, s.doc()), undefined)
      }
    } finally {
      await a?.dispose()
    }
  })
}

it("guards abandoned takeOver by mission/session/run/turn/message and never replays on turns+1", async () => {
  let time = Date.now(), failB = true
  const now = () => ++time
  const s = await setupPendingOpening(now, true)
  const base = s.doc()
  const target = {
    missionID: base.id, sessionID: s.sid, runID: s.runID,
    turns: base.autonomy!.turns, since: base.autonomy!.since, messageID: s.saved.messageID,
  }
  assert.equal(matchesIdleTarget(base, target), true)
  assert.equal(matchesIdleTarget({ ...base, pendingInstruction: undefined }, target), true)
  assert.equal(matchesIdleTarget({ ...base, pendingInstruction: { ...s.saved, messageID: "msg_other" } }, target), false)
  assert.equal(matchesIdleTarget({ ...base, pendingInstruction: undefined, autonomy: { ...base.autonomy!, turns: 1 } }, target), false)
  assert.equal(matchesIdleTarget({ ...base, autonomy: { ...base.autonomy!, since: base.autonomy!.since + 1 } }, target), false)
  assert.equal(matchesIdleTarget({ ...base, sessionID: "sess_other" }, target), false)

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
    b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy), idle: DateTime.makeUnsafe(now()) }
    await runtimeFor(b, s.m, now).handleSessionIdle(s.sid, 0)
    assert.ok(openingReads.get(s.readKey)?.idle)

    const cur = s.doc()
    s.storageData.set(s.key, {
      ...cur, revision: cur.revision + 1, pendingInstruction: undefined,
      autonomy: { ...cur.autonomy!, turns: 1, backgroundAt: undefined, openingSince: undefined },
    } as unknown as Schema.Json)
    await a.dispose()
    failB = false
    await waitUntil(() => !openingReads.has(s.readKey), 1000)
    await delay(100)
    assert.equal(b.prompts.length, 0)
    assert.equal(s.doc().autonomy!.turns, 1)
  } finally {
    await a?.dispose(); await b?.dispose()
  }
})

it("relays read.idle once when concurrent ownsExecution finishes last after abandonment", async () => {
  let time = Date.now(), failB = true, cGets = 0, enteredC = false
  const now = () => ++time
  let hitC!: () => void, releaseC!: () => void
  const waitC = new Promise<void>(r => { hitC = r })
  const gateC = new Promise<void>(r => { releaseC = r })
  const s = await setupPendingOpening(now, true)
  const ackKey = `${s.projectToken}:${s.m.id}`
  const attempts: Array<string | undefined> = []
  let a: MockHarness | undefined, b: MockHarness | undefined, c: MockHarness | undefined
  try {
    a = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      failGoalRead: () => true,
    })
    Object.assign(a.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: s.saved.messageID, time: { created: DateTime.makeUnsafe(s.created) } }]),
    })
    await a.callRpc("update", { missionID: s.root.id, scheduleEnabled: true })
    await waitUntil(() => openingReads.get(s.readKey)?.restoring === true && openingAcks().has(ackKey), 800)

    b = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
    })
    const bGet = b.ctx.session.get
    const bPrompt = b.ctx.session.prompt
    Object.assign(b.ctx.session, {
      context: () => Effect.succeed([]),
      get: (i: Parameters<typeof bGet>[0]) => failB ? Effect.fail(new Error("session offline")) : bGet(i),
      prompt: (i: Parameters<typeof bPrompt>[0]) => { attempts.push(i.id); return bPrompt(i) },
    })
    b.sessions.get(s.sid)!.time = { busy: DateTime.makeUnsafe(s.busy), idle: DateTime.makeUnsafe(now()) }
    await runtimeFor(b, s.m, now).handleSessionIdle(s.sid, 0)
    assert.ok(openingReads.get(s.readKey)?.idle)

    c = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now, sessions: s.sessions, storageData: s.storageData,
      beforeGoalRead: async sessionID => {
        if (sessionID !== s.sid || enteredC) return
        enteredC = true; hitC(); await gateC
      },
    })
    const cGet = c.ctx.session.get
    Object.assign(c.ctx.session, {
      context: () => Effect.succeed([]),
      get: (i: Parameters<typeof cGet>[0]) => ++cGets === 1 ? cGet(i) : Effect.fail(new Error("c offline")),
    })
    const owning = new MissionNativeBridge(c.ctx, harnessStore(c, s.m), now).ownsExecution(s.doc(), s.busy)
    await waitC

    await a.dispose()
    await waitUntil(() => openingReads.get(s.readKey)?.restoring === false && openingReads.get(s.readKey)?.abandoned === true, 1000)
    failB = false
    releaseC()
    await owning

    await waitUntil(() => !s.doc().pendingInstruction && s.doc().autonomy!.backgroundAt === undefined && s.doc().autonomy!.turns === 1, 1500)
    assert.deepEqual(attempts, [])
    assert.equal(b.prompts.length, 1)
    assert.equal(openingAcks().get(ackKey)?.idle, undefined)
    assert.equal(s.doc().autonomy!.openingSince, undefined)
    assert.equal(s.doc().autonomy!.turns, 1)
    assert.equal(s.doc().runs[0]!.id, s.runID)
  } finally {
    releaseC()
    await a?.dispose(); await b?.dispose(); await c?.dispose()
  }
})

for (const livePeer of [true, false] as const) {
  it(`keeps a single owner for poppedIdle on abandonment (${livePeer ? "live takeOver" : "dead peer falls back to ack.idle"})`, async () => {
    let time = Date.now(), takeOvers = 0, discarded = 0
    const now = () => ++time
    const s = await setupPendingOpening(now, false)
    const ackKey = `${s.projectToken}:${s.m.id}`
    const poppedIdle: OpeningIdle = {
      at: now(), observed: nextObservation(), owned: false,
      adopt: () => undefined, discard: () => { discarded++ },
      record: async () => false, replay: async () => undefined,
      takeOver: () => { takeOvers++; return livePeer },
    }
    const read: OpeningRead = { restoring: true, proof: { created: s.created }, idle: poppedIdle }
    openingReads.set(s.readKey, read)
    try {
      retainOpeningProof({
        projectToken: s.projectToken, doc: s.doc(), saved: s.saved, read, poppedIdle,
        owner: deliveryOwner(s.doc()), interrupted: false, openingStart: () => s.created,
      })
      assert.equal(openingAcks().get(ackKey)?.idle, undefined)
      read.restoring = false
      const handedOff = releaseOpeningRead(s.readKey, read, true)
      assert.equal(handedOff, livePeer)
      assert.equal(takeOvers, 1)
      assert.equal(discarded, 1)
      assert.equal(openingAcks().get(ackKey)?.idle, livePeer ? undefined : poppedIdle)
    } finally {
      openingReads.delete(s.readKey)
      openingAcks().delete(ackKey)
    }
  })
}
