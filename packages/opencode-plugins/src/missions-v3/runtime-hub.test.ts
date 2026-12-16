import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect, type Schema } from "effect"
import { MissionAutonomy } from "./autonomy"
import { openingAcknowledgements, readOpeningAck, writeOpeningAck } from "./opening-ack"
import { movingCalendar, withRegistrationMove } from "./registration-batches"
import { MissionNativeBridge } from "./runtime-helpers"
import { hubSlot, hubSlotKey, type MissionHubSlot } from "./runtime-hub"
import {
  idleReads, lifecycleBusy, nextObservation, openingReadKey, openingReads,
  withMissionLifecycleLock, withScheduleActivity, type OpeningIdle,
} from "./runtime-locks"
import { MISSION_V3_VERSION, projectTokenFor, type MissionDocV3 } from "./schema"
import { MissionSessionBridge } from "./session-bridge"
import { MissionStoreV3, openingDispatches, type MissionStorageAdapter } from "./store"
import { createMockPluginHarness, harnessStore } from "./test-harness"

const CANONICAL_LEGACY_SYMBOLS: Record<MissionHubSlot, string> = {
  "autonomy.deliveries": "codenomad.missions.continuation-receipts.v1",
  "autonomy.pendingEvents": "codenomad.missions.pending-execution-events.v1",
  "autonomy.pendingUsage": "codenomad.missions.pending-usage.v1",
  "goal.queueID": "codenomad.missions.queue-id.v1",
  "registrations.batches": "codenomad.missions.registration-batches.v2",
  "registrations.moves": "codenomad.missions.registration-moves.v1",
  "helpers.openingAcknowledgements": "codenomad.missions.opening-acknowledgements.v1",
  "helpers.dueCallers": "codenomad.missions.due-callers.v1",
  "locks.lifecycle": "codenomad.missions.lifecycle.v2",
  "locks.cadences": "codenomad.missions.cadence.v1",
  "store.projectLocks": "codenomad.missions.project-locks.v1",
  "store.reservations": "codenomad.missions.reservations.v1",
  "store.wakePaths": "codenomad.missions.wake-paths.v1",
  "store.openingPaths": "codenomad.missions.opening-paths.v1",
  "store.openingDispatches": "codenomad.missions.opening-dispatches.v2",
}

function memoryStorage(backing = new Map<string, Schema.Json>()): MissionStorageAdapter {
  return {
    get: async key => backing.get(key),
    set: async (key, value) => { backing.set(key, value) },
    remove: async key => { backing.delete(key) },
    scan: async ({ prefix, after, limit = 100 }) => {
      const keys = [...backing.keys()].filter(k => k.startsWith(prefix) && (!after || k > after)).sort()
      const page = keys.slice(0, limit)
      return {
        entries: page.map(key => ({ key, value: backing.get(key)! })),
        ...(keys.length > limit ? { next: page.at(-1) } : {}),
      }
    },
  }
}

function sampleMission(projectID: string, projectCanonical: string, overrides: Partial<MissionDocV3> = {}): MissionDocV3 {
  const id = overrides.id ?? "msn_shared_id"
  const sessionID = overrides.sessionID ?? "ses_shared"
  return {
    version: MISSION_V3_VERSION,
    id,
    projectID,
    projectCanonical,
    parentID: null,
    rootID: id,
    title: "Audit",
    objective: "Verify isolation",
    template: "custom",
    status: "running",
    sessionID,
    autoReport: false,
    nodes: [],
    schedules: [],
    runs: [{ id: "run_1", trigger: "manual", status: "running", startedAt: 1000 }],
    reports: [],
    revision: 1,
    createdAt: 1000,
    updatedAt: 1000,
    pendingInstruction: { sessionID, runID: "run_1", messageID: "msg_1", text: "Go" },
    ...overrides,
  }
}

it("runtime-hub pins every canonical legacy symbol for hot-upgrade compatibility across plugin copies", () => {
  const scope = globalThis as unknown as Record<symbol, unknown>
  for (const [slot, legacyName] of Object.entries(CANONICAL_LEGACY_SYMBOLS) as Array<[MissionHubSlot, string]>) {
    const legacySymbol = Symbol.for(legacyName)
    assert.equal(hubSlotKey(slot), legacySymbol)

    const previous = scope[legacySymbol]
    try {
      const sentinel = { legacy: slot }
      scope[legacySymbol] = sentinel
      assert.equal(hubSlot(slot, () => ({ fresh: slot })), sentinel)

      delete scope[legacySymbol]
      const created = { created: slot }
      assert.equal(hubSlot(slot, () => created), created)
      assert.equal(scope[legacySymbol], created)
    } finally {
      if (previous === undefined) delete scope[legacySymbol]
      else scope[legacySymbol] = previous
    }
  }
})

it("isolates shared hub locks, cadences, moves, and opening acks across distinct projects", async () => {
  const tokenA = projectTokenFor("proj_alpha", "/tmp/proj-alpha")
  const tokenB = projectTokenFor("proj_beta", "/tmp/proj-beta")
  assert.notEqual(tokenA, tokenB)

  const docA = sampleMission("proj_alpha", "/tmp/proj-alpha")
  const docB = sampleMission("proj_beta", "/tmp/proj-beta")
  const ackKeyA = `${tokenA}:${docA.id}`
  const ackKeyB = `${tokenB}:${docB.id}`

  let releaseLockA!: () => void
  const heldA = new Promise<void>(resolve => { releaseLockA = resolve })
  let lockDoneA!: Promise<void>
  const enteredA = new Promise<void>(resolve => {
    lockDoneA = withMissionLifecycleLock(tokenA, docA.id, async () => {
      resolve()
      await heldA
    })
  })
  await enteredA

  try {
    assert.equal(lifecycleBusy(tokenA, docA.id), true)
    assert.equal(lifecycleBusy(tokenB, docB.id), false)

    // Same missionID on project B runs immediately without waiting on project A.
    let ranB = false
    await withMissionLifecycleLock(tokenB, docB.id, async () => { ranB = true })
    assert.equal(ranB, true)

    // Schedule cadence removal on project A does not invalidate project B's tick on the same scheduleID.
    await withScheduleActivity(tokenB, docB.id, "sch_same", "tick", async currentB => {
      await withScheduleActivity(tokenA, docA.id, "sch_same", "remove", async () => {
        assert.equal(currentB(), true)
      })
      assert.equal(currentB(), true)
    })

    // Coordinator registration move on project A does not mark project B as moving.
    await withRegistrationMove(tokenA, docA, async withdrawals => {
      withdrawals.set("sch_same", {
        schedule: { id: "sch_same", name: "Hourly", enabled: true, kind: "mission", trigger: { type: "every", every: "1h" } },
        automationID: "aut_1",
      })
      assert.equal(movingCalendar(tokenA, docA), true)
      assert.equal(movingCalendar(tokenB, docB), false)
      return docA
    })

    // Opening acknowledgements are isolated per project token.
    writeOpeningAck(tokenA, docA, { at: 1001, created: 1002 })
    assert.equal(readOpeningAck(tokenA, docA)?.created, 1002)
    assert.equal(readOpeningAck(tokenB, docB), undefined)
  } finally {
    openingAcknowledgements.delete(ackKeyA)
    openingAcknowledgements.delete(ackKeyB)
    releaseLockA()
    await lockDoneA
  }
})

it("shares store locks and opening acknowledgements across two plugin copies on the same project", async () => {
  const backing = new Map<string, Schema.Json>()
  const storeCopy1 = new MissionStoreV3(memoryStorage(backing), "proj_dual", "/tmp/proj-dual")
  const storeCopy2 = new MissionStoreV3(memoryStorage(backing), "proj_dual", "/tmp/proj-dual")

  const doc = await storeCopy1.create(sampleMission("proj_dual", "/tmp/proj-dual", { id: "msn_dual", sessionID: "ses_dual" }))
  const ackKey = `${storeCopy1.projectToken}:${doc.id}`
  try {
    writeOpeningAck(storeCopy1.projectToken, doc, { at: 2000, created: 2005 })
    assert.equal(readOpeningAck(storeCopy2.projectToken, doc)?.created, 2005)

    // Concurrent updates across two store copies serialize cleanly through store.projectLocks.
    const [u1, u2] = await Promise.all([
      storeCopy1.update(doc.id, undefined, cur => ({ ...cur, title: `${cur.title}-1` })),
      storeCopy2.update(doc.id, undefined, cur => ({ ...cur, title: `${cur.title}-2` })),
    ])
    const finalDoc = await storeCopy2.get(doc.id)
    assert.equal(finalDoc?.revision, 3)
    assert.equal(Math.max(u1.revision, u2.revision), 3)
  } finally {
    openingAcknowledgements.delete(ackKey)
  }
})

it("clears openingAcknowledgements, deliveries, and pendingUsage from global hub slots when deleting a Mission", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  try {
    const created = await h.callRpc("create", { title: "Cleanup", objective: "Verify delete purges hub slots" }) as MissionDocV3
    const token = projectTokenFor(created.projectID, created.projectCanonical)
    const hubKey = `${token}:${created.id}`
    const runID = created.runs[0]!.id
    const pendingInstruction = { sessionID: created.sessionID!, runID, messageID: "msg_delete_leak", text: "Start" }

    // Persist pendingInstruction on the stored document as in an active/paused opening.
    const storedKey = `missions-v3/${token}/${created.id}`
    const stored = h.storageData.get(storedKey) as unknown as MissionDocV3
    const withPending: MissionDocV3 = { ...stored, pendingInstruction }
    h.storageData.set(storedKey, withPending as unknown as Schema.Json)

    const deliveries = hubSlot("autonomy.deliveries", () => new Map<string, unknown>())
    const pendingUsage = hubSlot("autonomy.pendingUsage", () => new Map<string, unknown>())
    writeOpeningAck(token, withPending, { at: 5000, created: 5001 })
    deliveries.set(hubKey, { revision: withPending.revision, runID, sessionID: withPending.sessionID })
    pendingUsage.set(hubKey, { revision: withPending.revision, runID, sessionID: withPending.sessionID, tokens: 10, cost: 0.01 })

    assert.equal(openingAcknowledgements.has(hubKey), true)
    assert.equal(deliveries.has(hubKey), true)
    assert.equal(pendingUsage.has(hubKey), true)

    await h.callRpc("delete", { missionID: created.id })

    assert.equal(openingAcknowledgements.has(hubKey), false)
    assert.equal(deliveries.has(hubKey), false)
    assert.equal(pendingUsage.has(hubKey), false)
  } finally {
    await h.dispose()
  }
})

it("guards idleReads cleanup in MissionSessionBridge.idleActivity so a superseded read does not delete a newer entry", async () => {
  const store = new MissionStoreV3(memoryStorage(), "proj_idle", "/tmp/proj-idle")
  const key = `${store.projectToken}:msn_idle_guard`
  let releaseRead!: () => void
  const readGate = new Promise<void>(resolve => { releaseRead = resolve })
  let started!: () => void
  const readStarted = new Promise<void>(resolve => { started = resolve })

  const ctx = {
    session: {
      get: () => Effect.promise(async () => {
        started()
        await readGate
        return { id: "ses_idle", time: {} }
      }),
    },
  } as any

  const bridge = new MissionSessionBridge(
    ctx,
    store,
    (effect, fallback) => Effect.runPromise(effect).catch(() => fallback),
    async () => null,
    () => 0,
  )

  const replacement = { renewed: false }
  try {
    const first = bridge.idleActivity("msn_idle_guard", "ses_idle", null)
    await readStarted
    assert.equal(idleReads.has(key), true)
    // Simulate a newer reader taking over the slot while the first session read is still awaiting.
    idleReads.set(key, replacement)
    releaseRead()
    await first
    assert.equal(idleReads.get(key), replacement)
  } finally {
    if (idleReads.get(key) === replacement) idleReads.delete(key)
  }
})

it("does not reinsert openingAcknowledgements when delete completes during in-flight restoreInstruction, confirmInstruction, or openingMessage", async () => {
  // 1. writeOpeningAck refuses terminal documents directly.
  const termToken = projectTokenFor("proj_term", "/tmp/proj-term")
  const stoppedDoc = sampleMission("proj_term", "/tmp/proj-term", { id: "msn_term", status: "stopped" })
  writeOpeningAck(termToken, stoppedDoc, { at: 1000, created: 1001 })
  assert.equal(openingAcknowledgements.has(`${termToken}:${stoppedDoc.id}`), false)

  // 2. delete completes while confirmInstruction is paused before store.confirmOpening.
  let time = 10_000
  const now = () => ++time
  const hConfirm = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  const msgConfirm = "msg_confirm_delete_race"
  try {
    const created = await hConfirm.callRpc("create", { title: "ConfirmRace", objective: "Delete during confirm" }) as MissionDocV3
    const token = projectTokenFor(created.projectID, created.projectCanonical)
    const hubKey = `${token}:${created.id}`
    const runID = created.runs[0]!.id
    const pendingInstruction = { sessionID: created.sessionID!, runID, messageID: msgConfirm, text: "Go" }
    const storedKey = `missions-v3/${token}/${created.id}`
    const stored = hConfirm.storageData.get(storedKey) as unknown as MissionDocV3
    const withPending: MissionDocV3 = { ...stored, pendingInstruction }
    hConfirm.storageData.set(storedKey, withPending as unknown as Schema.Json)

    Object.assign(hConfirm.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: msgConfirm, time: { created: DateTime.makeUnsafe(now()) } }]),
    })
    const store = harnessStore(hConfirm, withPending)
    const origConfirm = store.confirmOpening.bind(store)
    let enteredConfirm!: () => void
    const confirmStarted = new Promise<void>(resolve => { enteredConfirm = resolve })
    let releaseConfirm!: () => void
    const confirmGate = new Promise<void>(resolve => { releaseConfirm = resolve })
    store.confirmOpening = async (id, confirm, interrupted) => {
      enteredConfirm()
      await confirmGate
      return origConfirm(id, confirm, interrupted)
    }

    const native = new MissionNativeBridge(hConfirm.ctx, store, now)
    const restorePromise = native.restoreInstruction(withPending, undefined, () => {}, async () => {}, "confirm", "retry")
    await confirmStarted

    await hConfirm.callRpc("delete", { missionID: created.id })
    assert.equal(openingAcknowledgements.has(hubKey), false)

    releaseConfirm()
    const result = await restorePromise
    assert.equal(result, undefined)
    assert.equal(openingAcknowledgements.has(hubKey), false)
  } finally {
    openingDispatches.delete(msgConfirm)
    await hConfirm.dispose()
  }

  // 3. delete completes while restoreInstruction is awaiting goal admission and exits on the unavailable path.
  let enteredGoal!: () => void
  const goalStarted = new Promise<void>(resolve => { enteredGoal = resolve })
  let releaseGoal!: () => void
  const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })
  let armGoalGate = false
  let gatedGoal = false
  let failGoal = false
  const hUnavail = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now,
    beforeGoalRead: async () => {
      if (!armGoalGate || gatedGoal) return
      gatedGoal = true
      enteredGoal()
      await goalGate
    },
    failGoalRead: () => failGoal,
  })
  const msgUnavail = "msg_unavail_delete_race"
  try {
    const created = await hUnavail.callRpc("create", { title: "UnavailRace", objective: "Delete during unavailable path" }) as MissionDocV3
    const token = projectTokenFor(created.projectID, created.projectCanonical)
    const hubKey = `${token}:${created.id}`
    const runID = created.runs[0]!.id
    const pendingInstruction = { sessionID: created.sessionID!, runID, messageID: msgUnavail, text: "Go" }
    const storedKey = `missions-v3/${token}/${created.id}`
    const stored = hUnavail.storageData.get(storedKey) as unknown as MissionDocV3
    const withPending: MissionDocV3 = { ...stored, pendingInstruction }
    hUnavail.storageData.set(storedKey, withPending as unknown as Schema.Json)
    writeOpeningAck(token, withPending, { at: 10_000, created: 10_001 })

    armGoalGate = true
    const native = new MissionNativeBridge(hUnavail.ctx, harnessStore(hUnavail, withPending), now)
    const restorePromise = native.restoreInstruction(withPending, undefined, () => {}, async () => {}, "confirm", "retry")
    await goalStarted

    await hUnavail.callRpc("delete", { missionID: created.id })
    assert.equal(openingAcknowledgements.has(hubKey), false)

    failGoal = true
    releaseGoal()
    await restorePromise
    assert.equal(openingAcknowledgements.has(hubKey), false)
  } finally {
    releaseGoal()
    openingDispatches.delete(msgUnavail)
    await hUnavail.dispose()
  }

  // 4. delete completes while openingMessage is awaiting ctx.session.context.
  const hContext = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  const msgContext = "msg_context_delete_race"
  let releaseContext!: () => void
  const contextGate = new Promise<void>(resolve => { releaseContext = resolve })
  try {
    const created = await hContext.callRpc("create", { title: "ContextRace", objective: "Delete during session.context" }) as MissionDocV3
    const token = projectTokenFor(created.projectID, created.projectCanonical)
    const hubKey = `${token}:${created.id}`
    const runID = created.runs[0]!.id
    const pendingInstruction = { sessionID: created.sessionID!, runID, messageID: msgContext, text: "Go" }
    const storedKey = `missions-v3/${token}/${created.id}`
    const stored = hContext.storageData.get(storedKey) as unknown as MissionDocV3
    const withPending: MissionDocV3 = { ...stored, pendingInstruction }
    hContext.storageData.set(storedKey, withPending as unknown as Schema.Json)

    let enteredContext!: () => void
    const contextStarted = new Promise<void>(resolve => { enteredContext = resolve })
    Object.assign(hContext.ctx.session, {
      context: () => Effect.promise(async () => {
        enteredContext()
        await contextGate
        return [{ type: "user", id: msgContext, time: { created: DateTime.makeUnsafe(10_500) } }]
      }),
    })

    const native = new MissionNativeBridge(hContext.ctx, harnessStore(hContext, withPending), now)
    const acceptsPromise = native.acceptsOpeningSignal(withPending, 10_505)
    await contextStarted

    await hContext.callRpc("delete", { missionID: created.id })
    assert.equal(openingAcknowledgements.has(hubKey), false)

    releaseContext()
    await acceptsPromise
    assert.equal(openingAcknowledgements.has(hubKey), false)
  } finally {
    releaseContext()
    openingDispatches.delete(msgContext)
    await hContext.dispose()
  }
})

it("guards owners.delete in MissionAutonomy.track and forget when another Mission reuses the sessionID", async () => {
  let time = 1500
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  try {
    const docB = await h.callRpc("create", { title: "OwnerB", objective: "Retain session ownership" }) as MissionDocV3
    const sharedSessionID = docB.sessionID!
    const store = harnessStore(h, docB)
    const docA: MissionDocV3 = {
      ...docB,
      id: "msn_owner_a",
      rootID: "msn_owner_a",
      runs: [{ id: "run_a", trigger: "manual", status: "running", startedAt: 1000 }],
      autonomy: { ...docB.autonomy!, turns: 1 },
    }
    const storedB = await store.update(docB.id, undefined, cur => ({
      ...cur,
      pendingInstruction: undefined,
      autonomy: { ...cur.autonomy!, turns: 1 },
    }))

    const native = new MissionNativeBridge(h.ctx, store, now)
    const autonomy = new MissionAutonomy(
      h.ctx,
      store,
      native,
      now,
      () => {},
      { tree: async () => {}, budget: async () => {} },
      async () => {},
      () => {},
    )

    // Mission A tracks first, then Mission B takes over the same sessionID.
    autonomy.track(docA)
    autonomy.track(storedB)

    // Stale stop and forget for Mission A must not clear Mission B's ownership of sharedSessionID.
    autonomy.track({ ...docA, status: "stopped", revision: docA.revision + 1 })
    const charge1 = autonomy.queueUsage(work => work(), sharedSessionID, now() + 100, 40, 0.04)
    assert.ok(charge1)
    await charge1
    assert.equal((await store.get(storedB.id))?.autonomy?.tokens, 40)

    autonomy.forget(docA)
    const charge2 = autonomy.queueUsage(work => work(), sharedSessionID, now() + 200, 15, 0.02)
    assert.ok(charge2)
    await charge2
    assert.equal((await store.get(storedB.id))?.autonomy?.tokens, 55)

    // Stopping or forgetting Mission B (the current owner) clears ownership.
    autonomy.track({ ...storedB, status: "stopped", revision: 10 })
    assert.equal(autonomy.queueUsage(work => work(), sharedSessionID, now() + 300, 10, 0.01), undefined)

    autonomy.track(storedB)
    autonomy.forget(storedB)
    assert.equal(autonomy.queueUsage(work => work(), sharedSessionID, now() + 400, 10, 0.01), undefined)
  } finally {
    await h.dispose()
  }
})

it("drops openingReads on delete so finishOpeningCheck does not reinsert openingAcknowledgements while preserving live transient idles", async () => {
  const makeIdle = (at: number): OpeningIdle => ({
    at,
    observed: nextObservation(),
    owned: true,
    adopt: () => {},
    discard: () => {},
    record: async () => false,
    replay: async () => {},
    takeOver: () => false,
  })

  // 1. Deleted Mission: delete runs while acceptsOpeningSignal awaits sessionInfo, which then returns undefined.
  let time = 20_000
  const now = () => ++time
  const hDeleted = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  const msgDeleted = "msg_idle_finish_delete_race"
  let releaseSession!: () => void
  const sessionGate = new Promise<void>(resolve => { releaseSession = resolve })
  let readKeyDeleted = ""
  let hubKeyDeleted = ""
  try {
    const created = await hDeleted.callRpc("create", { title: "IdleDelete", objective: "Purge openingReads on delete" }) as MissionDocV3
    const token = projectTokenFor(created.projectID, created.projectCanonical)
    hubKeyDeleted = `${token}:${created.id}`
    const runID = created.runs[0]!.id
    const pendingInstruction = { sessionID: created.sessionID!, runID, messageID: msgDeleted, text: "Go" }
    readKeyDeleted = openingReadKey(token, created.id, pendingInstruction)
    const storedKey = `missions-v3/${token}/${created.id}`
    const stored = hDeleted.storageData.get(storedKey) as unknown as MissionDocV3
    const withPending: MissionDocV3 = { ...stored, pendingInstruction, acknowledgedOpeningID: msgDeleted }
    hDeleted.storageData.set(storedKey, withPending as unknown as Schema.Json)
    openingDispatches.set(msgDeleted, { at: 20_000, created: 20_001, confirmed: true })

    const origSessionGet = hDeleted.ctx.session.get
    let gated = false
    let enteredSession!: () => void
    const sessionStarted = new Promise<void>(resolve => { enteredSession = resolve })
    Object.assign(hDeleted.ctx.session, {
      get: (input: Parameters<typeof origSessionGet>[0]) => {
        if (!gated) {
          gated = true
          return Effect.promise(async () => {
            enteredSession()
            await sessionGate
            throw new Error("session removed")
          })
        }
        return origSessionGet(input)
      },
    })

    const native = new MissionNativeBridge(hDeleted.ctx, harnessStore(hDeleted, withPending), now)
    const idle = makeIdle(20_050)
    const acceptsPromise = native.acceptsOpeningSignal(withPending, undefined, idle)
    await sessionStarted
    assert.equal(openingReads.has(readKeyDeleted), true)

    await hDeleted.callRpc("delete", { missionID: created.id })
    assert.equal(openingReads.has(readKeyDeleted), false)
    assert.equal(openingAcknowledgements.has(hubKeyDeleted), false)

    releaseSession()
    const outcome = await acceptsPromise
    assert.equal(outcome, false)
    assert.equal(openingAcknowledgements.has(hubKeyDeleted), false)
    assert.equal(openingReads.has(readKeyDeleted), false)
  } finally {
    releaseSession()
    if (readKeyDeleted) openingReads.delete(readKeyDeleted)
    if (hubKeyDeleted) openingAcknowledgements.delete(hubKeyDeleted)
    openingDispatches.delete(msgDeleted)
    await hDeleted.dispose()
  }

  // 2. Counter-test (living Mission): transient sessionInfo failure still retains the idle in openingAcknowledgements.
  const hLive = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  const msgLive = "msg_idle_live_unavailable"
  let readKeyLive = ""
  let hubKeyLive = ""
  try {
    const created = await hLive.callRpc("create", { title: "IdleLive", objective: "Retain transient idle" }) as MissionDocV3
    const token = projectTokenFor(created.projectID, created.projectCanonical)
    hubKeyLive = `${token}:${created.id}`
    const runID = created.runs[0]!.id
    const pendingInstruction = { sessionID: created.sessionID!, runID, messageID: msgLive, text: "Go" }
    readKeyLive = openingReadKey(token, created.id, pendingInstruction)
    const storedKey = `missions-v3/${token}/${created.id}`
    const stored = hLive.storageData.get(storedKey) as unknown as MissionDocV3
    const withPending: MissionDocV3 = { ...stored, pendingInstruction, acknowledgedOpeningID: msgLive }
    hLive.storageData.set(storedKey, withPending as unknown as Schema.Json)
    openingDispatches.set(msgLive, { at: 20_100, created: 20_101, confirmed: true })

    Object.assign(hLive.ctx.session, {
      get: () => Effect.fail(new Error("transient session outage")),
    })

    const native = new MissionNativeBridge(hLive.ctx, harnessStore(hLive, withPending), now)
    const idle = makeIdle(20_150)
    assert.equal(openingAcknowledgements.has(hubKeyLive), false)
    const outcome = await native.acceptsOpeningSignal(withPending, undefined, idle)
    assert.equal(outcome, "confirm")
    assert.equal(readOpeningAck(token, withPending)?.idle, idle)
  } finally {
    if (readKeyLive) openingReads.delete(readKeyLive)
    if (hubKeyLive) openingAcknowledgements.delete(hubKeyLive)
    openingDispatches.delete(msgLive)
    await hLive.dispose()
  }
})

it("does not reinsert openingAcknowledgements when restoreInstruction joins an active openingMessage read after delete", async () => {
  let time = 30_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  const msgID = "msg_joined_read_delete_race"
  let releaseReader1!: () => void
  const reader1Gate = new Promise<void>(resolve => { releaseReader1 = resolve })
  let releaseAssert!: () => void
  const assertGate = new Promise<void>(resolve => { releaseAssert = resolve })
  let readKey = ""
  let hubKey = ""
  try {
    const created = await h.callRpc("create", { title: "JoinedReadRace", objective: "Guard read.result join and changed exit" }) as MissionDocV3
    const token = projectTokenFor(created.projectID, created.projectCanonical)
    hubKey = `${token}:${created.id}`
    const runID = created.runs[0]!.id
    const pendingInstruction = { sessionID: created.sessionID!, runID, messageID: msgID, text: "Go" }
    readKey = openingReadKey(token, created.id, pendingInstruction)
    const storedKey = `missions-v3/${token}/${created.id}`
    const stored = h.storageData.get(storedKey) as unknown as MissionDocV3
    // Undated acknowledgedOpeningID lets restoreInstruction enter proof && read.idle (attested = true) and then call inspect().
    const withPending: MissionDocV3 = { ...stored, pendingInstruction, acknowledgedOpeningID: msgID }
    h.storageData.set(storedKey, withPending as unknown as Schema.Json)

    let enteredSession!: () => void
    const sessionStarted = new Promise<void>(resolve => { enteredSession = resolve })
    const origSessionGet = h.ctx.session.get
    let gatedSession = false
    Object.assign(h.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: msgID, time: { created: DateTime.makeUnsafe(30_050) } }]),
      get: (input: Parameters<typeof origSessionGet>[0]) => {
        if (!gatedSession) {
          gatedSession = true
          return Effect.promise(async () => {
            enteredSession()
            await reader1Gate
            throw new Error("session offline")
          })
        }
        return origSessionGet(input)
      },
    })

    const store = harnessStore(h, withPending)
    const native = new MissionNativeBridge(h.ctx, store, now)
    const idle: OpeningIdle = {
      at: 30_100,
      observed: nextObservation(),
      owned: true,
      adopt: () => {},
      discard: () => {},
      record: async () => false,
      replay: async () => {},
      takeOver: () => false,
    }
    // Reader 1 passes store.get before delete and blocks inside recordOpeningIdles with read.result active.
    const reader1 = native.acceptsOpeningSignal(withPending, undefined, idle)
    await sessionStarted
    const sharedRead = openingReads.get(readKey)
    assert.ok(sharedRead?.result)
    assert.equal(sharedRead.proof?.created, 30_050)
    sharedRead.restoring = true
    // Make restoreInstruction's initial proof undated while read.result stays active.
    openingAcknowledgements.delete(hubKey)
    openingDispatches.delete(msgID)

    // Gate restoreInstruction's first assertCoordinator return (attested = true) so we delete right before inspect().
    const origAssert = store.assertCoordinator.bind(store)
    let enteredAssert!: () => void
    const assertStarted = new Promise<void>(resolve => { enteredAssert = resolve })
    let gatedAssert = false
    store.assertCoordinator = async (mission, intent, opening) => {
      const res = await origAssert(mission, intent, opening)
      if (!gatedAssert) {
        gatedAssert = true
        enteredAssert()
        await assertGate
      }
      return res
    }

    // Clear read.proof.created temporarily only for the pre-inspect check isn't needed: pass a doc without created proof
    // and ensure restoreInstruction skips the initial wait loop by clearing checks before calling restoreInstruction,
    // then restore read.proof before inspect() joins read.result.
    sharedRead.checks = 0
    sharedRead.proof = { created: undefined }
    const restorePromise = native.restoreInstruction(withPending, undefined, () => {}, async () => {}, "confirm", "retry")
    await assertStarted

    // Simulate the narrow window where store.take removed the doc and forget cleared openingAcknowledgements
    // while read.result is still active (before or overlapping forget), then restore read.proof.created.
    sharedRead.proof = { created: 30_050 }
    await store.take(created.id, false)
    openingAcknowledgements.delete(hubKey)
    assert.equal(openingAcknowledgements.has(hubKey), false)

    releaseAssert()
    await restorePromise
    assert.equal(openingAcknowledgements.has(hubKey), false)
    assert.equal(openingReads.has(readKey), false)

    releaseReader1()
    await reader1
    assert.equal(openingAcknowledgements.has(hubKey), false)

    // 2. check === "changed" after delete also clears any residual openingAcknowledgements entry.
    const created2 = await h.callRpc("create", { title: "ChangedExitRace", objective: "Clear ack on changed after delete" }) as MissionDocV3
    const hubKey2 = `${token}:${created2.id}`
    const runID2 = created2.runs[0]!.id
    const msgID2 = "msg_changed_exit_delete_race"
    const pending2 = { sessionID: created2.sessionID!, runID: runID2, messageID: msgID2, text: "Go" }
    const storedKey2 = `missions-v3/${token}/${created2.id}`
    const stored2 = h.storageData.get(storedKey2) as unknown as MissionDocV3
    const withPending2: MissionDocV3 = { ...stored2, pendingInstruction: pending2 }
    h.storageData.set(storedKey2, withPending2 as unknown as Schema.Json)
    writeOpeningAck(token, withPending2, { at: 30_200, created: 30_201 })
    assert.equal(openingAcknowledgements.has(hubKey2), true)

    const store2 = harnessStore(h, withPending2)
    const origAssert2 = store2.assertCoordinator.bind(store2)
    store2.assertCoordinator = async (mission, intent, opening) => {
      await store2.take(created2.id, false)
      return origAssert2(mission, intent, opening)
    }
    const native2 = new MissionNativeBridge(h.ctx, store2, now)
    try {
      const outcome2 = await native2.restoreInstruction(withPending2, undefined, () => {}, async () => {}, "confirm", "retry")
      assert.equal(outcome2, undefined)
      assert.equal(openingAcknowledgements.has(hubKey2), false)
    } finally {
      openingAcknowledgements.delete(hubKey2)
      openingDispatches.delete(msgID2)
    }
  } finally {
    releaseAssert()
    releaseReader1()
    if (readKey) openingReads.delete(readKey)
    if (hubKey) openingAcknowledgements.delete(hubKey)
    openingDispatches.delete(msgID)
    await h.dispose()
  }
})

it("returns the resolved proof when reader 1 finishes lookup during reader 2's attested store.get on a live Mission", async () => {
  for (const mode of ["recover", "confirm"] as const) {
    let time = 31_000
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    const msgID = `msg_live_joined_read_${mode}`
    let releaseReader1!: () => void
    const reader1Gate = new Promise<void>(resolve => { releaseReader1 = resolve })
    let releaseJoinedGet!: () => void
    const joinedGetGate = new Promise<void>(resolve => { releaseJoinedGet = resolve })
    let readKey = ""
    let hubKey = ""
    try {
      const created = await h.callRpc("create", { title: `LiveJoinedRead-${mode}`, objective: "Keep resolved proof across awaited store.get" }) as MissionDocV3
      const promptsBefore = h.prompts.length
      const token = projectTokenFor(created.projectID, created.projectCanonical)
      hubKey = `${token}:${created.id}`
      const runID = created.runs[0]!.id
      const pendingInstruction = { sessionID: created.sessionID!, runID, messageID: msgID, text: "Go" }
      readKey = openingReadKey(token, created.id, pendingInstruction)
      const storedKey = `missions-v3/${token}/${created.id}`
      const stored = h.storageData.get(storedKey) as unknown as MissionDocV3
      // Undated acknowledgedOpeningID lets restoreInstruction enter proof && read.idle (attested = true) and then call inspect().
      const withPending: MissionDocV3 = { ...stored, pendingInstruction, acknowledgedOpeningID: msgID }
      h.storageData.set(storedKey, withPending as unknown as Schema.Json)

      let enteredSession!: () => void
      const sessionStarted = new Promise<void>(resolve => { enteredSession = resolve })
      const origSessionGet = h.ctx.session.get
      let gatedSession = false
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: msgID, time: { created: DateTime.makeUnsafe(31_050) } }]),
        get: (input: Parameters<typeof origSessionGet>[0]) => {
          if (!gatedSession) {
            gatedSession = true
            return Effect.promise(async () => {
              enteredSession()
              await reader1Gate
              return await Effect.runPromise(origSessionGet(input))
            })
          }
          return origSessionGet(input)
        },
      })

      const store = harnessStore(h, withPending)
      const native = new MissionNativeBridge(h.ctx, store, now)
      let promptMissionCalls = 0
      const origPromptMission = native.promptMission.bind(native)
      native.promptMission = (...args) => {
        promptMissionCalls++
        return origPromptMission(...args)
      }
      const idle: OpeningIdle = {
        at: 31_100,
        observed: nextObservation(),
        owned: true,
        adopt: () => {},
        discard: () => {},
        record: async () => false,
        replay: async () => {},
        takeOver: () => false,
      }
      // Reader 1 resolves the opening message proof and blocks inside recordOpeningIdles with read.result active.
      const reader1 = native.acceptsOpeningSignal(withPending, undefined, idle)
      await sessionStarted
      const sharedRead = openingReads.get(readKey)
      assert.ok(sharedRead?.result)
      assert.equal(sharedRead.proof?.created, 31_050)
      sharedRead.restoring = true
      sharedRead.checks = 0
      openingAcknowledgements.delete(hubKey)
      openingDispatches.delete(msgID)

      // Gate openingMessage's attested store.get(doc.id) after restoreInstruction's assertCoordinator succeeds.
      const origAssert = store.assertCoordinator.bind(store)
      let armJoinedGet = false
      store.assertCoordinator = async (mission, intent, opening) => {
        const res = await origAssert(mission, intent, opening)
        armJoinedGet = true
        return res
      }
      const origGet = store.get.bind(store)
      let enteredJoinedGet!: () => void
      const joinedGetStarted = new Promise<void>(resolve => { enteredJoinedGet = resolve })
      let gatedJoinedGet = false
      store.get = async (id, fresh) => {
        const res = await origGet(id, fresh)
        if (armJoinedGet && !gatedJoinedGet && id === created.id && fresh === undefined) {
          gatedJoinedGet = true
          enteredJoinedGet()
          await joinedGetGate
        }
        return res
      }

      const restorePromise = native.restoreInstruction(withPending, undefined, () => {}, async () => {}, mode, "retry")
      await joinedGetStarted
      assert.ok(sharedRead.result)

      // Reader 1 finishes lookup() while Reader 2 is suspended in store.get(doc.id):
      // read.result resets to undefined while read remains in openingReads (read.restoring === true).
      releaseReader1()
      await reader1
      assert.equal(sharedRead.result, undefined)
      assert.equal(openingReads.get(readKey), sharedRead)
      assert.equal(sharedRead.proof?.created, 31_050)

      releaseJoinedGet()
      const outcome = await restorePromise
      const delivered = outcome && "delivered" in outcome ? outcome.delivered : undefined
      assert.ok(delivered, `expected delivered outcome in ${mode} mode, got ${JSON.stringify(outcome)}`)
      assert.equal(delivered.pendingInstruction, undefined)
      assert.equal(delivered.autonomy?.openingSince, 31_050)
      assert.equal(promptMissionCalls, 0)
      assert.equal(h.prompts.length, promptsBefore)
    } finally {
      releaseJoinedGet()
      releaseReader1()
      if (readKey) openingReads.delete(readKey)
      if (hubKey) openingAcknowledgements.delete(hubKey)
      openingDispatches.delete(msgID)
      await h.dispose()
    }
  }
})
