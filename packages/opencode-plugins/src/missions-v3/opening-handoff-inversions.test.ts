import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect, type Schema } from "effect"
import { Goal } from "@opencode/schema/goal"
import {
  createIdleCapture, deliveryOwner, matchesIdleCapture, matchesIdleTarget, type IdleHandoff,
} from "./idle-handoff"
import {
  adoptOpeningIdle, applyConfirmOpening, classifyOpeningAuthority, confirmOpeningInstruction,
  openingAcknowledgements, readOpeningAck, retainLiveOpeningProof, sameOpeningAck, writeOpeningAck,
} from "./opening-ack"
import { decideOpeningIdleOutcome, fencedByOpeningDispatch, needsOpeningContext } from "./opening-tracker"
import { MissionRuntimeV3 } from "./runtime"
import { MissionNativeBridge } from "./runtime-helpers"
import { nextObservation, observeIdle, openingReadKey, openingReads, type OpeningIdle, type OpeningRead } from "./runtime-locks"
import { decideGoalRecovery, MissionReconciler, type MissionReconcilerHost } from "./runtime-reconcile"
import { missionDocKey, projectTokenFor, stripUndefined, type MissionDocV3 } from "./schema"
import { MissionStoreV3, openingDispatches } from "./store"
import { createMockPluginHarness, harnessStore } from "./test-harness"

function gate() {
  let resolve!: () => void
  const promise = new Promise<void>(r => { resolve = r })
  return { promise, resolve }
}

function makeDoc(overrides: Partial<MissionDocV3> = {}): MissionDocV3 {
  const createdAt = 1_000
  return {
    version: 3,
    id: "msn_d03",
    projectID: "prj_d03",
    projectCanonical: "/tmp/proj-d03",
    rootID: "msn_d03",
    parentID: null,
    title: "D03",
    objective: "Verify opening and handoff inversions",
    template: "custom",
    status: "running",
    sessionID: "ses_d03",
    autoReport: true,
    nodes: [],
    schedules: [],
    runs: [{ id: "run_1", trigger: "manual", status: "running", startedAt: createdAt }],
    reports: [],
    autonomy: { phase: "working", turns: 0, stalls: 0, attempts: 0, tokens: 0, cost: 0, since: createdAt },
    pendingInstruction: { sessionID: "ses_d03", runID: "run_1", messageID: "msg_1", text: "Start pass 1" },
    revision: 2,
    createdAt,
    updatedAt: createdAt,
    ...overrides,
  }
}

function makeIdle(observed: number, overrides: Partial<OpeningIdle> = {}): OpeningIdle {
  return {
    at: 2_000,
    observed,
    owned: false,
    adopt: () => undefined,
    discard: () => undefined,
    record: async () => false,
    replay: async () => undefined,
    takeOver: () => true,
    ...overrides,
  }
}

// ---------------------------------------------------------------------------
// 1. Pure decision contracts & Inversion 1: ack vs idle / closure
// ---------------------------------------------------------------------------

it("D03 pure decisions: classifyOpeningAuthority, decideOpeningIdleOutcome, and decideGoalRecovery", () => {
  const pass1 = makeDoc()
  const owner = deliveryOwner(pass1)
  assert.equal(classifyOpeningAuthority(pass1, undefined, { owner }), "deleted")
  assert.equal(classifyOpeningAuthority(pass1, "unavailable", { owner }), "unavailable")
  assert.equal(classifyOpeningAuthority(pass1, pass1, { owner }), "same")
  assert.equal(classifyOpeningAuthority(pass1, { ...pass1, status: "paused" }, { owner }), "paused")
  assert.equal(classifyOpeningAuthority(pass1, { ...pass1, pendingInstruction: undefined }, { owner }), "confirmed")
  assert.equal(classifyOpeningAuthority(pass1, { ...pass1, status: "idle", pendingInstruction: undefined }, { owner }), "invalid")
  assert.equal(classifyOpeningAuthority(pass1, { ...pass1, status: "completed", pendingInstruction: undefined }, { owner }), "invalid")
  assert.equal(classifyOpeningAuthority(pass1, {
    ...pass1,
    runs: [{ ...pass1.runs[0]!, status: "completed", endedAt: 1_500 }, { id: "run_2", trigger: "schedule", status: "running", startedAt: 2_000 }],
    pendingInstruction: { sessionID: pass1.sessionID!, runID: "run_2", messageID: "msg_2", text: "Pass 2" },
  }, { owner }), "invalid")
  assert.equal(classifyOpeningAuthority(pass1, { ...pass1, adoptedMarkerID: "other_marker" }, { owner }), "invalid")

  // Monotonic dispatch fence: undated pre-dispatch observation stays unproved; dated earlier proof clears fence.
  assert.equal(fencedByOpeningDispatch(10, { at: 500, monotonicAt: 20 }, undefined), true)
  assert.equal(fencedByOpeningDispatch(10, { at: 500, monotonicAt: 20 }, 400), false)
  assert.equal(needsOpeningContext(undefined, undefined, false), true)
  assert.equal(needsOpeningContext(500, undefined, false), false)
  assert.equal(needsOpeningContext(undefined, undefined, true), false)
  assert.deepEqual(decideOpeningIdleOutcome({
    idleAt: 600, idleObserved: 10, sample: { busyAt: 550 },
    afterDispatch: { at: 500, monotonicAt: 20 }, latestBoundary: 500,
  }), { kind: "unproved" })
  assert.deepEqual(decideOpeningIdleOutcome({
    idleAt: 600, idleObserved: 10, sample: { busyAt: 450 },
    afterDispatch: { at: 500, monotonicAt: 20 }, provedCreated: 400, latestBoundary: 400,
  }), { kind: "record", start: 450 })

  // Completed own goal on a scheduled pass never re-arms.
  const ownComplete = { id: "g_1" as Goal.State["id"], status: "complete", objective: "Run", updatedAt: 10, boot: "b1", rounds: 1, maxRounds: 20 } as Goal.State
  assert.equal(decideGoalRecovery({ armedInThisProcess: false, released: false, unseenBlockedRestart: false, scheduled: true, boundGoalID: "g_1", live: ownComplete }), "settle-or-skip")
  assert.equal(decideGoalRecovery({ armedInThisProcess: false, released: false, unseenBlockedRestart: false, scheduled: true, boundGoalID: "g_0", live: ownComplete }), "settle-or-arm")
  assert.equal(decideGoalRecovery({ armedInThisProcess: true, released: false, unseenBlockedRestart: false, scheduled: true, boundGoalID: "g_1", live: null }), "skip")
})

it("D03 inversion 1: openingMessage seeing an already-confirmed pass never leaks openingDispatches or openingAcknowledgements", async () => {
  let time = 10_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  const msgID = "msg_inv1_confirmed"
  let ackKey = ""
  let readKey = ""
  try {
    const created = await h.callRpc("create", { title: "Inv1", objective: "Ack vs idle" }) as MissionDocV3
    const store = harnessStore(h, created)
    const token = store.projectToken
    ackKey = `${token}:${created.id}`
    const docKey = missionDocKey(token, created.id)
    const runID = created.runs[0]!.id
    const pendingInstruction = { sessionID: created.sessionID!, runID, messageID: msgID, text: "Go" }
    readKey = openingReadKey(token, created.id, pendingInstruction)
    const stored = h.storageData.get(docKey) as unknown as MissionDocV3
    const withPending: MissionDocV3 = { ...stored, pendingInstruction }
    h.storageData.set(docKey, withPending as unknown as Schema.Json)

    const contextEntered = gate()
    const contextRelease = gate()
    const createdAt = now()
    Object.assign(h.ctx.session, {
      context: () => Effect.promise(async () => {
        contextEntered.resolve()
        await contextRelease.promise
        return [{ type: "user", id: msgID, time: { created: DateTime.makeUnsafe(createdAt) } }]
      }),
    })

    const native = new MissionNativeBridge(h.ctx, store, now)
    h.sessions.get(created.sessionID!)!.time = { busy: DateTime.makeUnsafe(createdAt + 1), idle: DateTime.makeUnsafe(createdAt + 2) }
    const signalPromise = native.ownsExecution(withPending, createdAt + 2)
    await contextEntered.promise

    // Confirmation commits before context lookup finishes.
    const confirmed: MissionDocV3 = stripUndefined({
      ...withPending,
      revision: withPending.revision + 1,
      pendingInstruction: undefined,
      autonomy: { ...withPending.autonomy!, openingSince: createdAt },
    })
    h.storageData.set(docKey, confirmed as unknown as Schema.Json)
    native.releaseOpening(confirmed)

    contextRelease.resolve()
    const owns = await signalPromise
    assert.equal(owns, true)
    assert.equal(openingDispatches.has(msgID), false)
    assert.equal(openingAcknowledgements.has(ackKey), false)
  } finally {
    openingDispatches.delete(msgID)
    if (ackKey) openingAcknowledgements.delete(ackKey)
    if (readKey) openingReads.delete(readKey)
    await h.dispose()
  }
})

it("D03 inversion 1: adoptOpeningIdle discards displaced idle so idleOrders never leaks or deadlocks order.later()", async () => {
  const turnKey = "d03:adopt-idle-order"
  const obs1 = nextObservation()
  const obs2 = nextObservation()
  const obs3 = nextObservation()
  const order1 = observeIdle(turnKey, obs1)
  const order2 = observeIdle(turnKey, obs2)
  const finish2 = order2.beginCheck()
  let adopted2 = false
  let discarded2 = 0
  let adopted3 = 0

  const idle2 = makeIdle(obs2, {
    adopt: () => {
      if (adopted2) return
      adopted2 = true
      order2.retain()
    },
    discard: accepted => {
      if (!adopted2) return
      adopted2 = false
      discarded2++
      finish2(Boolean(accepted))
      order2.release()
    },
  })
  const idle3 = makeIdle(obs3, {
    adopt: () => { adopted3++ },
  })

  try {
    const read: OpeningRead = {}
    assert.equal(adoptOpeningIdle(read, idle2, "gte"), true)
    assert.equal(order1.later().length, 1)

    // Replacing read.idle with a newer ack.idle must discard idle2 and unblock order1.later().
    assert.equal(adoptOpeningIdle(read, idle3, "gt"), true)
    assert.equal(read.idle, idle3)
    assert.equal(adopted3, 1)
    assert.equal(discarded2, 1)
    assert.equal(order1.later().length, 0)

    // An older candidate must not displace idle3.
    assert.equal(adoptOpeningIdle(read, makeIdle(obs1), "gt"), false)
    assert.equal(read.idle, idle3)
  } finally {
    order2.release()
    order1.release()
  }
})

// ---------------------------------------------------------------------------
// 2. Inversion 2: Plugin unload / dual-copy handoff
// ---------------------------------------------------------------------------

it("D03 inversion 2: retainLiveOpeningProof never resurrects an in-process cleared initialAck on storage outage or invalidated owner", async () => {
  const token = projectTokenFor("proj_inv2", "/tmp/proj-inv2")
  const doc = makeDoc({ id: "msn_inv2", projectID: "proj_inv2", projectCanonical: "/tmp/proj-inv2" })
  const saved = doc.pendingInstruction!
  const ackKey = `${token}:${doc.id}`
  const owner = deliveryOwner(doc)
  const released: MissionDocV3[] = []
  let purged = 0

  try {
    // 2a. initialAck was present, then deleted in-process before storage became unavailable.
    writeOpeningAck(token, doc, { at: 1_000, created: 1_001, owner })
    const initialAck = readOpeningAck(token, doc)!
    assert.ok(initialAck)
    openingAcknowledgements.delete(ackKey)
    const read1: OpeningRead = { proof: { created: 1_001 }, retainIdle: () => undefined }
    const offlineStore = { get: async () => { throw new Error("storage offline") } } as unknown as MissionStoreV3
    await retainLiveOpeningProof({
      projectToken: token, doc, saved, read: read1, initialAck, owner, interrupted: false,
      openingStart: () => 1_001, store: offlineStore,
      purgeOpening: () => { purged++ }, releaseOpening: d => { released.push(d) },
    })
    assert.equal(openingAcknowledgements.has(ackKey), false)
    assert.equal(read1.retainIdle, undefined)
    assert.equal(purged, 0)

    // 2b. Storage authoritatively reports the pass confirmed or closed: stale ack is released, not retained.
    writeOpeningAck(token, doc, { at: 1_000, created: 1_001, owner })
    const closedDoc: MissionDocV3 = { ...doc, revision: doc.revision + 1, status: "completed", pendingInstruction: undefined }
    const closedStore = { get: async () => closedDoc } as unknown as MissionStoreV3
    await retainLiveOpeningProof({
      projectToken: token, doc, saved, read: { proof: { created: 1_001 } }, initialAck, owner, interrupted: false,
      openingStart: () => 1_001, store: closedStore,
      purgeOpening: () => { purged++ },
      releaseOpening: d => {
        released.push(d)
        openingAcknowledgements.delete(ackKey)
      },
    })
    assert.equal(released.length, 1)
    assert.equal(released[0]!.status, "completed")
    assert.equal(openingAcknowledgements.has(ackKey), false)
  } finally {
    openingAcknowledgements.delete(ackKey)
  }
})

it("D03 inversion 2: createIdleCapture hands off exactly once to a surviving peer and refuses closed or owner-changed restores", () => {
  const doc = makeDoc({ pendingInstruction: undefined })
  const owner = deliveryOwner(doc)
  const initiator = { name: "location-a" }
  const peer = { name: "location-b" }
  let seq = 10
  const capture = createIdleCapture(doc, undefined, 0, initiator, () => ++seq, owner)
  const receivedA: Array<IdleHandoff | undefined> = []
  const receivedB: Array<IdleHandoff | undefined> = []

  // Paused / wrong-owner captures are rejected.
  assert.equal(capture.read.onIdle(false, 1_200, h => receivedA.push(h), {
    observed: 11, mission: { ...doc, status: "paused" }, reader: initiator, alive: () => true,
  }), false)
  assert.equal(capture.read.onIdle(false, 1_200, h => receivedA.push(h), {
    observed: 12, mission: { ...doc, adoptedMarkerID: "other" }, reader: initiator, alive: () => true,
  }), false)

  // Both copies observe idle; Location A then unloads while Location B stays alive.
  let aliveA = true
  assert.equal(capture.read.onIdle(true, 1_300, h => receivedA.push(h), {
    observed: 13, mission: doc, reader: initiator, alive: () => aliveA,
  }), true)
  assert.equal(capture.read.onIdle(false, 1_400, h => receivedB.push(h), {
    observed: 14, mission: doc, reader: peer, alive: () => true,
  }), true)
  aliveA = false

  // Closed restore refuses handoff without consuming the single replay slot.
  assert.equal(capture.replay({ ...doc, status: "completed" }, 1_250), false)
  assert.equal(receivedB.length, 0)

  // Live restore hands off once to surviving peer B with DeliveryOwner attached; second replay is a no-op.
  assert.equal(capture.replay(doc, 1_250), true)
  assert.equal(capture.replay(doc, 1_250), false)
  assert.equal(receivedA.length, 0)
  assert.equal(receivedB.length, 1)
  assert.equal(receivedB[0]?.owned, false)
  assert.equal(receivedB[0]?.reconcileBusyAt, 1_250)
  assert.deepEqual(receivedB[0]?.target.owner, owner)
})

// ---------------------------------------------------------------------------
// 3. Inversion 3: Concurrent wake / reconcile during handoff or activity end
// ---------------------------------------------------------------------------

it("D03 inversion 3: matchesIdleCapture and matchesIdleTarget enforce DeliveryOwner, inherited pin, and active autonomy phase", () => {
  const child = makeDoc({ parentID: "msn_parent", rootID: "msn_parent", pendingInstruction: undefined })
  const owner = { ...deliveryOwner(child), inherited: "ses_parent" }
  const target = {
    missionID: child.id, sessionID: child.sessionID!, runID: "run_1",
    turns: 0, since: child.autonomy!.since, owner,
  }

  // Legitimate first-move pin matches; wrong parent pin or marker mismatch rejects.
  assert.equal(matchesIdleTarget({ ...child, parentID: null, nativeParentSessionID: "ses_parent" }, target), true)
  assert.equal(matchesIdleTarget({ ...child, parentID: null, nativeParentSessionID: "ses_other" }, target), false)
  assert.equal(matchesIdleTarget({ ...child, adoptedMarkerID: "marker_other" }, target), false)

  // Non-active autonomy phases reject idle handoff replay.
  for (const phase of ["finished", "interrupted", "budget"] as const) {
    assert.equal(matchesIdleTarget({ ...child, autonomy: { ...child.autonomy!, phase } }, target), false)
  }
  assert.equal(matchesIdleCapture({ ...child, status: "idle" }, child, undefined, owner), false)
})

it("D03 inversion 3: reconcileGoalLocked settles a final report accepted during readGoal without re-arming", async () => {
  let time = 20_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const m = await h.callRpc("create", { title: "NativeReportRace", objective: "Settle before re-arm", start: true }) as MissionDocV3
    const sid = m.sessionID!
    const commandsBefore = h.commands.filter(c => c.sessionID === sid && c.name === "goal").length
    assert.equal(commandsBefore, 1)

    const goalReadEntered = gate()
    const goalReadRelease = gate()
    const origRpc = h.ctx.rpc
    let intercepted = false
    Object.assign(h.ctx, {
      rpc: (def: Parameters<typeof origRpc>[0]) => {
        const client = origRpc(def) as unknown as { get: (input: { sessionID: string }) => Effect.Effect<Goal.State | null, unknown> }
        return {
          ...client,
          get: (input: { sessionID: string }) => {
            if (intercepted || input.sessionID !== sid) return client.get(input)
            intercepted = true
            return Effect.promise(async () => {
              goalReadEntered.resolve()
              await goalReadRelease.promise
              return null
            })
          },
        }
      },
    })

    const reportSaved = gate()
    const origSet = h.ctx.storage.set
    Object.assign(h.ctx.storage, {
      set: (key: string, value: Schema.Json) => origSet(key, value).pipe(Effect.tap(() => Effect.sync(() => {
        const doc = value as unknown as Partial<MissionDocV3>
        if (doc.id === m.id && Array.isArray(doc.reports) && doc.reports.length > 0) reportSaved.resolve()
      }))),
    })

    const restarted = new MissionRuntimeV3(h.ctx, harnessStore(h, m), { now })
    const reconcilePromise = restarted.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
    await goalReadEntered.promise

    // Final report arrives and defers while reconcileGoalLocked awaits readGoal inside withGoalControl.
    const reportPromise = h.callTool("mission_report", { outcome: "completed", summary: "Done during readGoal" }, sid)
    await reportSaved.promise
    goalReadRelease.resolve()
    await Promise.all([reconcilePromise, reportPromise])

    const finalDoc = (await h.callRpc("get", { missionID: m.id })).mission as MissionDocV3
    assert.equal(finalDoc.status, "completed")
    assert.equal(h.commands.filter(c => c.sessionID === sid && c.name === "goal" && c.text !== "clear").length, commandsBefore)
  } finally {
    await h.dispose()
  }
})

for (const sessionBusy of [false, true] as const) {
  it(`D03 inversion 3 & 5: scheduled pass completing during reconcileGoalLocked never re-arms (busy: ${sessionBusy})`, async () => {
    let time = 30_000
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
    try {
      const m = await h.callRpc("create", {
        title: "ScheduledCompleteRace",
        objective: "Never re-arm completed scheduled pass",
        start: true,
        schedules: [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }],
      }) as MissionDocV3
      const sid = m.sessionID!
      const goal = h.goals.get(sid)!
      assert.ok(goal)
      const commandsBefore = h.commands.filter(c => c.sessionID === sid && c.name === "goal").length

      // First readGoal (inside initial settleIdlePass) sees active; second readGoal (reconcileGoalLocked) sees complete.
      let goalReads = 0
      const origRpc = h.ctx.rpc
      Object.assign(h.ctx, {
        rpc: (def: Parameters<typeof origRpc>[0]) => {
          const client = origRpc(def) as unknown as { get: (input: { sessionID: string }) => Effect.Effect<Goal.State | null, unknown> }
          return {
            ...client,
            get: (input: { sessionID: string }) => {
              if (input.sessionID !== sid) return client.get(input)
              goalReads++
              if (goalReads === 1) return Effect.succeed(goal)
              const completed: Goal.State = { ...goal, status: "complete", updatedAt: now() }
              h.goals.set(sid, completed)
              h.sessions.get(sid)!.time = sessionBusy
                ? { busy: DateTime.makeUnsafe(now()) }
                : { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now() + 1) }
              return Effect.succeed(completed)
            },
          }
        },
      })

      const restarted = new MissionRuntimeV3(h.ctx, harnessStore(h, m), { now })
      await restarted.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })

      const after = (await h.callRpc("get", { missionID: m.id })).mission as MissionDocV3
      assert.equal(h.commands.filter(c => c.sessionID === sid && c.name === "goal").length, commandsBefore)
      assert.equal(after.status, sessionBusy ? "running" : "idle")
    } finally {
      await h.dispose()
    }
  })
}

// ---------------------------------------------------------------------------
// 4. Inversion 4: Late ack from an old pass arriving during the next pass
// ---------------------------------------------------------------------------

it("D03 inversion 4: late Pass 1 confirmOpeningInstruction leaves Pass 2 revision, pendingInstruction, and emits untouched", async () => {
  let time = 40_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  try {
    const created = await h.callRpc("create", { title: "LateAck", objective: "Pass 1 vs Pass 2" }) as MissionDocV3
    const store = harnessStore(h, created)
    const docKey = missionDocKey(store.projectToken, created.id)
    const stored = h.storageData.get(docKey) as unknown as MissionDocV3
    const pass1Pending = { sessionID: created.sessionID!, runID: stored.runs[0]!.id, messageID: "msg_pass1", text: "Pass 1" }
    const pass1Doc: MissionDocV3 = { ...stored, pendingInstruction: pass1Pending }

    // Advance storage to Pass 2 with its own runID and pendingInstruction.
    const pass2Pending = { sessionID: created.sessionID!, runID: "run_pass2", messageID: "msg_pass2", text: "Pass 2" }
    const pass2Doc: MissionDocV3 = {
      ...stored,
      revision: stored.revision + 3,
      runs: [
        { ...stored.runs[0]!, status: "completed", endedAt: now() },
        { id: "run_pass2", trigger: "schedule", status: "running", startedAt: now() },
      ],
      autonomy: { ...stored.autonomy!, turns: 0, since: now() },
      pendingInstruction: pass2Pending,
    }
    h.storageData.set(docKey, pass2Doc as unknown as Schema.Json)

    const emitted: MissionDocV3[] = []
    const native = new MissionNativeBridge(h.ctx, store, now)
    const outcome = await confirmOpeningInstruction({
      store,
      doc: pass1Doc,
      saved: pass1Pending,
      emit: doc => emitted.push(doc),
      hold: false,
      dispatchAt: now(),
      created: now(),
      owner: deliveryOwner(pass1Doc),
      sameCoordinator: (a, b) => native.sameCoordinator(a, b),
      sameOpeningTurn: (a, b) => native.sameOpeningTurn(a, b),
      openingStart: (d, b, c) => native.openingStart(d, b, c),
      interrupted: () => false,
      purgeOpening: () => undefined,
    })

    const after = await store.get(created.id)
    assert.equal(outcome, undefined)
    assert.equal(emitted.length, 0)
    assert.equal(after?.revision, pass2Doc.revision)
    assert.deepEqual(after?.pendingInstruction, pass2Pending)
    assert.equal(after?.runs.at(-1)?.id, "run_pass2")
  } finally {
    await h.dispose()
  }
})

it("D03 inversion 4: late Pass 1 openingMessage never pollutes openingDispatches or displaces Pass 2 OpeningAck", async () => {
  let time = 50_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  const msgPass1 = "msg_late_pass1"
  let ackKey = ""
  let readKey1 = ""
  try {
    const created = await h.callRpc("create", { title: "Pass1VsPass2", objective: "Isolate passes" }) as MissionDocV3
    const store = harnessStore(h, created)
    const token = store.projectToken
    ackKey = `${token}:${created.id}`
    const docKey = missionDocKey(token, created.id)
    const stored = h.storageData.get(docKey) as unknown as MissionDocV3
    const pass1Pending = { sessionID: created.sessionID!, runID: stored.runs[0]!.id, messageID: msgPass1, text: "Pass 1" }
    readKey1 = openingReadKey(token, created.id, pass1Pending)
    const pass1Doc: MissionDocV3 = { ...stored, pendingInstruction: pass1Pending }
    h.storageData.set(docKey, pass1Doc as unknown as Schema.Json)

    const contextEntered = gate()
    const contextRelease = gate()
    const pass1Created = now()
    Object.assign(h.ctx.session, {
      context: () => Effect.promise(async () => {
        contextEntered.resolve()
        await contextRelease.promise
        return [{ type: "user", id: msgPass1, time: { created: DateTime.makeUnsafe(pass1Created) } }]
      }),
    })

    const native = new MissionNativeBridge(h.ctx, store, now)
    h.sessions.get(created.sessionID!)!.time = { busy: DateTime.makeUnsafe(pass1Created + 1) }
    const checkPromise = native.ownsExecution(pass1Doc, pass1Created + 2)
    await contextEntered.promise

    // Pass 1 closes and Pass 2 begins with its own OpeningAck before Pass 1's context call returns.
    const pass2Pending = { sessionID: created.sessionID!, runID: "run_pass2", messageID: "msg_pass2", text: "Pass 2" }
    const pass2Doc: MissionDocV3 = {
      ...stored,
      revision: stored.revision + 2,
      runs: [
        { ...stored.runs[0]!, status: "completed", endedAt: now() },
        { id: "run_pass2", trigger: "schedule", status: "running", startedAt: now() },
      ],
      pendingInstruction: pass2Pending,
    }
    h.storageData.set(docKey, pass2Doc as unknown as Schema.Json)
    writeOpeningAck(token, pass2Doc, { at: now(), created: now() })

    contextRelease.resolve()
    const accepted = await checkPromise
    assert.equal(accepted, false)
    assert.equal(openingDispatches.has(msgPass1), false)
    assert.equal(readOpeningAck(token, pass2Doc)?.pendingInstruction?.messageID, "msg_pass2")
    assert.equal(readOpeningAck(token, pass1Doc), undefined)
  } finally {
    openingDispatches.delete(msgPass1)
    if (ackKey) openingAcknowledgements.delete(ackKey)
    if (readKey1) openingReads.delete(readKey1)
    await h.dispose()
  }
})

// ---------------------------------------------------------------------------
// 5. Inversion 5: Already-terminated / idle Mission receiving late signals
// ---------------------------------------------------------------------------

it("D03 inversion 5: sameOpeningAck and writeOpeningAck reject idle, draft, terminal, and wrong-run docs; releaseOpening purges stale openingReads", async () => {
  const token = projectTokenFor("proj_inv5", "/tmp/proj-inv5")
  const running = makeDoc({ id: "msn_inv5", projectID: "proj_inv5", projectCanonical: "/tmp/proj-inv5" })
  const ackKey = `${token}:${running.id}`
  try {
    for (const status of ["idle", "draft", "completed", "failed", "stopped"] as const) {
      const stale = { ...running, status }
      writeOpeningAck(token, stale, { at: 1_000, created: 1_001 })
      assert.equal(openingAcknowledgements.has(ackKey), false, `status=${status} must not write ack`)
    }
    const wrongRun = { ...running, runs: [{ id: "run_other", trigger: "manual" as const, status: "running" as const, startedAt: 2_000 }] }
    writeOpeningAck(token, wrongRun, { at: 1_000, created: 1_001 })
    assert.equal(openingAcknowledgements.has(ackKey), false)

    // A live ack does not match idle, terminal, or mismatched run docs.
    writeOpeningAck(token, running, { at: 1_000, created: 1_001 })
    const liveAck = openingAcknowledgements.get(ackKey)!
    assert.equal(sameOpeningAck(running, liveAck), true)
    assert.equal(sameOpeningAck({ ...running, status: "idle" }, liveAck), false)
    assert.equal(sameOpeningAck({ ...running, status: "completed" }, liveAck), false)
    assert.equal(sameOpeningAck(wrongRun, liveAck), false)

    // Non-autonomy applyConfirmOpening refuses idle/completed docs too.
    const nativeDoc = makeDoc({ autonomy: undefined, status: "idle" })
    const unchanged = applyConfirmOpening({
      doc: makeDoc({ autonomy: undefined }),
      cur: nativeDoc,
      saved: nativeDoc.pendingInstruction!,
      hold: false,
      since: 1_000,
      sameCoordinator: () => true,
      sameOpeningTurn: () => false,
      openingStart: () => 1_000,
      interrupted: () => false,
      onVerify: () => undefined,
    })
    assert.equal(unchanged, nativeDoc)
  } finally {
    openingAcknowledgements.delete(ackKey)
  }
})

it("D03 inversion 5: closing a pass to idle or completed purges stale openingReads so finishOpeningCheck never resurrects ack or triggers takeOver", async () => {
  let time = 60_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  const msgID = "msg_inv5_closed"
  let ackKey = ""
  let readKey = ""
  try {
    const created = await h.callRpc("create", { title: "Inv5Closed", objective: "Late idle on closed pass" }) as MissionDocV3
    const store = harnessStore(h, created)
    const token = store.projectToken
    ackKey = `${token}:${created.id}`
    const docKey = missionDocKey(token, created.id)
    const stored = h.storageData.get(docKey) as unknown as MissionDocV3
    const pendingInstruction = { sessionID: created.sessionID!, runID: stored.runs[0]!.id, messageID: msgID, text: "Go" }
    readKey = openingReadKey(token, created.id, pendingInstruction)
    const withPending: MissionDocV3 = { ...stored, pendingInstruction, acknowledgedOpeningID: msgID }
    h.storageData.set(docKey, withPending as unknown as Schema.Json)
    openingDispatches.set(msgID, { at: now(), created: now(), confirmed: true })

    const sessionEntered = gate()
    const sessionRelease = gate()
    Object.assign(h.ctx.session, {
      get: () => Effect.promise(async () => {
        sessionEntered.resolve()
        await sessionRelease.promise
        throw new Error("session offline")
      }),
    })

    let takeOvers = 0
    const idle = makeIdle(nextObservation(), {
      owned: true,
      takeOver: () => { takeOvers++; return true },
    })
    const native = new MissionNativeBridge(h.ctx, store, now)
    const signalPromise = native.acceptsOpeningSignal(withPending, undefined, idle)
    await sessionEntered.promise

    // Mission settles to idle while the opening idle check is still in flight.
    const settledIdle: MissionDocV3 = stripUndefined({
      ...withPending,
      revision: withPending.revision + 1,
      status: "idle",
      pendingInstruction: undefined,
      runs: [{ ...withPending.runs[0]!, status: "completed", endedAt: now() }],
      autonomy: { ...withPending.autonomy!, phase: "finished" },
    })
    h.storageData.set(docKey, settledIdle as unknown as Schema.Json)
    native.releaseOpening(settledIdle)
    assert.equal(openingReads.has(readKey), false)

    sessionRelease.resolve()
    const outcome = await signalPromise
    assert.equal(outcome, false)
    assert.equal(takeOvers, 0)
    assert.equal(openingAcknowledgements.has(ackKey), false)
    assert.equal(openingReads.has(readKey), false)
  } finally {
    openingDispatches.delete(msgID)
    if (ackKey) openingAcknowledgements.delete(ackKey)
    if (readKey) openingReads.delete(readKey)
    await h.dispose()
  }
})

it("D03 inversion 4: late Pass 1 goal change arriving during Pass 2 leaves Pass 2 goal and revision untouched", async () => {
  let time = 70_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const m = await h.callRpc("create", {
      title: "GoalPassRace",
      objective: "Isolate goal state across passes",
      start: true,
      schedules: [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }],
    }) as MissionDocV3
    const sid = m.sessionID!
    const pass1Goal = h.goals.get(sid)!
    assert.ok(pass1Goal)

    // Complete Pass 1 and start Pass 2 with a distinct active goal.
    await h.callTool("mission_report", { outcome: "completed", summary: "Pass 1 done" }, sid)
    await h.callRpc("control", { missionID: m.id, action: "start" })
    const pass2Doc = (await h.callRpc("get", { missionID: m.id })).mission as MissionDocV3
    const pass2Goal = h.goals.get(sid)!
    assert.notEqual(pass2Goal.id, pass1Goal.id)

    // Deliver a late Pass 1 completion event while Pass 2's goal remains live.
    const runtime = new MissionRuntimeV3(h.ctx, harnessStore(h, pass2Doc), { now })
    await runtime.handleGoalChanged(sid, { ...pass1Goal, status: "complete", updatedAt: now() })
    const after = (await h.callRpc("get", { missionID: m.id })).mission as MissionDocV3
    assert.equal(after.status, "running")
    assert.equal(after.revision, pass2Doc.revision)
    assert.equal(after.goal?.goalID, pass2Goal.id)
    assert.equal(after.goal?.status, "active")
  } finally {
    await h.dispose()
  }
})

it("D03 inversion 5: late idle on a completed autonomous Mission never re-arms or sends a continuation", async () => {
  let time = 80_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  try {
    const m = await h.callRpc("create", { title: "TerminatedIdle", objective: "Finish once" }) as MissionDocV3
    const sid = m.sessionID!
    const promptsBefore = h.prompts.length
    await h.callTool("mission_report", { outcome: "completed", summary: "Finished" }, sid)
    const finished = (await h.callRpc("get", { missionID: m.id })).mission as MissionDocV3
    assert.equal(finished.status, "completed")

    const runtime = new MissionRuntimeV3(h.ctx, harnessStore(h, finished), { now })
    h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now() + 1) }
    await runtime.handleSessionIdle(sid, 0)
    await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })

    const after = (await h.callRpc("get", { missionID: m.id })).mission as MissionDocV3
    assert.equal(after.status, "completed")
    assert.equal(after.revision, finished.revision)
    assert.equal(h.prompts.length, promptsBefore)
  } finally {
    await h.dispose()
  }
})

it("D03 review fix 1: no-op store.update in recordGoalState, rememberBlockedRestart, and applyGoalChangeLocked writes nothing and keeps revision unchanged", async () => {
  let time = 90_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const m = await h.callRpc("create", {
      title: "NoopUpdateGuard",
      objective: "Skip no-op writes on stale pass",
      start: true,
      schedules: [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }],
    }) as MissionDocV3
    const sid = m.sessionID!
    const store = harnessStore(h, m)
    const docKey = missionDocKey(store.projectToken, m.id)
    const pass1Doc = (await store.get(m.id))!
    const pass1Goal = h.goals.get(sid)!

    // Advance storage to Pass 2 so every stale Pass 1 reconciler mutation hits `return cur`.
    const pass2Doc: MissionDocV3 = stripUndefined({
      ...pass1Doc,
      revision: pass1Doc.revision + 2,
      runs: [
        { ...pass1Doc.runs[0]!, status: "completed", endedAt: now() },
        { id: "run_pass2", trigger: "schedule", status: "running", startedAt: now() },
      ],
      goal: { goalID: "goal_pass2", status: "active", issued: true, restartResumes: 0, updatedAt: now() },
    })
    h.storageData.set(docKey, pass2Doc as unknown as Schema.Json)

    let storageSets = 0
    const origSet = h.ctx.storage.set
    Object.assign(h.ctx.storage, {
      set: (key: string, value: Schema.Json) => {
        storageSets++
        return origSet(key, value)
      },
    })

    const emitted: MissionDocV3[] = []
    const native = new MissionNativeBridge(h.ctx, store, now)
    const host = {
      store,
      native,
      autonomy: undefined as never,
      idlePublication: undefined as never,
      armedInThisProcess: new Set<string>(),
      now,
      passContext: undefined as never,
      isAborted: () => false,
      emit: (doc: MissionDocV3) => { emitted.push(doc) },
      trackChildDelivery: () => undefined,
      ensureRootCoordinator: async (doc: MissionDocV3) => ({ mission: doc }),
      ensureCalendarCoordinator: async (doc: MissionDocV3) => doc,
      reconcileCalendarLink: async (_b: MissionDocV3, child: MissionDocV3) => child,
      syncParentNode: async () => undefined,
      recheckInstruction: () => undefined,
      recheckDeferredTicks: () => undefined,
      recheckReleasedPass: () => undefined,
      recheckChildWait: () => undefined,
      recheckAutonomousParent: async () => undefined,
      controlMission: async () => ({ affectedIDs: [] }),
    } satisfies MissionReconcilerHost
    const reconciler = new MissionReconciler(host)

    // 1. Direct no-op store.update leaves storage untouched and revision unchanged.
    const untouched = await store.update(m.id, undefined, cur => cur, "retry")
    assert.equal(untouched.revision, pass2Doc.revision)
    assert.equal(storageSets, 0)

    // 2. recordGoalState via applyGoalChangeLocked with stale Pass 1 snapshot.
    await reconciler.applyGoalChangeLocked(pass1Doc, { ...pass1Goal, status: "complete", updatedAt: now() })
    assert.equal(storageSets, 0)
    assert.equal(emitted.length, 0)

    // 3. applyGoalChangeLocked childWait-interrupted branch with stale Pass 1 wait.
    const staleWaitDoc: MissionDocV3 = {
      ...pass1Doc,
      goal: {
        ...pass1Doc.goal!,
        childWait: { sessionID: sid, runID: pass1Doc.runs[0]!.id, pausedAt: now() },
      },
    }
    h.goals.set(sid, null)
    await reconciler.applyGoalChangeLocked(staleWaitDoc, null)
    assert.equal(storageSets, 0)
    assert.equal(emitted.length, 0)

    // 4. rememberBlockedRestart via private call on stale Pass 1 snapshot.
    const pausedRestart: Goal.State = { ...pass1Goal, status: "paused", reason: "The server restarted while the goal was active", updatedAt: now() }
    await (reconciler as unknown as { rememberBlockedRestart: (doc: MissionDocV3, live: Goal.State | null) => Promise<void> })
      .rememberBlockedRestart(pass1Doc, pausedRestart)
    assert.equal(storageSets, 0)
    assert.equal(emitted.length, 0)

    const finalDoc = (await store.get(m.id))!
    assert.equal(finalDoc.revision, pass2Doc.revision)
    assert.equal(finalDoc.goal?.goalID, "goal_pass2")
  } finally {
    await h.dispose()
  }
})

it("D03 review fix 2: stale releaseOpening(pass1Snapshot) never purges a newer Pass 2 OpeningRead", async () => {
  let time = 95_000
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  const msgPass2 = "msg_pass2_live_read"
  let ackKey = ""
  let readKeyPass2 = ""
  try {
    const created = await h.callRpc("create", { title: "StaleReleaseGuard", objective: "Protect Pass 2 OpeningRead" }) as MissionDocV3
    const store = harnessStore(h, created)
    const token = store.projectToken
    ackKey = `${token}:${created.id}`
    const docKey = missionDocKey(token, created.id)
    const base = h.storageData.get(docKey) as unknown as MissionDocV3

    const pass1Pending = { sessionID: created.sessionID!, runID: base.runs[0]!.id, messageID: "msg_pass1_old", text: "Pass 1" }
    const pass1Doc: MissionDocV3 = { ...base, revision: 2, pendingInstruction: pass1Pending }

    const pass2Pending = { sessionID: created.sessionID!, runID: "run_pass2", messageID: msgPass2, text: "Pass 2" }
    const pass2Doc: MissionDocV3 = {
      ...base,
      revision: 6,
      runs: [
        { ...base.runs[0]!, status: "completed", endedAt: now() },
        { id: "run_pass2", trigger: "schedule", status: "running", startedAt: now() },
      ],
      pendingInstruction: pass2Pending,
    }
    h.storageData.set(docKey, pass2Doc as unknown as Schema.Json)
    readKeyPass2 = openingReadKey(token, created.id, pass2Pending)

    // Pass 2 opens its OpeningRead via acceptsOpeningSignal (before any OpeningAck exists).
    const sessionEntered = gate()
    const sessionRelease = gate()
    Object.assign(h.ctx.session, {
      context: () => Effect.promise(async () => {
        sessionEntered.resolve()
        await sessionRelease.promise
        return []
      }),
    })

    let discardedPass2 = 0
    const pass2Idle = makeIdle(nextObservation(), {
      owned: true,
      discard: () => { discardedPass2++ },
    })
    const native = new MissionNativeBridge(h.ctx, store, now)
    const pass2Check = native.acceptsOpeningSignal(pass2Doc, undefined, pass2Idle)
    await sessionEntered.promise
    const liveRead = openingReads.get(readKeyPass2)
    assert.ok(liveRead)
    assert.equal(liveRead.revision, pass2Doc.revision)

    // Stale Pass 1 snapshots (completed, idle, running with Pass 1 pending, turns > 0) must not purge Pass 2's read.
    native.releaseOpening({ ...pass1Doc, status: "completed", pendingInstruction: undefined, revision: 3 })
    native.releaseOpening({ ...pass1Doc, status: "idle", pendingInstruction: undefined, revision: 4 })
    native.releaseOpening({ ...pass1Doc, status: "running", revision: 5 })
    native.releaseOpening({ ...pass1Doc, status: "running", pendingInstruction: undefined, autonomy: { ...pass1Doc.autonomy!, turns: 1 }, revision: 5 })
    assert.equal(openingReads.get(readKeyPass2), liveRead)
    assert.equal(discardedPass2, 0)

    // Also verify protection when Pass 2 has an OpeningAck at higher revision.
    writeOpeningAck(token, pass2Doc, { at: now(), created: now() })
    native.releaseOpening({ ...pass1Doc, status: "completed", pendingInstruction: undefined, revision: 5 })
    assert.equal(openingReads.get(readKeyPass2), liveRead)
    assert.equal(readOpeningAck(token, pass2Doc)?.pendingInstruction?.messageID, msgPass2)

    sessionRelease.resolve()
    await pass2Check
  } finally {
    openingDispatches.delete(msgPass2)
    if (ackKey) openingAcknowledgements.delete(ackKey)
    if (readKeyPass2) openingReads.delete(readKeyPass2)
    await h.dispose()
  }
})
