import assert from "node:assert/strict"
import { describe, it } from "node:test"
import type { Goal } from "@opencode/schema/goal"
import { Schema } from "effect"
import { MissionAutonomy, newPass } from "./autonomy"
import {
  canArmMissionGoal,
  classifyInstructionPass,
  collectResumeOpenings,
  continuationMode,
  decideAutonomyIdle,
  decideAutonomyReconcileActivity,
  decideAutonomyReconcilePre,
  decideAutonomyWakeOutcome,
  decideInstructionDelivery,
  decideResumeNode,
  deliveryOwner,
  hasActiveAutonomyPass,
  hasResumableAutonomousOpening,
  hasSettledWork,
  heldResumeNodes,
  initResumeGuards,
} from "./delivery-decision"
import { isRestartResumable } from "./goal-bridge"
import { MissionNativeBridge } from "./runtime-helpers"
import {
  decodeMissionDoc,
  missionDocKey,
  projectTokenFor,
  stripUndefined,
  type Autonomy,
  type MissionDocV3,
  type MissionStatus,
} from "./schema"
import { createMockPluginHarness, harnessStore } from "./test-harness"

const PROJECT_ID = "prj_demo"
const PROJECT_CANONICAL = "/repo/demo"
const PROJECT_TOKEN = projectTokenFor(PROJECT_ID, PROJECT_CANONICAL)

function makeGoal(overrides: Partial<Goal.State> = {}): Goal.State {
  return {
    id: "goal_1",
    objective: "Finish mission",
    status: "active",
    rounds: 1,
    maxRounds: 10,
    boot: "boot_1",
    createdAt: 1000,
    updatedAt: 1000,
    ...overrides,
  } as Goal.State
}

function makeDoc(overrides: Partial<MissionDocV3> = {}): MissionDocV3 {
  const base: MissionDocV3 = {
    version: 3,
    id: "msn_1",
    rootID: "msn_1",
    parentID: null,
    projectID: PROJECT_ID,
    projectCanonical: PROJECT_CANONICAL,
    title: "Test mission",
    objective: "Deliver safely",
    template: "custom",
    status: "running",
    sessionID: "ses_1",
    autoReport: true,
    nodes: [],
    schedules: [],
    runs: [{ id: "run_1", trigger: "manual", status: "running", startedAt: 1000 }],
    reports: [],
    revision: 2,
    createdAt: 1000,
    updatedAt: 1000,
  }
  return decodeMissionDoc(stripUndefined({ ...base, ...overrides }))
}

function makePending(overrides: Partial<NonNullable<MissionDocV3["pendingInstruction"]>> = {}) {
  return {
    sessionID: "ses_1",
    runID: "run_1",
    messageID: "msg_1",
    text: "Start the mission",
    ...overrides,
  }
}

function makeAutonomy(overrides: Partial<Autonomy> = {}): Autonomy {
  return { ...newPass(1000), ...overrides }
}

describe("D02 pure delivery & autonomy decisions", () => {
  it("classifies the 4 continuation modes (Goal seul, autonomie seule, coexistence, absence des deux)", () => {
    const goalOnly = makeDoc({ goal: { goalID: "goal_1", status: "active", restartResumes: 0, updatedAt: 1000 } })
    const autonomyOnly = makeDoc({ autonomy: makeAutonomy() })
    const coexistenceDoc = makeDoc({
      autonomy: makeAutonomy(),
      goal: { goalID: "goal_1", status: "active", restartResumes: 0, updatedAt: 1000 },
    })
    const coexistenceLive = makeDoc({ autonomy: makeAutonomy() })
    const neither = makeDoc()

    assert.equal(continuationMode(goalOnly, null), "goal")
    assert.equal(continuationMode(neither, makeGoal()), "goal")
    assert.equal(continuationMode(autonomyOnly, null), "autonomy")
    assert.equal(continuationMode(coexistenceDoc, null), "coexistence")
    assert.equal(continuationMode(coexistenceLive, makeGoal({ status: "active" })), "coexistence")
    assert.equal(continuationMode(coexistenceLive, makeGoal({ status: "paused" })), "coexistence")
    assert.equal(continuationMode(neither, null), "none")
    assert.equal(continuationMode(neither, makeGoal({ status: "complete" })), "none")
  })

  it("gates pass eligibility across all 4 modes and terminal / settled / shell states", () => {
    const terminals: MissionStatus[] = ["completed", "failed", "stopped"]
    for (const status of terminals) {
      const autoDoc = makeDoc({ status, autonomy: makeAutonomy() })
      const goalDoc = makeDoc({ status, goal: { goalID: "g", status: "active", restartResumes: 0, updatedAt: 1000 } })
      const bothDoc = makeDoc({ status, autonomy: makeAutonomy(), goal: { goalID: "g", status: "active", restartResumes: 0, updatedAt: 1000 } })
      const noneDoc = makeDoc({ status })
      for (const doc of [autoDoc, goalDoc, bothDoc, noneDoc]) {
        assert.equal(hasSettledWork(doc), true, `terminal ${status}`)
        assert.equal(hasActiveAutonomyPass(doc), false, `terminal ${status}`)
        assert.equal(canArmMissionGoal(doc), false, `terminal ${status}`)
      }
    }

    const settledRuns = makeDoc({
      status: "running",
      autonomy: makeAutonomy(),
      runs: [{ id: "run_1", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }],
    })
    assert.equal(hasSettledWork(settledRuns), true)
    assert.equal(hasActiveAutonomyPass(settledRuns), false)
    assert.equal(canArmMissionGoal({ ...settledRuns, autonomy: undefined }), false)

    const shellPass = makeDoc({
      status: "running",
      autonomy: makeAutonomy(),
      runs: [{ id: "run_sh", trigger: "schedule", status: "running", startedAt: 1000, shell: true }],
    })
    assert.equal(hasSettledWork(shellPass), true)
    assert.equal(hasActiveAutonomyPass(shellPass), false)
    assert.equal(canArmMissionGoal({ ...shellPass, autonomy: undefined }), false)

    const stopping = makeDoc({ status: "paused", pendingStopSessionIDs: ["ses_1"], autonomy: makeAutonomy() })
    assert.equal(hasSettledWork(stopping), true)
    assert.equal(hasActiveAutonomyPass(stopping), false)
    assert.equal(canArmMissionGoal({ ...stopping, autonomy: undefined }), false)

    // Paused Goal-native with active run CAN arm on resume; paused between passes CANNOT.
    const pausedRunningGoal = makeDoc({ status: "paused" })
    const pausedBetweenPasses = makeDoc({ status: "paused", runs: [{ id: "run_1", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }] })
    assert.equal(canArmMissionGoal(pausedRunningGoal), true)
    assert.equal(canArmMissionGoal(pausedBetweenPasses), false)
    assert.equal(canArmMissionGoal(makeDoc({ status: "idle", runs: [] })), false)
    assert.equal(canArmMissionGoal(makeDoc({ status: "draft", runs: [] })), false)

    // Migrated V2 Goal-native running Mission with empty runs remains eligible.
    const migratedV2 = makeDoc({ status: "running", runs: [] })
    assert.equal(hasSettledWork(migratedV2), false)
    assert.equal(canArmMissionGoal(migratedV2), true)

    // Autonomy or coexistence NEVER arms Goal.
    assert.equal(canArmMissionGoal(makeDoc({ autonomy: makeAutonomy() })), false)
    assert.equal(canArmMissionGoal(makeDoc({
      autonomy: makeAutonomy(),
      goal: { goalID: "g", status: "paused", restartResumes: 0, updatedAt: 1000 },
    })), false)
    assert.equal(isRestartResumable(makeDoc({
      autonomy: makeAutonomy(),
      goal: { goalID: "g", status: "paused", restartResumes: 0, updatedAt: 1000 },
    }), makeGoal({ status: "paused", reason: "Daemon restarted" })), false)
    assert.equal(isRestartResumable(makeDoc({
      status: "running",
      runs: [{ id: "run_1", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }],
      goal: { goalID: "g", status: "paused", restartResumes: 0, updatedAt: 1000 },
    }), makeGoal({ status: "paused", reason: "Daemon restarted" })), false)
  })

  it("decides opening redelivery purely across proof, mode, dispatch state, phases, and terminal passes", () => {
    const saved = makePending()
    const baseGoal = makeDoc({ pendingInstruction: saved })
    const baseAuto = makeDoc({ autonomy: makeAutonomy(), pendingInstruction: saved })
    const owner = deliveryOwner(baseGoal)

    assert.equal(classifyInstructionPass(undefined, saved, owner), "missing")
    assert.equal(classifyInstructionPass(baseGoal, saved, owner), "active")
    assert.equal(classifyInstructionPass({ ...baseGoal, pendingInstruction: undefined }, saved, owner), "already-confirmed")
    assert.equal(classifyInstructionPass({ ...baseGoal, status: "completed" }, saved, owner), "invalid")
    assert.equal(classifyInstructionPass({ ...baseGoal, status: "failed" }, saved, owner), "invalid")
    assert.equal(classifyInstructionPass({ ...baseGoal, status: "stopped" }, saved, owner), "invalid")
    assert.equal(classifyInstructionPass({ ...baseGoal, status: "paused" }, saved, owner), "invalid")
    assert.equal(classifyInstructionPass({ ...baseGoal, pendingStopSessionIDs: ["ses_1"] }, saved, owner), "invalid")
    assert.equal(classifyInstructionPass({ ...baseGoal, runs: [{ id: "run_1", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }] }, saved, owner), "invalid")
    assert.equal(classifyInstructionPass({ ...baseGoal, runs: [{ id: "run_1", trigger: "schedule", status: "running", startedAt: 1000, shell: true }] }, saved, owner), "invalid")
    assert.equal(classifyInstructionPass({ ...baseGoal, pendingInstruction: makePending({ messageID: "msg_other" }) }, saved, owner), "invalid")

    // Proved message -> confirm without redelivery; autonomy checks admission, Goal-only does not read autonomy.
    assert.deepEqual(
      decideInstructionDelivery({ doc: baseGoal, mode: "recover", message: { created: 1050 } }),
      { action: "confirm", message: { created: 1050 }, checkAdmission: false },
    )
    assert.deepEqual(
      decideInstructionDelivery({ doc: baseAuto, mode: "recover", message: { created: 1050 } }),
      { action: "confirm", message: { created: 1050 }, checkAdmission: true },
    )

    // Unavailable / aborted -> never dispatch.
    assert.deepEqual(decideInstructionDelivery({ doc: baseGoal, mode: "recover", message: "unavailable" }), { action: "unavailable" })
    assert.deepEqual(decideInstructionDelivery({ doc: baseAuto, mode: "recover", message: undefined, aborted: true }), { action: "unavailable" })

    // Unproved message -> dispatch only when no pending attempt, not confirm-only, and active working/goal pass.
    assert.deepEqual(decideInstructionDelivery({ doc: baseGoal, mode: "recover", message: undefined }), { action: "dispatch", driver: "goal" })
    assert.deepEqual(decideInstructionDelivery({ doc: baseAuto, mode: "release", message: undefined }), { action: "dispatch", driver: "autonomy" })
    assert.deepEqual(decideInstructionDelivery({ doc: baseAuto, mode: "confirm", message: undefined }), { action: "block" })
    assert.deepEqual(decideInstructionDelivery({ doc: baseGoal, mode: "confirm", message: undefined }), { action: "block" })

    // Existing dispatch record prevents duplicate send; distinguishes refused vs uncertain vs blocked.
    assert.deepEqual(decideInstructionDelivery({
      doc: baseAuto, mode: "recover", message: undefined, pending: { at: 1010, refused: true, monotonicAt: 5 },
    }), { action: "refused" })
    assert.deepEqual(decideInstructionDelivery({
      doc: baseAuto, mode: "recover", message: undefined, pending: { at: 1010, refused: true, monotonicAt: 5 }, readIdleObserved: 5,
    }), { action: "block" })
    assert.deepEqual(decideInstructionDelivery({
      doc: baseAuto, mode: "recover", message: undefined, pending: { at: 1010, refused: true, idle: true },
    }), { action: "block" })
    assert.deepEqual(decideInstructionDelivery({
      doc: baseAuto, mode: "recover", message: undefined, pending: { at: 1010 },
    }), { action: "block" })

    // Autonomous non-working phases: children blocks; finished/budget/quota/error/stalled/interrupted/blocked invalidate.
    assert.deepEqual(decideInstructionDelivery({
      doc: { ...baseAuto, autonomy: makeAutonomy({ phase: "children", waiting: ["msn_c"] }) },
      mode: "recover", message: undefined,
    }), { action: "block" })
    for (const phase of ["finished", "budget", "quota", "stalled", "error", "interrupted", "blocked"] as const) {
      assert.deepEqual(decideInstructionDelivery({
        doc: { ...baseAuto, autonomy: makeAutonomy({ phase }) },
        mode: "recover", message: undefined,
      }), { action: "invalidate" }, `phase ${phase}`)
    }

    // Terminal or settled runs invalidate even if pendingInstruction lingers.
    assert.deepEqual(decideInstructionDelivery({
      doc: { ...baseGoal, status: "completed" }, mode: "recover", message: undefined,
    }), { action: "invalidate" })
    assert.deepEqual(decideInstructionDelivery({
      doc: { ...baseAuto, runs: [{ id: "run_1", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }] },
      mode: "recover", message: undefined,
    }), { action: "invalidate" })
  })

  it("collects resume openings and decides resumeTree nodes without re-arming terminal or settled work", () => {
    const runningRootWithOpening = makeDoc({
      id: "msn_root", rootID: "msn_root", status: "running",
      autonomy: makeAutonomy(), pendingInstruction: makePending(),
    })
    const completedMiddleWithStaleOpening = makeDoc({
      id: "msn_mid", rootID: "msn_root", parentID: "msn_root", status: "completed",
      autonomy: makeAutonomy({ phase: "finished" }), pendingInstruction: makePending({ runID: "run_old" }),
      runs: [{ id: "run_old", trigger: "manual", status: "completed", startedAt: 900, endedAt: 950 }],
    })
    const pausedLeaf = makeDoc({
      id: "msn_leaf", rootID: "msn_root", parentID: "msn_mid", status: "paused",
      autonomy: makeAutonomy(), runs: [{ id: "run_leaf", trigger: "manual", status: "running", startedAt: 1000 }],
    })
    const pausedBetweenPasses = makeDoc({
      id: "msn_between", rootID: "msn_root", parentID: "msn_root", status: "paused",
      autonomy: makeAutonomy({ phase: "finished" }), pendingInstruction: makePending({ runID: "run_done" }),
      runs: [{ id: "run_done", trigger: "manual", status: "completed", startedAt: 900, endedAt: 950 }],
    })

    const openings = collectResumeOpenings([runningRootWithOpening, completedMiddleWithStaleOpening, pausedLeaf, pausedBetweenPasses])
    assert.equal(openings.has("msn_root"), true)
    assert.equal(openings.has("msn_mid"), false)
    assert.equal(openings.has("msn_between"), false)
    assert.equal(hasResumableAutonomousOpening(completedMiddleWithStaleOpening), false)
    assert.equal(hasResumableAutonomousOpening(pausedBetweenPasses), false)

    assert.deepEqual(decideResumeNode(runningRootWithOpening, {
      ancestorStopped: false, inOpenings: true, hasReplay: true, isRunningShell: false,
    }), { action: "confirm-running-opening" })
    assert.deepEqual(decideResumeNode(completedMiddleWithStaleOpening, {
      ancestorStopped: false, inOpenings: true, hasReplay: true, isRunningShell: false,
    }), { action: "skip" })
    assert.deepEqual(decideResumeNode(pausedBetweenPasses, {
      ancestorStopped: false, inOpenings: false, hasReplay: false, isRunningShell: false, lastOutcome: "completed",
    }), { action: "resume", nextStatus: "completed", waking: false, driver: "none" })
    assert.deepEqual(decideResumeNode(makeDoc({ status: "stopped" }), {
      ancestorStopped: false, inOpenings: false, hasReplay: false, isRunningShell: false,
    }), { action: "skip-stopped" })
    assert.deepEqual(decideResumeNode(pausedLeaf, {
      ancestorStopped: true, inOpenings: false, hasReplay: false, isRunningShell: false,
    }), { action: "skip-stopped" })
    assert.deepEqual(decideResumeNode(makeDoc({ status: "paused" }), {
      ancestorStopped: false, inOpenings: false, hasReplay: false, isRunningShell: false,
    }), { action: "resume", nextStatus: "running", waking: true, driver: "goal" })
    assert.deepEqual(decideResumeNode(pausedLeaf, {
      ancestorStopped: false, inOpenings: false, hasReplay: false, isRunningShell: false,
    }), { action: "resume", nextStatus: "running", waking: true, driver: "autonomy" })
    assert.deepEqual(decideResumeNode(makeDoc({
      status: "paused", runs: [{ id: "run_sh", trigger: "schedule", status: "running", startedAt: 1000, shell: true }],
    }), {
      ancestorStopped: false, inOpenings: false, hasReplay: false, isRunningShell: false,
    }), { action: "fail-orphaned-shell" })
    assert.deepEqual(decideResumeNode(makeDoc({
      status: "paused", runs: [{ id: "run_sh", trigger: "schedule", status: "running", startedAt: 1000, shell: true }],
    }), {
      ancestorStopped: false, inOpenings: false, hasReplay: false, isRunningShell: true,
    }), { action: "resume", nextStatus: "running", waking: false, driver: "none" })

    const rootPaused = makeDoc({ id: "msn_r", rootID: "msn_r", status: "paused" })
    const branchPaused = makeDoc({ id: "msn_a", rootID: "msn_r", parentID: "msn_r", status: "paused" })
    const branchStopped = makeDoc({ id: "msn_b", rootID: "msn_r", parentID: "msn_r", status: "stopped" })
    const childUnderStopped = makeDoc({ id: "msn_cb", rootID: "msn_r", parentID: "msn_b", status: "running" })
    const guards = initResumeGuards([rootPaused, branchPaused, branchStopped, childUnderStopped], new Set())
    guards.blocked.delete(rootPaused.id)
    const held = heldResumeNodes([rootPaused, branchPaused, branchStopped, childUnderStopped], guards.stopped, guards.blocked)
    assert.equal(held.has(rootPaused.id), false)
    assert.equal(held.has(branchPaused.id), true)
    assert.equal(held.has(branchStopped.id), true)
    assert.equal(held.has(childUnderStopped.id), true)
  })

  it("decides autonomy idle, wake outcome, and reconcile purely across all modes and terminal states", () => {
    const goalDoc = makeDoc({ goal: { goalID: "g", status: "active", restartResumes: 0, updatedAt: 1000 } })
    const noneDoc = makeDoc()
    const completedAuto = makeDoc({ status: "completed", autonomy: makeAutonomy({ phase: "working" }) })
    const settledAuto = makeDoc({
      status: "running", autonomy: makeAutonomy({ phase: "working" }),
      runs: [{ id: "run_1", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }],
    })

    // Goal-only, neither, terminal, and settled runs NEVER trigger suspend or advance (even on unavailable=true!).
    for (const doc of [goalDoc, noneDoc, completedAuto, settledAuto]) {
      assert.deepEqual(decideAutonomyIdle({ doc, background: false, unavailable: true, hasQuotaTimer: false, now: 2000 }), { action: "noop" })
      assert.deepEqual(decideAutonomyIdle({ doc, background: false, unavailable: false, hasQuotaTimer: false, now: 2000 }), { action: "noop" })
      assert.deepEqual(decideAutonomyReconcilePre(doc, 500), { action: "noop" })
      assert.deepEqual(decideAutonomyReconcileActivity({
        doc, activity: { busy: false, idleAt: 2000 }, start: 1000, boot: 500, aborted: false, deferred: false,
      }), { action: "noop" })
    }

    // Active autonomy idle transitions.
    const working = makeDoc({ autonomy: makeAutonomy({ phase: "working" }) })
    assert.deepEqual(decideAutonomyIdle({ doc: working, background: false, unavailable: true, hasQuotaTimer: false, now: 2000 }), { action: "suspend-blocked" })
    assert.deepEqual(decideAutonomyIdle({ doc: working, background: true, unavailable: false, hasQuotaTimer: false, now: 2000 }), { action: "record-background" })
    assert.deepEqual(decideAutonomyIdle({ doc: working, background: false, unavailable: false, hasQuotaTimer: false, now: 2000 }), { action: "advance", clearBackground: false })

    const waitingText = makeDoc({ autonomy: makeAutonomy({ since: 0, turns: 0, pendingPrompt: "Go", backgroundAt: 1200 }) })
    assert.deepEqual(decideAutonomyIdle({ doc: waitingText, background: false, unavailable: false, hasQuotaTimer: false, now: 2000 }), {
      action: "deliver-pending-text", text: "Go", clearBackground: true,
    })

    const quotaWaiting = makeDoc({ autonomy: makeAutonomy({ phase: "quota", retryAt: 5000 }) })
    assert.deepEqual(decideAutonomyIdle({ doc: quotaWaiting, background: false, unavailable: false, hasQuotaTimer: false, now: 2000 }), { action: "noop" })
    assert.deepEqual(decideAutonomyIdle({ doc: quotaWaiting, background: false, unavailable: false, hasQuotaTimer: true, now: 6000 }), { action: "noop" })
    assert.deepEqual(decideAutonomyIdle({ doc: quotaWaiting, background: false, unavailable: false, hasQuotaTimer: false, now: 6000 }), { action: "advance", clearBackground: false })

    // Wake outcomes: manual-goal (coexistence) blocks without sending; stalled settles; quota unavailable retries.
    assert.deepEqual(decideAutonomyWakeOutcome({
      aborted: false, interrupted: false, deferred: false, admission: "manual-goal", renewedWork: undefined, phase: "working", stalled: false,
    }), { action: "suspend-blocked" })
    assert.deepEqual(decideAutonomyWakeOutcome({
      aborted: false, interrupted: false, deferred: false, admission: "ready", renewedWork: undefined, phase: "working", stalled: true,
    }), { action: "fail-or-suspend", phase: "stalled" })
    assert.deepEqual(decideAutonomyWakeOutcome({
      aborted: false, interrupted: false, deferred: false, admission: "unavailable", renewedWork: undefined, phase: "quota", stalled: false,
    }), { action: "quota-unavailable" })
    assert.deepEqual(decideAutonomyWakeOutcome({
      aborted: false, interrupted: false, deferred: false, admission: "ready", renewedWork: 1500, phase: "working", stalled: false,
    }), { action: "record-renewed-background", at: 1500 })
    assert.deepEqual(decideAutonomyWakeOutcome({
      aborted: false, interrupted: false, deferred: false, admission: "ready", renewedWork: undefined, phase: "working", stalled: false,
    }), { action: "send-synthetic" })

    // Reconcile pre & activity decisions.
    assert.deepEqual(decideAutonomyReconcilePre(quotaWaiting, 500), { action: "schedule-quota", clearPendingInstruction: false })
    assert.deepEqual(decideAutonomyReconcilePre({ ...working, autonomy: makeAutonomy({ backgroundAt: 600 }) }, 500), { action: "noop" })
    assert.deepEqual(decideAutonomyReconcilePre(working, 500), { action: "probe-activity" })
    assert.deepEqual(decideAutonomyReconcileActivity({
      doc: working, activity: { busy: true, busyAt: 1200 }, observation: { busyAt: 1200, hook: true }, start: 1000, boot: 500, aborted: false, deferred: false,
    }), { action: "idle-shared", busyAt: 1200 })
    assert.deepEqual(decideAutonomyReconcileActivity({
      doc: working, activity: { busy: true, busyAt: 1200 }, start: 1000, boot: 500, aborted: false, deferred: false,
    }), { action: "watch-busy", busyAt: 1200, checkChildren: false })
    assert.deepEqual(decideAutonomyReconcileActivity({
      doc: working, activity: { busy: false, busyAt: 1000, idleAt: 999 }, start: 1000, boot: 500, aborted: false, deferred: false,
    }), { action: "noop" })
    assert.deepEqual(decideAutonomyReconcileActivity({
      doc: working, activity: { busy: false, busyAt: 1000, idleAt: 1500 }, start: 1000, boot: 500, aborted: false, deferred: false,
    }), { action: "settle-activity" })
  })
})

describe("D02 runtime & adapter boundaries (no absent autonomy reads, no late relaunch)", () => {
  it("never reads absent autonomy across bridge and MissionAutonomy entry points (Goal seul & absence des deux)", async () => {
    const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true })
    try {
      const store = harnessStore(h, { projectID: PROJECT_ID, projectCanonical: PROJECT_CANONICAL })
      const native = new MissionNativeBridge(h.ctx, store, () => 2000)
      const autonomy = new MissionAutonomy(
        h.ctx, store, native, () => 2000, () => {},
        { tree: async () => {}, budget: async () => {} },
        async () => {}, () => {},
      )

      for (const mode of ["goal", "none"] as const) {
        const id = `msn_${mode}`
        const sid = `ses_${mode}`
        h.sessions.set(sid, { id: sid, title: id, projectID: PROJECT_ID, location: { directory: PROJECT_CANONICAL } })
        const doc = makeDoc({
          id, rootID: id, sessionID: sid,
          pendingInstruction: makePending({
            sessionID: sid, messageID: `msg_${mode}`,
            ...(mode === "goal" ? { goalID: "goal_1" } : {}),
          }),
          ...(mode === "goal" ? { goal: { goalID: "goal_1", status: "active", issued: true, restartResumes: 0, updatedAt: 1000 } } : {}),
        })
        const key = missionDocKey(PROJECT_TOKEN, id)
        h.storageData.set(key, stripUndefined(doc) as Schema.Json)
        if (mode === "goal") h.goals.set(sid, makeGoal())

        assert.equal(native.interrupted(doc), false)
        assert.equal(native.openingStart(doc), 0)
        assert.equal(native.terminalOutcome(doc, { idleAt: 3000, busyAt: 1500, outcome: "failed" }), undefined)
        assert.equal(await native.autonomousAdmission(doc), "blocked")
        assert.equal(await native.resumeAutonomous(doc), false)
        assert.equal(await autonomy.idle(doc, false, true), undefined)
        assert.equal(await autonomy.idle(doc, false, false), undefined)
        assert.equal(await autonomy.reconcile(doc), undefined)
        assert.equal(await autonomy.reportWait(doc), doc)
        assert.equal(await autonomy.recordOpeningBackground(doc, true), doc)

        const promptsBefore = h.prompts.length
        await native.restoreInstruction(doc, undefined, () => {}, async () => {}, "recover", "retry")
        if (mode === "goal") {
          assert.equal(h.prompts.length, promptsBefore + 1)
          assert.equal(decodeMissionDoc(h.storageData.get(key)).pendingInstruction, undefined)
          const second = await native.restoreInstruction(doc, undefined, () => {}, async () => {}, "recover", "retry")
          assert.equal(second?.confirmed, true)
          assert.equal(h.prompts.length, promptsBefore + 1)
        } else {
          // Absence des deux: no autonomy and no active native Goal -> never dispatches prompt.
          assert.equal(h.prompts.length, promptsBefore)
          assert.deepEqual(decodeMissionDoc(h.storageData.get(key)).pendingInstruction, doc.pendingInstruction)
        }
      }
    } finally {
      await h.dispose()
    }
  })

  it("enforces coexistence (Goal + autonomie): manual Goal blocks resume, restore, and idle without mutating the Goal", async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
    try {
      const created = await h.callRpc("create", { title: "Coexist", objective: "Run", start: true })
      const sid = created.sessionID as string
      await h.callRpc("control", { missionID: created.id, action: "pause", expectedRevision: created.revision })
      const key = missionDocKey(PROJECT_TOKEN, created.id)
      const paused = decodeMissionDoc(h.storageData.get(key))

      // Install an active independent native Goal on the same session.
      const manualGoal = makeGoal({ id: "goal_manual", objective: "User manual goal" })
      h.goals.set(sid, manualGoal)
      const commandsBefore = h.commands.length
      const promptsBefore = h.prompts.length

      await assert.rejects(
        () => h.callRpc("control", { missionID: paused.id, action: "resume", expectedRevision: paused.revision }),
        /could not resume/,
      )
      const after = decodeMissionDoc(h.storageData.get(key))
      assert.equal(after.status, "paused")
      assert.deepEqual(h.goals.get(sid), manualGoal)
      assert.equal(h.commands.length, commandsBefore)
      assert.equal(h.prompts.length, promptsBefore)

      // Direct bridge check: armGoal and observeActivation never touch an autonomous Mission.
      const store = harnessStore(h, { projectID: PROJECT_ID, projectCanonical: PROJECT_CANONICAL })
      const native = new MissionNativeBridge(h.ctx, store, () => 2000)
      const autonomy = new MissionAutonomy(
        h.ctx, store, native, () => 2000, () => {},
        { tree: async () => {}, budget: async () => {} },
        async () => {}, () => {},
      )
      const armed = await native.armGoal(after, manualGoal)
      assert.equal(armed.armed, false)
      assert.equal(armed.changed, false)
      const observed = await native.observeActivation(after, manualGoal)
      assert.equal(observed.changed, false)

      // Coexistence on restoreInstruction: active manual Goal blocks without sending or clearing the Goal.
      const runningWithPending = makeDoc({
        id: after.id, rootID: after.rootID, sessionID: sid, status: "running",
        autonomy: makeAutonomy(),
        pendingInstruction: makePending({ sessionID: sid, runID: "run_1", messageID: "msg_coexist" }),
        revision: after.revision + 1,
      })
      h.storageData.set(key, stripUndefined(runningWithPending) as Schema.Json)
      const restored = await native.restoreInstruction(runningWithPending, undefined, () => {}, async () => {}, "recover", "retry")
      assert.ok(restored?.blocked)
      assert.deepEqual(h.goals.get(sid), manualGoal)
      assert.equal(h.prompts.length, promptsBefore)

      // Coexistence on autonomy.idle -> wake: active manual Goal suspends as blocked without sending synthetic or touching Goal.
      const runningNoPending = makeDoc({
        id: after.id, rootID: after.rootID, sessionID: sid, status: "running",
        autonomy: makeAutonomy(),
        revision: runningWithPending.revision + 1,
      })
      h.storageData.set(key, stripUndefined(runningNoPending) as Schema.Json)
      await autonomy.idle(runningNoPending)
      const suspended = decodeMissionDoc(h.storageData.get(key))
      assert.equal(suspended.status, "paused")
      assert.equal(suspended.autonomy?.phase, "blocked")
      assert.deepEqual(h.goals.get(sid), manualGoal)
      assert.equal(h.commands.length, commandsBefore)
      assert.equal(h.prompts.length, promptsBefore)
    } finally {
      await h.dispose()
    }
  })

  it("prevents late relaunch or re-arming on terminal, settled, and between-passes Missions", async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
    try {
      const store = harnessStore(h, { projectID: PROJECT_ID, projectCanonical: PROJECT_CANONICAL })
      const native = new MissionNativeBridge(h.ctx, store, () => 2000)
      const autonomy = new MissionAutonomy(
        h.ctx, store, native, () => 2000, () => {},
        { tree: async () => {}, budget: async () => {} },
        async () => {}, () => {},
      )

      // 1. Terminal autonomous Mission with stale pendingInstruction & working phase:
      //    idle(unavailable=true), reconcile, and resume NEVER re-pause, wake, or dispatch.
      const sidTerm = "ses_term"
      h.sessions.set(sidTerm, { id: sidTerm, title: "Term", projectID: PROJECT_ID, location: { directory: PROJECT_CANONICAL } })
      const termDoc = makeDoc({
        id: "msn_term", rootID: "msn_term", sessionID: sidTerm, status: "completed",
        autonomy: makeAutonomy({ phase: "working" }),
        pendingInstruction: makePending({ sessionID: sidTerm, runID: "run_done", messageID: "msg_done" }),
        runs: [{ id: "run_done", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }],
      })
      const termKey = missionDocKey(PROJECT_TOKEN, termDoc.id)
      h.storageData.set(termKey, stripUndefined(termDoc) as Schema.Json)

      await autonomy.idle(termDoc, false, true)
      await autonomy.reconcile(termDoc)
      await h.callRpc("control", { missionID: termDoc.id, action: "resume", expectedRevision: termDoc.revision })
      assert.equal(decodeMissionDoc(h.storageData.get(termKey)).status, "completed")
      assert.equal(h.prompts.length, 0)
      assert.equal(h.commands.length, 0)

      // 2. Paused Mission between passes (runs already completed, no enabled schedules) with stale pendingInstruction:
      //    resume transitions to "completed" with 0 prompts and 0 /goal commands.
      const sidDone = "ses_done"
      h.sessions.set(sidDone, { id: sidDone, title: "Done", projectID: PROJECT_ID, location: { directory: PROJECT_CANONICAL } })
      const pausedDone = makeDoc({
        id: "msn_paused_done", rootID: "msn_paused_done", sessionID: sidDone, status: "paused",
        autonomy: makeAutonomy({ phase: "finished" }),
        pendingInstruction: makePending({ sessionID: sidDone, runID: "run_done", messageID: "msg_stale" }),
        runs: [{ id: "run_done", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }],
      })
      const doneKey = missionDocKey(PROJECT_TOKEN, pausedDone.id)
      h.storageData.set(doneKey, stripUndefined(pausedDone) as Schema.Json)
      await h.callRpc("control", { missionID: pausedDone.id, action: "resume", expectedRevision: pausedDone.revision })
      assert.equal(decodeMissionDoc(h.storageData.get(doneKey)).status, "completed")
      assert.equal(h.prompts.length, 0)
      assert.equal(h.commands.length, 0)

      // 3. Goal-native armGoal never arms on terminal, settled, or paused-between-passes Missions.
      const goalTerm = makeDoc({ id: "msn_g_term", rootID: "msn_g_term", sessionID: sidTerm, status: "failed" })
      const goalSettled = makeDoc({
        id: "msn_g_settled", rootID: "msn_g_settled", sessionID: sidTerm, status: "running",
        runs: [{ id: "run_1", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }],
      })
      const goalPausedBetween = makeDoc({
        id: "msn_g_between", rootID: "msn_g_between", sessionID: sidTerm, status: "paused",
        runs: [{ id: "run_1", trigger: "manual", status: "completed", startedAt: 1000, endedAt: 1100 }],
      })
      for (const doc of [goalTerm, goalSettled, goalPausedBetween]) {
        const res = await native.armGoal(doc, null)
        assert.equal(res.armed, false)
        assert.equal(res.changed, false)
      }
      assert.equal(h.commands.length, 0)
    } finally {
      await h.dispose()
    }
  })

  it("resumeTree rollback never overwrites a Mission that settled to completed during resumeAutonomous", async () => {
    let settleDuringGoalRead: (() => void) | undefined
    let failResumePrompt = false
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      beforeGoalRead: async () => {
        settleDuringGoalRead?.()
        settleDuringGoalRead = undefined
      },
      failPrompt: () => failResumePrompt,
    })
    try {
      const created = await h.callRpc("create", { title: "Race", objective: "Settle during resume", start: true })
      await h.callRpc("control", { missionID: created.id, action: "pause", expectedRevision: created.revision })
      const key = missionDocKey(PROJECT_TOKEN, created.id)
      const paused = decodeMissionDoc(h.storageData.get(key))
      assert.equal(paused.status, "paused")

      failResumePrompt = true
      settleDuringGoalRead = () => {
        const live = decodeMissionDoc(h.storageData.get(key))
        const settled = {
          ...live,
          status: "completed" as const,
          autonomy: { ...live.autonomy!, phase: "finished" as const },
          runs: live.runs.map(r => r.status === "running" ? { ...r, status: "completed" as const, endedAt: 2500 } : r),
          revision: live.revision + 1,
          updatedAt: 2500,
        }
        h.storageData.set(key, stripUndefined(settled) as Schema.Json)
      }

      // resumeAutonomous fails (failResumePrompt=true), but rollback must NOT overwrite the already-completed Mission.
      await h.callRpc("control", { missionID: paused.id, action: "resume", expectedRevision: paused.revision })
      const finalDoc = decodeMissionDoc(h.storageData.get(key))
      assert.equal(finalDoc.status, "completed")
      assert.equal(finalDoc.autonomy?.phase, "finished")
    } finally {
      await h.dispose()
    }
  })
})
