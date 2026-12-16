import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { DateTime, Effect, type Schema } from "effect"
import { evaluateConditions } from "./events"
import { MissionRuntimeV3 } from "./runtime"
import { MISSION_TICK_CODE } from "./runtime-format"
import { missionDocKey, projectTokenFor, type MissionDocV3, type MissionScheduleV3 } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, suspendCalendar, tickArgs, type MockHarness } from "./test-harness"

const brief = { title: "Schedule contract", objective: "Verify scheduled execution invariants" }

const watchRule = (id = "sch_watch", ref = "refs/heads/main"): MissionScheduleV3 => ({
  id,
  name: "Watch",
  kind: "mission",
  enabled: true,
  trigger: { type: "every", every: "15 minutes" },
  conditions: [{ kind: "branch-commits", ref }],
})

const onceRule = (id = "sch_once", at = "in 1 minute", extra: Partial<MissionScheduleV3> = {}): MissionScheduleV3 => ({
  id,
  name: "Once",
  kind: "prompt",
  prompt: "Run one-shot check",
  enabled: true,
  trigger: { type: "at", at },
  ...extra,
})

function barrier() {
  let release!: () => void
  const wait = new Promise<void>(resolve => { release = resolve })
  return { wait, release }
}

function storedDoc(h: MockHarness, doc: Pick<MissionDocV3, "id" | "projectID" | "projectCanonical">): MissionDocV3 {
  const key = missionDocKey(projectTokenFor(doc.projectID, doc.projectCanonical), doc.id)
  return h.storageData.get(key) as unknown as MissionDocV3
}

function writeStoredDoc(h: MockHarness, doc: MissionDocV3): void {
  const key = missionDocKey(projectTokenFor(doc.projectID, doc.projectCanonical), doc.id)
  h.storageData.set(key, JSON.parse(JSON.stringify(doc)) as Schema.Json)
}

describe("missions-v3 schedule contracts (D05)", () => {
  it("busy pass: skips recurring tick without advancing checkpoint or disturbing open work, then fires once idle", async () => {
    let now = 1_760_000_000_000
    let commit = "1".repeat(40)
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => now,
      runGit: async () => commit,
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { ...brief, schedules: [watchRule()] })
      const id = m.schedules[0]!.automationID!
      const args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, m.sessionID!, id)

      // Establish baseline checkpoint ("111...").
      assert.deepEqual(await tick(), { outcome: "waiting", reason: "conditions-unchanged" })
      const baseline = storedDoc(h, m).schedules[0]!.checkpoints!
      assert.equal(baseline.length, 1)
      assert.equal(baseline[0]!.fingerprint, commit)

      // Advance commit -> admit first pass + open task.
      commit = "2".repeat(40)
      const first = await tick()
      assert.equal(first.outcome, "fired")
      await h.callTool("mission_task", { action: "create", key: "open-work", title: "Open task" }, m.sessionID!)

      // New commit arrives while pass is running -> skip, retain checkpoint "222...", keep open task & launch count.
      commit = "3".repeat(40)
      now += 60_000
      const busy = await tick()
      assert.deepEqual(busy, { outcome: "skipped", reason: "already-running" })
      const during = storedDoc(h, m)
      assert.equal(during.status, "running")
      assert.equal(during.launches, 1)
      assert.equal(during.runs.length, 1)
      assert.equal(during.schedules[0]!.checkpoints![0]!.fingerprint, "2".repeat(40))
      assert.deepEqual(during.nodes.map(n => [n.key, n.status]), [["open-work", "ready"]])

      // Close running pass (leaving open work) -> next tick observes preserved change "333..." and admits once keeping open work.
      await h.callTool("mission_report", { outcome: "failed", summary: "Pass 1 interrupted" }, m.sessionID!)
      assert.equal(storedDoc(h, m).status, "idle")
      now += 60_000
      const second = await tick()
      assert.equal(second.outcome, "fired")
      const after = storedDoc(h, m)
      assert.equal(after.launches, 2)
      assert.equal(after.runs.length, 2)
      assert.equal(after.schedules[0]!.checkpoints![0]!.fingerprint, "3".repeat(40))
      assert.deepEqual(after.nodes.map(n => [n.key, n.status]), [["open-work", "ready"]])
    } finally { await h.dispose() }
  })

  it("busy pass: consumes one-shot tick, withdraws lingering native registration, and keeps active pass intact", async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        start: true,
        schedules: [onceRule("sch_once", "in 1 minute"), watchRule("sch_keep")],
      })
      const onceID = m.schedules[0]!.automationID!
      const keepID = m.schedules[1]!.automationID!
      const args = tickArgs(h, onceID)
      await h.callTool("mission_task", { action: "create", key: "active-task", title: "Keep open" }, m.sessionID!)

      // Simulate OpenCode leaving the fired one-shot row in inventory as "done".
      h.automations.get(onceID)!.status = "done"
      now += 60_000
      const skipped = await h.callTool("codenomad_mission_tick", args, m.sessionID!, onceID)
      assert.deepEqual(skipped, { outcome: "skipped", reason: "already-running" })

      const after = storedDoc(h, m)
      assert.equal(after.status, "running")
      assert.equal(after.launches, 1)
      assert.equal(after.schedules[0]!.lastTickAt, now)
      assert.equal(after.schedules[0]!.automationID, undefined)
      assert.equal(h.automations.has(onceID), false)
      assert.equal(h.automations.has(keepID), true)
      assert.deepEqual(after.nodes.map(n => [n.key, n.status]), [["active-task", "ready"]])

      // Replaying the consumed one-shot is rejected once and for all.
      const replay = await h.callTool("codenomad_mission_tick", args, m.sessionID!, onceID)
      assert.deepEqual(replay, { outcome: "skipped", reason: "already-consumed" })
    } finally { await h.dispose() }
  })

  it("pause and resume: preserves checkpoints and exact one-shot deadline, and replaces inactive native rows", async () => {
    let now = 1_760_000_000_000
    let commit = "a".repeat(40)
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => now,
      runGit: async () => commit,
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        schedules: [watchRule("sch_watch"), onceRule("sch_once", "in 5 minutes")],
      })
      const watchID = m.schedules[0]!.automationID!
      const originalDue = m.schedules[1]!.oneShotDueAt!
      assert.equal(originalDue, now + 300_000)

      // Record baseline checkpoint on recurring rule.
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, watchID), m.sessionID!, watchID)).outcome, "waiting")

      // Pause between passes -> withdraws native registrations, preserves checkpoint and oneShotDueAt.
      now += 60_000
      await h.callRpc("control", { missionID: m.id, action: "pause" })
      const paused = storedDoc(h, m)
      assert.equal(paused.status, "paused")
      assert.equal(h.automations.size, 0)
      assert.equal(paused.schedules[0]!.checkpoints![0]!.fingerprint, commit)
      assert.equal(paused.schedules[1]!.oneShotDueAt, originalDue)

      // Tick while paused is rejected without advancing checkpoints.
      commit = "b".repeat(40)
      const whilePaused = await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sch_watch" }, m.sessionID!)
      assert.equal(whilePaused.outcome, "skipped")
      assert.equal(storedDoc(h, m).schedules[0]!.checkpoints![0]!.fingerprint, "a".repeat(40))

      // Inject an externally paused native automation matching the old generation to verify Resume replaces it.
      h.automations.set("aut_stale_paused", {
        id: "aut_stale_paused",
        sessionID: m.sessionID!,
        name: "Watch",
        trigger: paused.schedules[0]!.trigger,
        action: {
          type: "code",
          code: MISSION_TICK_CODE,
          args: { missionID: m.id, scheduleID: "sch_watch", generation: paused.schedules[0]!.generation ?? 0 },
        },
        status: "paused",
      })

      now += 60_000
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      const resumed = storedDoc(h, m)
      assert.equal(resumed.status, "idle")
      assert.equal(h.automations.has("aut_stale_paused"), false)
      assert.equal(resumed.schedules[1]!.oneShotDueAt, originalDue)
      const resumedOnce = h.automations.get(resumed.schedules[1]!.automationID!)!
      assert.deepEqual(resumedOnce.trigger, { type: "at", at: new Date(originalDue).toISOString() })

      // Post-resume tick detects the commit made while paused against the preserved checkpoint.
      const freshWatchID = resumed.schedules[0]!.automationID!
      assert.notEqual(freshWatchID, "aut_stale_paused")
      const fired = await h.callTool("codenomad_mission_tick", tickArgs(h, freshWatchID), m.sessionID!, freshWatchID)
      assert.equal(fired.outcome, "fired")
      assert.equal(storedDoc(h, m).schedules[0]!.checkpoints![0]!.fingerprint, "b".repeat(40))
    } finally { await h.dispose() }
  })

  it("pause and resume during an active pass: continues the same pass without duplicating launches", async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        start: true,
        schedules: [{ id: "sch_every", name: "Every", kind: "mission", enabled: true, trigger: { type: "every", every: "1 hour" } }],
      })
      const runID = m.runs[0]!.id
      await h.callTool("mission_task", { action: "create", key: "task-1", title: "In progress" }, m.sessionID!)

      await h.callRpc("control", { missionID: m.id, action: "pause" })
      assert.equal(storedDoc(h, m).status, "paused")
      assert.equal(h.automations.size, 0)

      await h.callRpc("control", { missionID: m.id, action: "resume" })
      const resumed = storedDoc(h, m)
      assert.equal(resumed.status, "running")
      assert.equal(resumed.launches, 1)
      assert.equal(resumed.runs.length, 1)
      assert.equal(resumed.runs[0]!.id, runID)
      assert.equal(h.automations.size, 1)
      assert.deepEqual(resumed.nodes.map(n => [n.key, n.status]), [["task-1", "ready"]])
    } finally { await h.dispose() }
  })

  it("concurrent edit during tick evaluation: discards stale observation and preserves replacement rule", async () => {
    let now = 1_760_000_000_000
    let commit = "1".repeat(40)
    const entered = barrier()
    const proceed = barrier()
    let blockNextGit = false
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => now,
      runGit: async () => {
        if (blockNextGit) {
          blockNextGit = false
          entered.release()
          await proceed.wait
        }
        return commit
      },
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { ...brief, schedules: [watchRule("sch_watch", "refs/heads/main")] })
      const oldID = m.schedules[0]!.automationID!
      const oldArgs = tickArgs(h, oldID)

      // Establish baseline checkpoint.
      assert.equal((await h.callTool("codenomad_mission_tick", oldArgs, m.sessionID!, oldID)).outcome, "waiting")

      // Start tick 2 and pause inside evaluateConditions while a concurrent edit changes the monitored ref.
      commit = "2".repeat(40)
      blockNextGit = true
      const pendingTick = h.callTool("codenomad_mission_tick", oldArgs, m.sessionID!, oldID)
      await entered.wait

      const edited: MissionDocV3 = await h.callRpc("update", {
        missionID: m.id,
        schedules: [watchRule("sch_watch", "refs/heads/release")],
      })
      assert.equal(edited.schedules[0]!.checkpoints, undefined)

      proceed.release()
      const staleResult = await pendingTick
      assert.deepEqual(staleResult, { outcome: "skipped", reason: "schedule-changed" })

      const after = storedDoc(h, m)
      assert.equal(after.status, "idle")
      assert.equal(after.launches, 0)
      assert.equal(after.schedules[0]!.checkpoints, undefined)
      assert.deepEqual(after.schedules[0]!.conditions, [{ kind: "branch-commits", ref: "refs/heads/release" }])
    } finally { await h.dispose() }
  })

  it("concurrent pause during schedule edit staging: rollback removes staged registration instead of leaking it", async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        schedules: [{ id: "sch_every", name: "Every", kind: "mission", enabled: true, trigger: { type: "every", every: "1 hour" } }],
      })
      const original = storedDoc(h, m)
      const originalID = original.schedules[0]!.automationID!
      // Simulate an active rule whose previous registration receipt was missing.
      h.automations.delete(originalID)
      writeStoredDoc(h, {
        ...original,
        schedules: [{ ...original.schedules[0]!, automationID: undefined }],
      })

      const api = h.ctx.experimental.automation
      const createAutomation = api.create
      let pausedDuringStaging = false
      Object.assign(api, {
        create: (input: Parameters<typeof createAutomation>[0]) =>
          createAutomation(input).pipe(Effect.tap(() => Effect.sync(() => {
            if (pausedDuringStaging) return
            pausedDuringStaging = true
            const cur = storedDoc(h, m)
            // Simulate a concurrent pause committing while saveScheduleEdit stages a new registration.
            writeStoredDoc(h, { ...cur, status: "paused", revision: cur.revision + 1 })
          }))),
      })

      await assert.rejects(
        h.callRpc("update", { missionID: m.id, title: "Renamed", schedules: [storedDoc(h, m).schedules[0]] }),
        /conflict|revision/i,
      )
      assert.equal(storedDoc(h, m).status, "paused")
      assert.equal(h.automations.size, 0)
    } finally { await h.dispose() }
  })

  it("restart: preserves checkpoints and relative one-shot deadline, and replaces externally paused native rows", async () => {
    let now = 1_760_000_000_000
    let commit = "1".repeat(40)
    let h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => now,
      runGit: async () => commit,
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        schedules: [watchRule("sch_watch"), onceRule("sch_once", "in 10 minutes")],
      })
      const watchID = m.schedules[0]!.automationID!
      const originalDue = m.schedules[1]!.oneShotDueAt!
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, watchID), m.sessionID!, watchID)).outcome, "waiting")

      // Capture state before restart; OpenCode will retain the recurring automation as "paused" and lose the one-shot.
      const pausedID = "aut_pre_restart_paused"
      const preRestart = storedDoc(h, m)
      const savedWatch = preRestart.schedules[0]!
      writeStoredDoc(h, {
        ...preRestart,
        schedules: [
          { ...preRestart.schedules[0]!, automationID: pausedID },
          preRestart.schedules[1]!,
        ],
      })
      const { storageData, sessions, goals } = h
      await h.dispose()

      now += 180_000
      h = await createMockPluginHarness({
        autonomous: true,
        storageData,
        sessions,
        goals,
        skipStartupReconcile: true,
        now: () => now,
        runGit: async () => commit,
      })
      h.automations.set(pausedID, {
        id: pausedID,
        sessionID: m.sessionID!,
        name: savedWatch.name,
        trigger: savedWatch.trigger,
        action: {
          type: "code",
          code: MISSION_TICK_CODE,
          args: { missionID: m.id, scheduleID: savedWatch.id, generation: savedWatch.generation ?? 0 },
        },
        status: "paused",
      })

      const store = new MissionStoreV3(
        {
          get: key => Effect.runPromise(h.ctx.storage.get(key)),
          set: (key, value) => Effect.runPromise(h.ctx.storage.set(key, value)),
          remove: key => Effect.runPromise(h.ctx.storage.remove(key)),
          scan: opts => Effect.runPromise(h.ctx.storage.scan(opts)),
        },
        h.ctx.location.project.id,
        h.ctx.location.project.canonical,
        () => now,
      )
      const runtime = new MissionRuntimeV3(h.ctx, store, {
        driver: "mission",
        now: () => now,
        eventDeps: { runGit: async () => commit, now: () => now },
      })
      await runtime.reconcileStartup()

      const afterBoot = storedDoc(h, m)
      assert.equal(h.automations.has(pausedID), false)
      assert.ok(h.deletedAutomations.includes(pausedID))
      assert.notEqual(afterBoot.schedules[0]!.automationID, pausedID)
      assert.equal(afterBoot.schedules[0]!.checkpoints![0]!.fingerprint, "1".repeat(40))
      assert.equal(afterBoot.schedules[1]!.oneShotDueAt, originalDue)
      const recreatedOnce = h.automations.get(afterBoot.schedules[1]!.automationID!)!
      assert.deepEqual(recreatedOnce.trigger, { type: "at", at: new Date(originalDue).toISOString() })

      // Post-restart tick with unchanged commit stays waiting; changed commit fires once.
      const freshWatchID = afterBoot.schedules[0]!.automationID!
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, freshWatchID), m.sessionID!, freshWatchID)).outcome, "waiting")
      commit = "2".repeat(40)
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, freshWatchID), m.sessionID!, freshWatchID)).outcome, "fired")
      assert.equal(storedDoc(h, m).schedules[0]!.checkpoints![0]!.fingerprint, "2".repeat(40))
    } finally { await h.dispose() }
  })

  it("done native one-shot: retires elapsed rule on parent check and settles child beside a consumed sibling", async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      // Case A: before first pass, OpenCode marked elapsed one-shot as status "done" -> parent does not hang.
      const parentA: MissionDocV3 = await h.callRpc("create", brief)
      const childA: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        parentID: parentA.id,
        schedules: [onceRule("sch_only", "in 1 minute")],
      })
      const onlyID = childA.schedules[0]!.automationID!
      now += 120_000
      h.automations.get(onlyID)!.status = "done"

      const waitA = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, parentA.sessionID!)
      assert.equal(waitA.waitingForChildren, false)
      assert.equal(storedDoc(h, childA).status, "failed")
      assert.equal(storedDoc(h, childA).schedules[0]!.enabled, false)
      assert.equal(storedDoc(h, childA).schedules[0]!.automationID, undefined)
      assert.equal(storedDoc(h, parentA).nodes[0]!.status, "failed")

      // Case B: consumed one-shot sibling + elapsed "done" second one-shot -> move/reconcile settles child to lastPassOutcome ("completed").
      const parentB: MissionDocV3 = await h.callRpc("create", brief)
      const childB: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        schedules: [onceRule("sch_first", "in 1 minute"), onceRule("sch_second", "in 2 minutes")],
      })
      const firstID = childB.schedules[0]!.automationID!
      const secondID = childB.schedules[1]!.automationID!
      const firstArgs = tickArgs(h, firstID)

      now += 60_000
      assert.equal((await h.callTool("codenomad_mission_tick", firstArgs, childB.sessionID!, firstID)).outcome, "fired")
      await h.callTool("mission_report", { outcome: "completed", summary: "First pass done" }, childB.sessionID!)
      // Consumed first one-shot is withdrawn from OpenCode and its automationID cleared on pass completion.
      assert.equal(h.automations.has(firstID), false)
      assert.equal(storedDoc(h, childB).schedules[0]!.automationID, undefined)
      assert.equal(storedDoc(h, childB).schedules[0]!.lastTickAt, now)

      // Advance past second one-shot while OpenCode retained it as status "done".
      now += 120_000
      h.automations.get(secondID)!.status = "done"
      await h.callRpc("update", { missionID: childB.id, parentID: parentB.id })
      const settledB = storedDoc(h, childB)
      assert.equal(settledB.status, "completed")
      assert.equal(settledB.schedules[1]!.enabled, false)
      assert.equal(settledB.schedules[1]!.automationID, undefined)
      assert.equal(storedDoc(h, parentB).nodes[0]!.status, "completed")
    } finally { await h.dispose() }
  })

  it("one-shot withdrawal: clears consumed registration on condition-waiting and sibling edit, keeps deferred binding intact, and deletes removed rule", async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => now,
      runGit: async () => "c".repeat(40),
    })
    try {
      // 1. One-shot consumed on unchanged condition withdraws its lingering native automation immediately.
      const m: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        schedules: [onceRule("sch_cond", "in 1 minute", { conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] })],
      })
      const condID = m.schedules[0]!.automationID!
      const condArgs = tickArgs(h, condID)
      now += 60_000
      const waiting = await h.callTool("codenomad_mission_tick", condArgs, m.sessionID!, condID)
      assert.deepEqual(waiting, { outcome: "waiting", reason: "conditions-unchanged" })
      assert.equal(h.automations.has(condID), false)
      const afterCond = storedDoc(h, m)
      assert.equal(afterCond.schedules[0]!.automationID, undefined)
      assert.equal(afterCond.schedules[0]!.lastTickAt, now)
      assert.equal(afterCond.schedules[0]!.checkpoints![0]!.fingerprint, "c".repeat(40))
      assert.deepEqual(
        await h.callTool("codenomad_mission_tick", condArgs, m.sessionID!, condID),
        { outcome: "skipped", reason: "already-consumed" },
      )

      // 2. Sibling edit while a deferred one-shot is waiting withdraws lingering native row without breaking deferred binding.
      const root: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        schedules: [{ id: "sch_root", name: "Root", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }],
      })
      const child: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        parentID: root.id,
        schedules: [onceRule("sch_def", "in 1 minute")],
      })
      const defID = child.schedules[0]!.automationID!
      const defArgs = tickArgs(h, defID)
      await suspendCalendar(h, root.id)
      now += 60_000
      const deferred = await h.callTool("codenomad_mission_tick", defArgs, child.sessionID!, defID)
      assert.deepEqual(deferred, { outcome: "waiting", reason: "calendar-suspended" })

      // Even if OpenCode still retained the fired native row, a sibling edit withdraws it while preserving deferredTicks & automationID.
      assert.equal(h.automations.has(defID), true)
      await h.callRpc("update", {
        missionID: child.id,
        schedules: [
          storedDoc(h, child).schedules[0]!,
          { id: "sch_sibling", name: "Sibling", kind: "mission", enabled: true, trigger: { type: "every", every: "2 hours" } },
        ],
      })
      assert.equal(h.automations.has(defID), false)
      const childAfterEdit = storedDoc(h, child)
      assert.equal(childAfterEdit.deferredTicks?.length, 1)
      assert.equal(childAfterEdit.schedules[0]!.automationID, defID)

      // 3. Explicit deletion of a one-shot withdraws its native automation and rejects late ticks.
      const removable: MissionDocV3 = await h.callRpc("create", {
        ...brief,
        schedules: [onceRule("sch_del", "in 5 minutes")],
      })
      const delID = removable.schedules[0]!.automationID!
      const delArgs = tickArgs(h, delID)
      const removed: MissionDocV3 = await h.callRpc("update", {
        missionID: removable.id,
        expectedRevision: removable.revision,
        schedules: [],
      })
      assert.equal(removed.status, "draft")
      assert.equal(removed.schedules.length, 0)
      assert.equal(h.automations.has(delID), false)
      now += 300_000
      const late = await h.callTool("codenomad_mission_tick", delArgs, removable.sessionID!, delID)
      assert.deepEqual(late, { outcome: "skipped", reason: "unverified-cadence" })
      assert.equal(storedDoc(h, removable).launches, 0)
    } finally { await h.dispose() }
  })

  it("events: returns unread and preserves prior checkpoints when aborted during condition evaluation", async () => {
    const controller = new AbortController()
    const prior = [{ key: "k", kind: "branch-commits" as const, fingerprint: "0".repeat(40), updatedAt: 100 }]
    const result = await evaluateConditions(
      [{ kind: "branch-commits", ref: "refs/heads/main" }],
      "/repo/demo",
      prior,
      {
        runGit: async () => {
          controller.abort(new Error("unloaded"))
          return "f".repeat(40)
        },
        now: () => 200,
      },
      controller.signal,
    )
    assert.equal(result.status, "unread")
    assert.deepEqual(result.checkpoints, prior)
  })

  for (const nativeStatus of ["done", "paused"] as const) {
    it(`recovered past relative deadline (${nativeStatus}): preserves automationID for in-flight tick and allows retirement without ghost rules`, async () => {
      let now = 1_760_000_000_000
      const due = now + 60_000
      const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
      try {
        // 1. Standalone Mission: unpersisted oneShotDueAt + past done/paused native row -> sync recovers oneShotDueAt
        // while keeping automationID so an in-flight tick still passes assertTickSource and admits once.
        const standalone: MissionDocV3 = await h.callRpc("create", {
          ...brief,
          schedules: [onceRule("sch_rel_solo", "in 1 minute")],
        })
        const soloID = standalone.schedules[0]!.automationID!
        const soloArgs = tickArgs(h, soloID)
        const soloDoc = storedDoc(h, standalone)
        writeStoredDoc(h, {
          ...soloDoc,
          schedules: [{ ...soloDoc.schedules[0]!, oneShotDueAt: undefined }],
        })

        // 2. Child Mission: same unpersisted oneShotDueAt + past done/paused native row with no in-flight tick ->
        // sync keeps automationID so reconcileCalendarLink / retireElapsed retires it cleanly instead of leaving a ghost rule.
        const parent: MissionDocV3 = await h.callRpc("create", brief)
        const child: MissionDocV3 = await h.callRpc("create", {
          ...brief,
          parentID: parent.id,
          schedules: [onceRule("sch_rel_child", "in 1 minute")],
        })
        const childID = child.schedules[0]!.automationID!
        const childDoc = storedDoc(h, child)
        writeStoredDoc(h, {
          ...childDoc,
          schedules: [{ ...childDoc.schedules[0]!, oneShotDueAt: undefined }],
        })

        now = due + 1_000
        Object.assign(h.automations.get(soloID)!, { status: nativeStatus, nextDueAt: DateTime.makeUnsafe(due) })
        Object.assign(h.automations.get(childID)!, { status: nativeStatus, nextDueAt: DateTime.makeUnsafe(due) })

        const store = new MissionStoreV3(
          {
            get: key => Effect.runPromise(h.ctx.storage.get(key)),
            set: (key, value) => Effect.runPromise(h.ctx.storage.set(key, value)),
            remove: key => Effect.runPromise(h.ctx.storage.remove(key)),
            scan: opts => Effect.runPromise(h.ctx.storage.scan(opts)),
          },
          h.ctx.location.project.id,
          h.ctx.location.project.canonical,
          () => now,
        )
        const runtime = new MissionRuntimeV3(h.ctx, store, { driver: "mission", now: () => now })
        await runtime.reconcileStartup()

        // Both inactive native rows were withdrawn.
        assert.equal(h.automations.has(soloID), false)
        assert.equal(h.automations.has(childID), false)

        // Standalone recovered oneShotDueAt and kept automationID so its in-flight tick authenticates and fires once.
        const syncedSolo = storedDoc(h, standalone)
        assert.equal(syncedSolo.status, "idle")
        assert.equal(syncedSolo.schedules[0]!.oneShotDueAt, due)
        assert.equal(syncedSolo.schedules[0]!.automationID, soloID)
        const fired = await h.callTool("codenomad_mission_tick", soloArgs, standalone.sessionID!, soloID)
        assert.equal(fired.outcome, "fired")
        assert.equal(storedDoc(h, standalone).launches, 1)

        // Child had no in-flight tick -> retired cleanly with no ghost rule and parent link updated to failed.
        const retiredChild = storedDoc(h, child)
        assert.equal(retiredChild.status, "failed")
        assert.equal(retiredChild.schedules[0]!.enabled, false)
        assert.equal(retiredChild.schedules[0]!.automationID, undefined)
        assert.equal(retiredChild.schedules[0]!.oneShotDueAt, due)
        assert.equal(retiredChild.schedules[0]!.lastOutcome, "skipped")
        assert.equal(storedDoc(h, parent).nodes[0]!.status, "failed")
      } finally { await h.dispose() }
    })
  }
})
