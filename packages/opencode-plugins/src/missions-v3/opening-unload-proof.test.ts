import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn } from "node:timers/promises"
import { DateTime, Effect, type Schema } from "effect"
import { hubSlot } from "./runtime-hub"
import { openingReadKey, openingReads } from "./runtime-locks"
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
  return hubSlot("helpers.openingAcknowledgements", () => new Map<string, unknown>())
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
