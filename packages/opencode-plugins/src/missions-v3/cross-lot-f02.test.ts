import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { Automation } from "@opencode/schema/automation"
import type { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { DateTime, Effect, type Schema } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import {
  activeRun, missionDocKey, projectTokenFor,
  type MissionDocV3, type MissionScheduleV3,
} from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, tickArgs, type MockHarness } from "./test-harness"

const waitReport = { outcome: "progress", summary: "Waiting on children", waitForChildren: true }
const doneReport = { outcome: "completed", summary: "Child done" }

function makeClock(start = 1_760_000_000_000) {
  let t = start
  return {
    now: () => (t += 100),
    advance: (ms: number) => { t += ms },
    peek: () => t,
  }
}

function barrier() {
  let release!: () => void
  const wait = new Promise<void>(resolve => { release = resolve })
  return { wait, release }
}

async function flushMicrotasks(turns = 8) {
  for (let i = 0; i < turns; i++) await setImmediate()
}

function storedDoc(h: MockHarness, doc: Pick<MissionDocV3, "id" | "projectID" | "projectCanonical">): MissionDocV3 {
  const key = missionDocKey(projectTokenFor(doc.projectID, doc.projectCanonical), doc.id)
  return h.storageData.get(key) as unknown as MissionDocV3
}

function writeStoredDoc(h: MockHarness, doc: MissionDocV3): void {
  const key = missionDocKey(projectTokenFor(doc.projectID, doc.projectCanonical), doc.id)
  h.storageData.set(key, JSON.parse(JSON.stringify(doc)) as Schema.Json)
}

function storeFor(h: MockHarness, doc: Pick<MissionDocV3, "projectID" | "projectCanonical">, now: () => number) {
  const kv = h.ctx.storage
  return new MissionStoreV3({
    get: key => Effect.runPromise(kv.get(key)),
    set: (key, value) => Effect.runPromise(kv.set(key, value)),
    remove: key => Effect.runPromise(kv.remove(key)),
    scan: input => Effect.runPromise(kv.scan(input)),
  }, doc.projectID, doc.projectCanonical, now)
}

const readDoc = async (h: MockHarness, missionID: string): Promise<MissionDocV3> =>
  (await h.callRpc("document", { missionID })).mission

const readTree = async (h: MockHarness, missionID: string): Promise<{ mission?: MissionDocV3; tree: MissionDocV3[] }> =>
  await h.callRpc("get", { missionID })

const goalResumes = (h: MockHarness, sid: string) =>
  h.commands.filter(c => c.sessionID === sid && c.name === "goal" && c.text === "resume").length

const everyRule = (id: string, every: string, name = id): MissionScheduleV3 => ({
  id,
  name,
  kind: "mission",
  enabled: true,
  trigger: { type: "every", every },
})

const onceWatchRule = (id: string, at: string, ref = "refs/heads/main"): MissionScheduleV3 => ({
  id,
  name: id,
  kind: "prompt",
  prompt: "Run scheduled check",
  enabled: true,
  trigger: { type: "at", at },
  conditions: [{ kind: "branch-commits", ref }],
})

describe("missions-v3 cross-lot F02 integration (D02-D05)", () => {
  // -------------------------------------------------------------------------
  // 1. Partial success then resume (D02 resumeTree + D05 saveScheduleEdit)
  // -------------------------------------------------------------------------

  it("resumeTree partial success preserves resumed parent/sibling, resumes only missing child on retry with zero duplicates", async () => {
    const clock = makeClock()
    let failChild2Inventory = false
    let child2SessionID: string | undefined
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: clock.now,
    })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", {
        title: "Parent",
        objective: "Coordinate tree",
        schedules: [everyRule("sch_p", "30 minutes", "Parent cadence")],
        start: true,
      })
      const child1: MissionDocV3 = await h.callRpc("create", {
        parentID: parent.id,
        title: "Child 1",
        objective: "Work 1",
      })
      const child2: MissionDocV3 = await h.callRpc("create", {
        parentID: parent.id,
        title: "Child 2",
        objective: "Work 2",
        schedules: [everyRule("sch_c2", "15 minutes", "Child 2 cadence")],
        start: true,
      })
      child2SessionID = child2.sessionID

      await h.callRpc("control", { missionID: parent.id, action: "pause" })
      assert.equal((await readDoc(h, parent.id)).status, "paused")
      assert.equal((await readDoc(h, child1.id)).status, "paused")
      assert.equal((await readDoc(h, child2.id)).status, "paused")
      assert.equal(h.automations.size, 0)

      // Inject a transient inventory failure only for child2 during the first resume attempt.
      const originalList = h.ctx.experimental.automation.list
      ;(h.ctx.experimental.automation as any).list = (input: { sessionID: string }) =>
        failChild2Inventory && input.sessionID === child2SessionID
          ? Effect.fail(new Error("transient automation list outage"))
          : originalList(input as any)

      const promptsBefore = h.prompts.length
      failChild2Inventory = true
      await assert.rejects(
        () => h.callRpc("control", { missionID: parent.id, action: "resume" }),
        /Could not verify native schedules/i,
      )

      // Partial success persisted: parent & child1 are running with parent schedule restored; child2 remains paused.
      const midParent = await readDoc(h, parent.id)
      const midChild1 = await readDoc(h, child1.id)
      const midChild2 = await readDoc(h, child2.id)
      assert.equal(midParent.status, "running")
      assert.equal(midChild1.status, "running")
      assert.equal(midChild2.status, "paused")
      assert.ok(midParent.schedules[0]?.automationID)
      assert.equal(h.automations.size, 1)
      const promptsAfterFirst = h.prompts.length
      assert.equal(promptsAfterFirst - promptsBefore, 2, "only parent and child1 should be resumed on attempt 1")

      // Retry resume: parent and child1 must NOT be prompted or registered again; only child2 resumes.
      failChild2Inventory = false
      await h.callRpc("control", { missionID: parent.id, action: "resume" })

      const finalTree = await readTree(h, parent.id)
      assert.deepEqual(
        finalTree.tree.map(doc => [doc.id, doc.status]).sort(),
        [[parent.id, "running"], [child1.id, "running"], [child2.id, "running"]].sort(),
      )
      assert.equal(h.prompts.length - promptsAfterFirst, 1, "retry must resume only the still-paused child2")
      assert.equal(h.automations.size, 2, "exact 1 automation per enabled schedule, no duplicates")
      const finalChild2 = await readDoc(h, child2.id)
      assert.ok(finalChild2.schedules[0]?.automationID)
      assert.equal(h.automations.has(finalChild2.schedules[0]!.automationID!), true)
    } finally {
      await h.dispose()
    }
  })

  it("resumeTree partial failure still releases already-unblocked sibling waiting on a completed grandchild", async () => {
    const clock = makeClock()
    const parentMsgID = "msg_f02_parent_opening"
    let failChild2Inventory = false
    let child2SessionID: string | undefined
    const h = await createMockPluginHarness({
      autonomous: false,
      skipStartupReconcile: true,
      now: clock.now,
      deliveredMessageID: parentMsgID,
    })
    try {
      // Build an autonomous root with an unconfirmed opening, a Goal-native child1 waiting on a completed grandchild,
      // and a paused sibling child2 that fails inventory on attempt 1.
      const parent: MissionDocV3 = await h.callRpc("create", {
        title: "Root",
        objective: "Autonomous root",
        start: true,
      })
      const child1: MissionDocV3 = await h.callRpc("create", {
        parentID: parent.id,
        title: "Goal Child 1",
        objective: "Wait for grandchild",
      })
      const grandchild: MissionDocV3 = await h.callRpc("create", {
        parentID: child1.id,
        title: "Grandchild",
        objective: "Finish work",
      })
      const child2: MissionDocV3 = await h.callRpc("create", {
        parentID: parent.id,
        title: "Paused Sibling 2",
        objective: "Scheduled sibling",
        schedules: [everyRule("sch_sib2", "20 minutes")],
      })
      child2SessionID = child2.sessionID

      // Pause child2 independently and put child1 into childWait on grandchild.
      await h.callRpc("control", { missionID: child2.id, action: "pause" })
      assert.equal((await h.callTool("mission_report", waitReport, child1.sessionID!)).waitingForChildren, true)
      assert.equal(h.goals.get(child1.sessionID!)?.status, "paused")

      // Mark root as autonomous with an unconfirmed pendingInstruction (simulating an opening awaiting confirmation).
      const rootDoc = storedDoc(h, parent)
      const rootRun = activeRun(rootDoc)!
      writeStoredDoc(h, {
        ...rootDoc,
        goal: undefined,
        autonomy: { phase: "working", turns: 0, stalls: 0, attempts: 0, tokens: 0, cost: 0, since: rootRun.startedAt },
        pendingInstruction: {
          sessionID: rootDoc.sessionID!,
          runID: rootRun.id,
          messageID: parentMsgID,
          text: "Root opening",
        },
      })
      h.goals.set(rootDoc.sessionID!, null)

      // Grandchild completes while root's opening is still unconfirmed: child1 cannot wake yet (MissionAncestorConflict).
      await h.callTool("mission_report", doneReport, grandchild.sessionID!)
      await flushMicrotasks()
      assert.equal(goalResumes(h, child1.sessionID!), 0, "child1 must not wake before root opening confirms")
      assert.ok((await readDoc(h, child1.id)).goal?.childWait)
      assert.equal((await readDoc(h, child1.id)).goal?.childResult, grandchild.id)

      // Make child2 fail automation.list during resumeTree(parent).
      const originalList = h.ctx.experimental.automation.list
      ;(h.ctx.experimental.automation as any).list = (input: { sessionID: string }) =>
        failChild2Inventory && input.sessionID === child2SessionID
          ? Effect.fail(new Error("transient list outage for child2"))
          : originalList(input as any)

      failChild2Inventory = true
      await assert.rejects(
        () => h.callRpc("control", { missionID: parent.id, action: "resume" }),
        /Could not verify native schedules/i,
      )
      await flushMicrotasks(12)

      // Root's opening IS confirmed and persisted; child1's ancestry is already released, so child1 wakes even though child2 failed!
      const afterRoot = await readDoc(h, parent.id)
      const afterChild1 = await readDoc(h, child1.id)
      const afterChild2 = await readDoc(h, child2.id)
      assert.equal(afterRoot.pendingInstruction, undefined)
      assert.equal(afterChild2.status, "paused")
      assert.equal(afterChild1.goal?.childWait, undefined)
      assert.equal(h.goals.get(child1.sessionID!)?.status, "active")
      assert.equal(goalResumes(h, child1.sessionID!), 1)

      // Stopping child2 directly (without ever re-resuming root) leaves the tree completely coherent.
      failChild2Inventory = false
      await h.callRpc("control", { missionID: child2.id, action: "stop" })
      assert.equal((await readDoc(h, child2.id)).status, "stopped")
      assert.equal(goalResumes(h, child1.sessionID!), 1)
    } finally {
      await h.dispose()
    }
  })

  it("saveScheduleEdit partial withdrawal failure rolls back staged rules, compensates withdrawn rule, and converges cleanly on retry", async () => {
    const clock = makeClock()
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: clock.now,
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        title: "Dual schedule",
        objective: "Test schedule partial rollback",
        schedules: [
          everyRule("sch_1", "15 minutes", "Rule 1"),
          everyRule("sch_2", "30 minutes", "Rule 2"),
        ],
      })
      const oldId1 = m.schedules.find(s => s.id === "sch_1")!.automationID!
      const oldId2 = m.schedules.find(s => s.id === "sch_2")!.automationID!
      assert.equal(h.automations.size, 2)

      // Intercept automation.delete so deleting oldId2 fails (after oldId1 is already withdrawn).
      let failDeleteId: string | undefined = oldId2
      const originalDelete = h.ctx.experimental.automation.delete
      ;(h.ctx.experimental.automation as any).delete = (input: { automationID: string }) =>
        failDeleteId && input.automationID === failDeleteId
          ? Effect.fail(new Error("native delete refused for oldId2"))
          : originalDelete(input as any)

      const updatedSchedules = [
        everyRule("sch_1", "10 minutes", "Rule 1 v2"),
        everyRule("sch_2", "45 minutes", "Rule 2 v2"),
      ]
      await assert.rejects(
        () => h.callRpc("update", { missionID: m.id, schedules: updatedSchedules }),
        /Could not remove schedule sch_2/i,
      )

      // After rollback: staged new rules are removed, sch_1 is compensated with a fresh automation,
      // sch_2 keeps oldId2 intact, and native inventory has exactly 2 active automations (zero duplicates).
      const afterRollback = await readDoc(h, m.id)
      const rb1 = afterRollback.schedules.find(s => s.id === "sch_1")!
      const rb2 = afterRollback.schedules.find(s => s.id === "sch_2")!
      assert.deepEqual(rb1.trigger, { type: "every", every: "15 minutes" })
      assert.deepEqual(rb2.trigger, { type: "every", every: "30 minutes" })
      assert.ok(rb1.automationID && rb1.automationID !== oldId1, "withdrawn rule sch_1 must receive a fresh automation ID")
      assert.equal(rb2.automationID, oldId2, "surviving rule sch_2 must keep its intact automation ID")
      assert.equal(h.automations.size, 2)
      assert.ok(h.automations.has(rb1.automationID!))
      assert.ok(h.automations.has(oldId2))

      // Retry the same edit once native delete succeeds: converges cleanly to the 2 updated automations.
      failDeleteId = undefined
      const committed: MissionDocV3 = await h.callRpc("update", { missionID: m.id, schedules: updatedSchedules })
      const final1 = committed.schedules.find(s => s.id === "sch_1")!
      const final2 = committed.schedules.find(s => s.id === "sch_2")!
      assert.deepEqual(final1.trigger, { type: "every", every: "10 minutes" })
      assert.deepEqual(final2.trigger, { type: "every", every: "45 minutes" })
      assert.equal(h.automations.size, 2)
      assert.ok(final1.automationID && h.automations.has(final1.automationID))
      assert.ok(final2.automationID && h.automations.has(final2.automationID))
    } finally {
      await h.dispose()
    }
  })

  // -------------------------------------------------------------------------
  // 2. Interruption during verification (unload, concurrent pause, unavailable)
  // -------------------------------------------------------------------------

  it("D03/D04 unload during opening verification hands off to surviving peer without duplicate prompt and wakes waiting child", async () => {
    const clock = makeClock()
    const openingMsgID = "msg_f02_handoff_opening"
    const contextEntered = barrier()
    const contextGate = barrier()
    const storageData = new Map<string, Schema.Json>()
    const sessions = new Map<string, any>()
    const goals = new Map<string, Goal.State | null>()

    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: clock.now,
      storageData,
      sessions,
      goals,
      deliveredMessageID: openingMsgID,
    })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", { title: "Root", objective: "Coordinate", start: true })
      const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Child", objective: "Finish" })
      const rootDoc = storedDoc(h, parent)
      const rootRun = activeRun(rootDoc)!
      const rootAutonomy = rootDoc.autonomy
      assert.ok(rootAutonomy)
      // Put parent in unconfirmed opening + waiting on child, then complete child first.
      writeStoredDoc(h, {
        ...rootDoc,
        autonomy: { ...rootAutonomy, phase: "children", waiting: [child.id], turns: 0, since: rootRun.startedAt },
        pendingInstruction: {
          sessionID: rootDoc.sessionID!,
          runID: rootRun.id,
          messageID: openingMsgID,
          text: "Initial opening",
        },
      })
      await h.callTool("mission_report", doneReport, child.sessionID!)
      await flushMicrotasks()
      const promptsBefore = h.prompts.length

      // Create two competing plugin copies (Location A and Location B) sharing storage & sessions.
      const abortA = new AbortController()
      const abortB = new AbortController()
      let gatedOnce = false
      const ctxA = {
        ...h.ctx,
        session: {
          ...h.ctx.session,
          context: () => Effect.promise(async () => {
            if (!gatedOnce) {
              gatedOnce = true
              contextEntered.release()
              await contextGate.wait
            }
            return [{ type: "user", id: openingMsgID, time: { created: DateTime.makeUnsafe(rootRun.startedAt + 10) } }]
          }),
        },
      }
      const ctxB = {
        ...h.ctx,
        session: {
          ...h.ctx.session,
          context: () => Effect.succeed([
            { type: "user", id: openingMsgID, time: { created: DateTime.makeUnsafe(rootRun.startedAt + 10) } },
          ]),
        },
      }
      const storeA = storeFor(h, parent, clock.now)
      const storeB = storeFor(h, parent, clock.now)
      const rtA = new MissionRuntimeV3(ctxA as any, storeA, { driver: "mission", now: clock.now, signal: abortA.signal, reconcileRetryDelayMs: 1 })
      const rtB = new MissionRuntimeV3(ctxB as any, storeB, { driver: "mission", now: clock.now, signal: abortB.signal, reconcileRetryDelayMs: 1 })

      // Location A starts startup reconciliation and enters session.context for opening verification.
      const recA = rtA.reconcileStartup({ missionIDs: [parent.id], retryDelayMs: 1 })
      await contextEntered.wait

      // Location B joins while A is reading; then A unloads before context returns!
      const recB = rtB.reconcileStartup({ missionIDs: [parent.id], retryDelayMs: 1 })
      await flushMicrotasks()
      abortA.abort()
      contextGate.release()

      await Promise.all([recA, recB])
      await flushMicrotasks(16)

      const finalParent = await storeB.get(parent.id)
      assert.equal(finalParent?.pendingInstruction, undefined, "surviving peer must confirm opening")
      assert.equal(finalParent?.status, "running")
      assert.equal(finalParent?.autonomy?.phase, "working", "parent must wake from child wait once opening confirms")
      assert.equal(finalParent?.autonomy?.turns, 1)
      // Exactly 1 synthetic wake prompt (zero duplicate opening prompts!).
      assert.equal(h.prompts.length - promptsBefore, 1)
      assert.match(h.prompts.at(-1)!.text, /Sub-Mission state changed/)
      abortB.abort()
    } finally {
      await h.dispose()
    }
  })

  it("D05 scheduled tick interrupted during condition verification by concurrent pause or plugin unload creates no duplicate run", async () => {
    const clock = makeClock()
    let commit = "1".repeat(40)
    let evalEntered = barrier()
    let evalGate = barrier()
    let gateNextGit = false
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: clock.now,
      runGit: async () => {
        if (gateNextGit) {
          gateNextGit = false
          evalEntered.release()
          await evalGate.wait
        }
        return commit
      },
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        title: "Scheduled gate",
        objective: "Check interruption during tick verification",
        schedules: [onceWatchRule("sch_once", new Date(clock.peek() + 60_000).toISOString())],
      })
      const autoID = m.schedules[0]!.automationID!
      const args = tickArgs(h, autoID)

      // Advance past one-shot deadline and start tick; pause while evaluateConditions is blocked.
      clock.advance(120_000)
      commit = "2".repeat(40)
      gateNextGit = true
      const tickPromise = h.callTool("codenomad_mission_tick", args, m.sessionID!, autoID)
      await evalEntered.wait

      // Concurrent pause lands before admitTick commits.
      await h.callRpc("control", { missionID: m.id, action: "pause" })
      evalGate.release()

      const res = await tickPromise
      assert.deepEqual(res, { outcome: "skipped", reason: "mission-paused" })
      const pausedDoc = await readDoc(h, m.id)
      assert.equal(pausedDoc.status, "paused")
      assert.equal(pausedDoc.runs.length, 0)
      assert.equal(pausedDoc.schedules[0]!.lastTickAt, undefined)
      assert.equal(h.prompts.length, 0)

      // Variant 2: unload (AbortSignal) during condition verification on a fresh runtime copy.
      const docForUnload = storedDoc(h, m)
      writeStoredDoc(h, {
        ...docForUnload,
        status: "idle",
        schedules: [{
          ...docForUnload.schedules[0]!,
          enabled: true,
          automationID: autoID,
          lastTickAt: undefined,
          lastOutcome: undefined,
        }],
      })
      evalEntered = barrier()
      evalGate = barrier()
      const abort = new AbortController()
      const store = storeFor(h, m, clock.now)
      const rt = new MissionRuntimeV3(h.ctx, store, {
        driver: "mission",
        now: clock.now,
        signal: abort.signal,
        eventDeps: {
          runGit: async () => {
            evalEntered.release()
            await evalGate.wait
            return "3".repeat(40)
          },
        },
      })
      const unloadTick = rt.handleScheduleTick(m.id, "sch_once", {
        sessionID: Session.ID.make(m.sessionID!),
        automation: { id: Automation.ID.make(autoID) },
        generation: 0,
      })
      await evalEntered.wait
      abort.abort()
      evalGate.release()

      const unloadRes = await unloadTick
      assert.equal(unloadRes.outcome, "skipped")
      assert.equal(unloadRes.reason, "plugin-unloaded")
      const afterUnload = await store.get(m.id)
      assert.equal(afterUnload?.status, "idle", "unload must not falsely retire the one-shot")
      assert.equal(afterUnload?.schedules[0]!.enabled, true)
      assert.equal(afterUnload?.runs.length, 0)
    } finally {
      await h.dispose()
    }
  })

  it("D04 Goal-native parent wake interrupted during readGoal by user interrupt or transient unavailable stays safe and converges on retry", async () => {
    // Subcase A: concurrent user interrupt during readGoal verification cancels /goal resume.
    {
      const clock = makeClock()
      const readEntered = barrier()
      const readGate = barrier()
      let gateParentRead = false
      let parentSessionID: string | undefined
      const h = await createMockPluginHarness({
        autonomous: false,
        skipStartupReconcile: true,
        now: clock.now,
        beforeGoalRead: async sid => {
          if (gateParentRead && sid === parentSessionID) {
            gateParentRead = false
            readEntered.release()
            await readGate.wait
          }
        },
      })
      try {
        const parent: MissionDocV3 = await h.callRpc("create", { title: "Goal Parent", objective: "Coordinate", start: true })
        const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Child", objective: "Work" })
        parentSessionID = parent.sessionID

        assert.equal((await h.callTool("mission_report", waitReport, parent.sessionID!)).waitingForChildren, true)
        assert.equal(h.goals.get(parent.sessionID!)?.status, "paused")

        gateParentRead = true
        const reportPromise = h.callTool("mission_report", doneReport, child.sessionID!)
        await readEntered.wait

        // User interrupts parent while wakeForChildren is reading Goal state.
        await h.emitUserInterrupt(parent.sessionID!)
        readGate.release()

        const rep = await reportPromise
        assert.equal(rep.notifiedParent, false, "interrupted wake must not resume the Goal")
        await flushMicrotasks()
        assert.equal(goalResumes(h, parent.sessionID!), 0)
        assert.equal(h.goals.get(parent.sessionID!)?.status, "paused")
        const doc = await readDoc(h, parent.id)
        assert.equal(doc.goal?.childWait?.interrupted, true)
      } finally {
        await h.dispose()
      }
    }

    // Subcase B: transient readGoal "unavailable" during wake leaves childResult intact; reconcileStartup wakes once.
    {
      const clock = makeClock()
      let failParentGoalRead = false
      let parentSessionID: string | undefined
      const h = await createMockPluginHarness({
        autonomous: false,
        skipStartupReconcile: true,
        now: clock.now,
        reconcileRetryDelayMs: 1,
        failGoalRead: sid => failParentGoalRead && sid === parentSessionID,
      })
      try {
        const parent: MissionDocV3 = await h.callRpc("create", { title: "Goal Parent", objective: "Coordinate", start: true })
        const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Child", objective: "Work" })
        parentSessionID = parent.sessionID

        assert.equal((await h.callTool("mission_report", waitReport, parent.sessionID!)).waitingForChildren, true)
        assert.equal(h.goals.get(parent.sessionID!)?.status, "paused")

        failParentGoalRead = true
        const rep = await h.callTool("mission_report", doneReport, child.sessionID!)
        assert.equal(rep.notifiedParent, false)
        assert.equal(goalResumes(h, parent.sessionID!), 0)
        assert.equal((await readDoc(h, parent.id)).goal?.childResult, child.id)

        // Goal RPC recovers -> startup reconciliation wakes parent exactly once.
        failParentGoalRead = false
        const store = storeFor(h, parent, clock.now)
        const rt = new MissionRuntimeV3(h.ctx, store, { driver: "native", now: clock.now, reconcileRetryDelayMs: 1 })
        const count = await rt.reconcileStartup({ missionIDs: [parent.id], retryDelayMs: 1 })
        assert.equal(count, 1)
        assert.equal(goalResumes(h, parent.sessionID!), 1)
        const finalParent = await readDoc(h, parent.id)
        assert.equal(finalParent.goal?.childWait, undefined)
        assert.equal(finalParent.goal?.status, "active")
        assert.equal(h.goals.get(parent.sessionID!)?.status, "active")
      } finally {
        await h.dispose()
      }
    }
  })

  it("resumeTree partial failure on an earlier paused sibling never wakes a stopped sibling or its running child in finally", async () => {
    const clock = makeClock()
    let failBranchAInventory = false
    let recordGoalProbes = false
    let branchASessionID: string | undefined
    const probedGoalSessions: string[] = []
    const h = await createMockPluginHarness({
      autonomous: false,
      skipStartupReconcile: true,
      now: clock.now,
      beforeGoalRead: async sid => {
        if (recordGoalProbes) probedGoalSessions.push(sid)
      },
    })
    try {
      const root: MissionDocV3 = await h.callRpc("create", {
        title: "Root",
        objective: "Coordinate siblings",
        schedules: [everyRule("sch_root_stop", "30 minutes")],
        start: true,
      })
      const branchA: MissionDocV3 = await h.callRpc("create", {
        parentID: root.id,
        title: "Branch A",
        objective: "Fails inventory on resume",
        schedules: [everyRule("sch_branch_a", "15 minutes")],
      })
      const branchB: MissionDocV3 = await h.callRpc("create", {
        parentID: root.id,
        title: "Branch B",
        objective: "Stopped sibling",
      })
      const childB: MissionDocV3 = await h.callRpc("create", {
        parentID: branchB.id,
        title: "Child B",
        objective: "Running descendant under stopped branchB",
      })
      const grandchildB: MissionDocV3 = await h.callRpc("create", {
        parentID: childB.id,
        title: "Grandchild B",
        objective: "Completed leaf",
      })
      branchASessionID = branchA.sessionID

      // Put childB into a wakeable childWait on grandchildB, then pause root and stop branchB.
      assert.equal((await h.callTool("mission_report", waitReport, childB.sessionID!)).waitingForChildren, true)
      const childBWaitingDoc = storedDoc(h, childB)
      const childBGoal = childBWaitingDoc.goal
      const childBPausedGoal = h.goals.get(childB.sessionID!)
      assert.ok(childBGoal)
      assert.equal(childBPausedGoal?.status, "paused")

      await h.callRpc("control", { missionID: root.id, action: "pause" })
      await h.callRpc("control", { missionID: branchB.id, action: "stop" })

      // Persist the exact tree shape:
      // [root (paused), branchA (paused), branchB (stopped), childB (running, parent = branchB)].
      const stoppedBranchB = storedDoc(h, branchB)
      assert.equal(stoppedBranchB.status, "stopped")
      const gcDoc = storedDoc(h, grandchildB)
      writeStoredDoc(h, {
        ...gcDoc,
        status: "completed",
        runs: gcDoc.runs.map(r => r.status === "running" ? { ...r, status: "completed", endedAt: clock.peek() } : r),
      })
      writeStoredDoc(h, {
        ...childBWaitingDoc,
        status: "running",
        goal: {
          ...childBGoal,
          status: "paused",
          childResult: grandchildB.id,
        },
      })
      h.goals.set(childB.sessionID!, childBPausedGoal)

      const originalList = h.ctx.experimental.automation.list
      ;(h.ctx.experimental.automation as any).list = (input: { sessionID: string }) =>
        failBranchAInventory && input.sessionID === branchASessionID
          ? Effect.fail(new Error("transient inventory failure on branchA"))
          : originalList(input as any)

      const promptsBefore = h.prompts.length
      recordGoalProbes = true
      failBranchAInventory = true
      await assert.rejects(
        () => h.callRpc("control", { missionID: root.id, action: "resume" }),
        /Could not verify native schedules/i,
      )
      await flushMicrotasks(12)

      // root resumed; branchA stayed paused; branchB stayed stopped; neither branchB nor childB was woken or probed in finally.
      assert.equal((await readDoc(h, root.id)).status, "running")
      assert.equal((await readDoc(h, branchA.id)).status, "paused")
      assert.equal((await readDoc(h, branchB.id)).status, "stopped")
      assert.equal(h.prompts.length, promptsBefore)
      assert.equal(goalResumes(h, branchB.sessionID!), 0)
      assert.equal(goalResumes(h, childB.sessionID!), 0)
      assert.equal(probedGoalSessions.includes(branchB.sessionID!), false, "stopped branchB must not be probed in finally")
      assert.equal(probedGoalSessions.includes(childB.sessionID!), false, "childB under stopped branchB must not be probed or woken in finally")
      assert.ok((await readDoc(h, childB.id)).goal?.childWait)
      assert.equal(h.goals.get(childB.sessionID!)?.status, "paused")
    } finally {
      await h.dispose()
    }
  })
})
