import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect, type Schema } from "effect"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import {
  activeRun, missionDocKey, projectTokenFor, tickRuleKey,
  type MissionDocV3, type MissionScheduleV3,
} from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, tickArgs, type MockHarness } from "./test-harness"

const waitReport = { outcome: "progress", summary: "Waiting on children", waitForChildren: true }
const doneReport = { outcome: "completed", summary: "Child done" }

function makeClock(start = 1_760_000_000_000) {
  let t = start
  return { now: () => (t += 100), peek: () => t }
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
  id, name, kind: "mission", enabled: true, trigger: { type: "every", every },
})

const onceWatchRule = (id: string, at: string, ref = "refs/heads/main"): MissionScheduleV3 => ({
  id, name: id, kind: "prompt", prompt: "Run scheduled check", enabled: true,
  trigger: { type: "at", at }, conditions: [{ kind: "branch-commits", ref }],
})

describe("missions-v3 cross-lot F02 opposite orders and verification interruptions (D02-D05)", () => {
  it("Order A vs Order B (Autonomous): opening confirmation and last child completion converge identically with exact 1 wake", async () => {
    for (const order of ["confirm-then-child", "child-then-confirm"] as const) {
      const clock = makeClock()
      const openingMsgID = `msg_f02_auto_${order}`
      let contextReady = order === "confirm-then-child"
      const h = await createMockPluginHarness({
        autonomous: true,
        skipStartupReconcile: true,
        now: clock.now,
      })
      try {
        // Launch scheduled autonomous parent via D05 tick.
        const parent: MissionDocV3 = await h.callRpc("create", {
          title: `Auto ${order}`,
          objective: "Coordinate child",
          schedules: [everyRule("sch_auto", "15 minutes")],
        })
        const autoID = parent.schedules[0]!.automationID!
        const tickRes = await h.callTool("codenomad_mission_tick", tickArgs(h, autoID), parent.sessionID!, autoID)
        assert.equal(tickRes.outcome, "fired")

        const child: MissionDocV3 = await h.callRpc("create", {
          parentID: parent.id,
          title: "Child",
          objective: "Execute",
        })
        const runningParent = storedDoc(h, parent)
        const run = activeRun(runningParent)!
        const parentAutonomy = runningParent.autonomy
        assert.ok(parentAutonomy)

        // Inject unconfirmed opening alongside child wait (as happens when coordinator delegates before ack lands).
        writeStoredDoc(h, {
          ...runningParent,
          autonomy: { ...parentAutonomy, phase: "children", waiting: [child.id], turns: 0, since: run.startedAt },
          pendingInstruction: {
            sessionID: runningParent.sessionID!,
            runID: run.id,
            messageID: openingMsgID,
            text: "Scheduled opening",
          },
        })
        ;(h.ctx.session as any).context = () => Effect.succeed(
          contextReady ? [{ type: "user", id: openingMsgID, time: { created: DateTime.makeUnsafe(run.startedAt + 10) } }] : [],
        )
        const store = storeFor(h, parent, clock.now)
        const rt = new MissionRuntimeV3(h.ctx, store, { driver: "mission", now: clock.now, reconcileRetryDelayMs: 1 })
        const promptsBefore = h.prompts.length

        if (order === "confirm-then-child") {
          // Order A: confirm opening FIRST, then complete child SECOND.
          await rt.reconcileStartup({ missionIDs: [parent.id], retryDelayMs: 1 })
          await flushMicrotasks(12)
          const confirmed = await readDoc(h, parent.id)
          assert.equal(confirmed.pendingInstruction, undefined)
          assert.equal(confirmed.autonomy?.phase, "children")
          assert.equal(h.prompts.length, promptsBefore, "must keep waiting while child is still running")

          await h.callTool("mission_report", doneReport, child.sessionID!)
          await flushMicrotasks(12)
        } else {
          // Order B: complete child FIRST while opening is unconfirmed, then confirm opening SECOND.
          await h.callTool("mission_report", doneReport, child.sessionID!)
          await flushMicrotasks(12)
          const beforeConfirm = await readDoc(h, parent.id)
          assert.ok(beforeConfirm.pendingInstruction)
          assert.equal(beforeConfirm.autonomy?.phase, "children")
          assert.equal(h.prompts.length, promptsBefore, "must NOT wake before opening confirmation finishes")

          contextReady = true
          await rt.reconcileStartup({ missionIDs: [parent.id], retryDelayMs: 1 })
          await flushMicrotasks(12)
        }

        // Consumer observes identical final state in both orders.
        const finalParent = await readDoc(h, parent.id)
        const tree = await readTree(h, parent.id)
        assert.equal(finalParent.pendingInstruction, undefined)
        assert.equal(finalParent.status, "running")
        assert.equal(finalParent.autonomy?.phase, "working")
        assert.equal(finalParent.autonomy?.turns, 1)
        assert.equal(finalParent.nodes.find(n => n.kind === "mission" && n.childMissionID === child.id)?.status, "completed")
        assert.equal(tree.tree.find(d => d.id === child.id)?.status, "completed")
        assert.equal(h.prompts.length - promptsBefore, 1, `${order}: exact 1 wake prompt`)
        assert.match(h.prompts.at(-1)!.text, /Sub-Mission state changed/)
      } finally {
        await h.dispose()
      }
    }
  })

  it("Order A vs Order B (Goal-native): scheduled/restart opening confirmation and last child completion converge with exact 1 /goal resume", async () => {
    for (const order of ["confirm-then-child", "child-then-restart-reconcile"] as const) {
      const clock = makeClock()
      const openingMsgID = `msg_f02_goal_${order}`
      const h = await createMockPluginHarness({
        autonomous: false,
        skipStartupReconcile: true,
        now: clock.now,
        deliveredMessageID: openingMsgID,
      })
      try {
        // Launch Goal-native scheduled parent via D05 tick.
        const parent: MissionDocV3 = await h.callRpc("create", {
          title: `Goal ${order}`,
          objective: "Coordinate native child",
          schedules: [everyRule("sch_goal", "15 minutes")],
        })
        const autoID = parent.schedules[0]!.automationID!
        const tickRes = await h.callTool("codenomad_mission_tick", tickArgs(h, autoID), parent.sessionID!, autoID)
        assert.equal(tickRes.outcome, "fired")

        const child: MissionDocV3 = await h.callRpc("create", {
          parentID: parent.id,
          title: "Native Child",
          objective: "Finish",
        })
        const activeParent = storedDoc(h, parent)
        const run = activeRun(activeParent)!
        const goalID = activeParent.goal!.goalID!
        const promptsBefore = h.prompts.length
        const resumesBefore = goalResumes(h, parent.sessionID!)

        if (order === "confirm-then-child") {
          // Order A: confirm retained opening FIRST while Goal is active, then enter childWait and finish child SECOND.
          writeStoredDoc(h, {
            ...activeParent,
            pendingInstruction: {
              sessionID: activeParent.sessionID!,
              runID: run.id,
              goalID,
              messageID: openingMsgID,
              text: "Scheduled native opening",
            },
          })
          const store = storeFor(h, parent, clock.now)
          const rt = new MissionRuntimeV3(h.ctx, store, { driver: "native", now: clock.now, reconcileRetryDelayMs: 1 })
          await rt.reconcileStartup({ missionIDs: [parent.id], retryDelayMs: 1 })
          await flushMicrotasks(10)
          const afterConfirm = await readDoc(h, parent.id)
          assert.equal(afterConfirm.pendingInstruction, undefined, "Order A must confirm retained opening")
          assert.equal(h.prompts.length, promptsBefore, "confirmed opening must not send a duplicate prompt")

          assert.equal((await h.callTool("mission_report", waitReport, parent.sessionID!)).waitingForChildren, true)
          assert.equal(h.goals.get(parent.sessionID!)?.status, "paused")

          const rep = await h.callTool("mission_report", doneReport, child.sessionID!)
          assert.equal(rep.notifiedParent, true)
          await flushMicrotasks(10)
        } else {
          // Order B: enter childWait + retain pendingInstruction + daemon restart pauses Goal with MISSION_GOAL_RESTART_REASON,
          // AND child completes BEFORE reconcileStartup & opening confirmation!
          assert.equal((await h.callTool("mission_report", waitReport, parent.sessionID!)).waitingForChildren, true)
          assert.equal(h.goals.get(parent.sessionID!)?.status, "paused")
          const waitingParent = storedDoc(h, parent)
          writeStoredDoc(h, {
            ...waitingParent,
            pendingInstruction: {
              sessionID: waitingParent.sessionID!,
              runID: run.id,
              goalID,
              messageID: openingMsgID,
              text: "Scheduled native opening",
            },
          })
          const live = h.goals.get(parent.sessionID!)!
          h.goals.set(parent.sessionID!, {
            ...live,
            status: "paused",
            reason: MISSION_GOAL_RESTART_REASON,
            boot: "boot-f02-restarted",
            updatedAt: clock.now(),
          })
          // Child completes before startup reconciliation runs.
          const childDoc = storedDoc(h, child)
          writeStoredDoc(h, {
            ...childDoc,
            status: "completed",
            summary: "Child finished before restart reconcile",
            runs: childDoc.runs.map(r => r.status === "running" ? { ...r, status: "completed", endedAt: clock.now() } : r),
          })
          // Startup reconciliation repairs drifted child link, wakes restarted childWait once, and confirms opening automatically.
          const store = storeFor(h, parent, clock.now)
          const rt = new MissionRuntimeV3(h.ctx, store, { driver: "native", now: clock.now, reconcileRetryDelayMs: 1 })
          await rt.reconcileStartup({ retryDelayMs: 1 })
          await flushMicrotasks(16)
        }

        // Consumer observes identical clean state in both orders.
        const finalParent = await readDoc(h, parent.id)
        const tree = await readTree(h, parent.id)
        assert.equal(finalParent.pendingInstruction, undefined)
        assert.equal(finalParent.status, "running")
        assert.equal(finalParent.goal?.childWait, undefined)
        assert.equal(finalParent.goal?.status, "active")
        assert.equal(h.goals.get(parent.sessionID!)?.status, "active")
        assert.equal(finalParent.nodes.find(n => n.kind === "mission" && n.childMissionID === child.id)?.status, "completed")
        assert.equal(tree.tree.find(d => d.id === child.id)?.status, "completed")
        assert.equal(goalResumes(h, parent.sessionID!) - resumesBefore, 1, `${order}: exact 1 /goal resume`)
        assert.equal(h.prompts.length, promptsBefore, `${order}: zero duplicate opening prompts`)
      } finally {
        await h.dispose()
      }
    }
  })

  it("Order B (Autonomous ancestor -> Goal-native child -> Grandchild): grandchild completes before ancestor opening confirms, then wakes child once", async () => {
    const clock = makeClock()
    const rootMsgID = "msg_f02_ancestor_opening"
    const h = await createMockPluginHarness({
      autonomous: false,
      skipStartupReconcile: true,
      now: clock.now,
      deliveredMessageID: rootMsgID,
    })
    try {
      const root: MissionDocV3 = await h.callRpc("create", { title: "Auto Root", objective: "Top", start: true })
      const child: MissionDocV3 = await h.callRpc("create", { parentID: root.id, title: "Goal Child", objective: "Mid" })
      const grandchild: MissionDocV3 = await h.callRpc("create", { parentID: child.id, title: "Grandchild", objective: "Leaf" })

      assert.equal((await h.callTool("mission_report", waitReport, child.sessionID!)).waitingForChildren, true)
      assert.equal(h.goals.get(child.sessionID!)?.status, "paused")

      // Convert root to autonomous with unconfirmed pendingInstruction (blocking child admission!).
      const rootDoc = storedDoc(h, root)
      const rootRun = activeRun(rootDoc)!
      writeStoredDoc(h, {
        ...rootDoc,
        goal: undefined,
        autonomy: { phase: "working", turns: 0, stalls: 0, attempts: 0, tokens: 0, cost: 0, since: rootRun.startedAt },
        pendingInstruction: {
          sessionID: rootDoc.sessionID!,
          runID: rootRun.id,
          messageID: rootMsgID,
          text: "Root brief",
        },
      })
      h.goals.set(rootDoc.sessionID!, null)

      // Grandchild completes FIRST: child's wake is blocked by root's unconfirmed opening.
      await h.callTool("mission_report", doneReport, grandchild.sessionID!)
      await flushMicrotasks(8)
      assert.equal(goalResumes(h, child.sessionID!), 0)
      assert.ok((await readDoc(h, child.id)).goal?.childWait)
      assert.equal((await readDoc(h, child.id)).goal?.childResult, grandchild.id)

      // Root's opening confirms SECOND via startup reconcile -> emit triggers recheckOpeningChildren -> child wakes ONCE!
      const store = storeFor(h, root, clock.now)
      const rt = new MissionRuntimeV3(h.ctx, store, { driver: "mission", now: clock.now, reconcileRetryDelayMs: 1 })
      await rt.reconcileStartup({ missionIDs: [root.id], retryDelayMs: 1 })
      await flushMicrotasks(16)

      const finalRoot = await readDoc(h, root.id)
      const finalChild = await readDoc(h, child.id)
      assert.equal(finalRoot.pendingInstruction, undefined)
      assert.equal(finalChild.goal?.childWait, undefined)
      assert.equal(finalChild.goal?.status, "active")
      assert.equal(h.goals.get(child.sessionID!)?.status, "active")
      assert.equal(goalResumes(h, child.sessionID!), 1)
    } finally {
      await h.dispose()
    }
  })

  it("D03 opening verification interrupted by transient storage unavailable or concurrent pause never duplicates prompt and converges on resume", async () => {
    // Subcase A: transient storage read error during opening verification -> no duplicate dispatch; subsequent reconcile confirms.
    {
      const clock = makeClock()
      const msgID = "msg_f02_storage_unavail"
      let failDocReadOnce = false
      let missionKey: string | undefined
      const h = await createMockPluginHarness({
        autonomous: true,
        skipStartupReconcile: true,
        now: clock.now,
        deliveredMessageID: msgID,
        failStorageGet: key => {
          if (failDocReadOnce && key === missionKey) {
            failDocReadOnce = false
            return true
          }
          return false
        },
      })
      try {
        const m: MissionDocV3 = await h.callRpc("create", { title: "Storage race", objective: "Verify", start: true })
        const doc = storedDoc(h, m)
        const run = activeRun(doc)!
        missionKey = missionDocKey(projectTokenFor(doc.projectID, doc.projectCanonical), doc.id)
        writeStoredDoc(h, {
          ...doc,
          pendingInstruction: { sessionID: doc.sessionID!, runID: run.id, messageID: msgID, text: "Opening" },
        })
        const promptsBefore = h.prompts.length
        const store = storeFor(h, m, clock.now)
        const rt = new MissionRuntimeV3(h.ctx, store, { driver: "mission", now: clock.now, reconcileRetryDelayMs: 1 })

        failDocReadOnce = true
        await rt.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 1, maxUnavailableRetries: 2 })
        await flushMicrotasks(12)

        const finalDoc = await readDoc(h, m.id)
        assert.equal(finalDoc.pendingInstruction, undefined, "must confirm opening once storage recovers")
        assert.equal(finalDoc.status, "running")
        assert.equal(h.prompts.length, promptsBefore, "must not duplicate opening prompt across transient storage error")
      } finally {
        await h.dispose()
      }
    }

    // Subcase B: concurrent pause while opening context verification is blocked -> no post-pause send; resume confirms cleanly.
    {
      const clock = makeClock()
      const msgID = "msg_f02_pause_during_verify"
      const ctxEntered = barrier()
      const ctxGate = barrier()
      let gateOnce = false
      const h = await createMockPluginHarness({
        autonomous: true,
        skipStartupReconcile: true,
        now: clock.now,
      })
      try {
        const m: MissionDocV3 = await h.callRpc("create", { title: "Pause verify", objective: "Verify", start: true })
        const doc = storedDoc(h, m)
        const run = activeRun(doc)!
        writeStoredDoc(h, {
          ...doc,
          pendingInstruction: { sessionID: doc.sessionID!, runID: run.id, messageID: msgID, text: "Opening" },
        })
        ;(h.ctx.session as any).context = () => Effect.promise(async () => {
          if (gateOnce) {
            gateOnce = false
            ctxEntered.release()
            await ctxGate.wait
          }
          return [{ type: "user", id: msgID, time: { created: DateTime.makeUnsafe(run.startedAt + 10) } }]
        })
        const promptsBefore = h.prompts.length
        const store = storeFor(h, m, clock.now)
        const rt = new MissionRuntimeV3(h.ctx, store, { driver: "mission", now: clock.now, reconcileRetryDelayMs: 1 })

        gateOnce = true
        const rec = rt.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 1 })
        await ctxEntered.wait

        // Pause lands while verification is suspended in session.context.
        await h.callRpc("control", { missionID: m.id, action: "pause" })
        ctxGate.release()
        await rec
        await flushMicrotasks(10)

        const pausedDoc = await readDoc(h, m.id)
        assert.equal(pausedDoc.status, "paused")
        assert.ok(pausedDoc.pendingInstruction, "paused doc must preserve unconfirmed opening for Resume")
        assert.equal(h.prompts.length, promptsBefore, "pause during verification must not dispatch a prompt")

        // Resume confirms the preserved opening cleanly without duplicating the opening prompt.
        h.sessions.get(m.sessionID!)!.time = { busy: DateTime.makeUnsafe(clock.peek()) }
        await h.callRpc("control", { missionID: m.id, action: "resume" })
        await flushMicrotasks(10)
        const resumed = await readDoc(h, m.id)
        assert.equal(resumed.status, "running")
        assert.equal(resumed.pendingInstruction, undefined)
        assert.equal(h.prompts.length, promptsBefore, "resume confirms existing opening with zero duplicate prompt")
      } finally {
        await h.dispose()
      }
    }
  })

  it("D05 deferred tick release encountering transient session unavailable retains receipt and launches once on recovery", async () => {
    const clock = makeClock()
    let failSession = false
    let targetSessionID: string | undefined
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: clock.now,
      failSessionGet: sid => failSession && sid === targetSessionID,
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        title: "Deferred release",
        objective: "Recover deferred tick after transient unavailable",
        schedules: [onceWatchRule("sch_def", new Date(clock.peek() + 60_000).toISOString())],
      })
      targetSessionID = m.sessionID!
      const doc = storedDoc(h, m)
      const dueAt = clock.peek() - 1_000
      const rule = {
        ...doc.schedules[0]!,
        oneShotDueAt: dueAt,
        lastTickAt: dueAt,
        lastOutcome: "waiting" as const,
      }
      const ruleKey = tickRuleKey(rule)
      writeStoredDoc(h, {
        ...doc,
        status: "idle",
        schedules: [rule],
        deferredTicks: [{
          runID: "run_deferred_f02",
          sessionID: doc.sessionID!,
          directory: "/repo/demo",
          scheduleID: rule.id,
          ruleKey,
          receivedAt: dueAt,
        }],
      })
      const promptsBefore = h.prompts.length

      // Attempt 1: session.get fails -> deferred tick stays intact, zero runs launched.
      failSession = true
      const store = storeFor(h, m, clock.now)
      const rt = new MissionRuntimeV3(h.ctx, store, { driver: "mission", now: clock.now, reconcileRetryDelayMs: 1 })
      await rt.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 1, maxUnavailableRetries: 0 })
      await flushMicrotasks(10)
      const stillDeferred = await readDoc(h, m.id)
      assert.equal(stillDeferred.deferredTicks?.length, 1, "unavailable release must preserve deferredTicks")
      assert.equal(stillDeferred.runs.length, 0)
      assert.equal(h.prompts.length, promptsBefore)

      // Attempt 2: session.get recovers -> deferred tick launches exactly once.
      failSession = false
      await rt.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 1, maxUnavailableRetries: 0 })
      await flushMicrotasks(12)
      const launched = await readDoc(h, m.id)
      assert.equal(launched.status, "running")
      assert.equal(launched.deferredTicks, undefined)
      assert.equal(launched.runs.length, 1)
      assert.equal(launched.runs[0]!.id, "run_deferred_f02")
      assert.equal(h.prompts.length - promptsBefore, 1)
    } finally {
      await h.dispose()
    }
  })
})
