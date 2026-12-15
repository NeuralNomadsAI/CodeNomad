import assert from "node:assert/strict"
import { it } from "node:test"
import { Effect, type Schema } from "effect"
import { openingAcknowledgements, readOpeningAck, writeOpeningAck } from "./opening-ack"
import { movingCalendar, withRegistrationMove } from "./registration-batches"
import { hubSlot, hubSlotKey, type MissionHubSlot } from "./runtime-hub"
import { idleReads, lifecycleBusy, withMissionLifecycleLock, withScheduleActivity } from "./runtime-locks"
import { MISSION_V3_VERSION, projectTokenFor, type MissionDocV3 } from "./schema"
import { MissionSessionBridge } from "./session-bridge"
import { MissionStoreV3, type MissionStorageAdapter } from "./store"
import { createMockPluginHarness } from "./test-harness"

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
  const enteredA = new Promise<void>(resolve => {
    void withMissionLifecycleLock(tokenA, docA.id, async () => {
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

