import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { missionDocKey, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, harnessStore } from "./test-harness"

const brief = {
  title: "Daily", objective: "Check changes",
  schedules: [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }],
}

for (const mode of ["paused", "pause after refusal", "pause after clear", "read unavailable", "command refused", "idle after refusal", "normal"]) {
  it(`manual start isolates the new pass from the previous Goal (${mode})`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    let starting = false
    const h = await createMockPluginHarness({
      autonomous: false, skipStartupReconcile: true, now,
      failGoalRead: () => starting && mode === "read unavailable",
      failGoalCommand: () => starting && (mode === "command refused" || mode.includes("after")),
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { ...brief, start: false })
      const store = harnessStore(h, m)
      const sid = m.sessionID!
      const previous = {
        id: "previous", objective: "Previous work", rounds: 1, maxRounds: 20, boot: "boot_1", updatedAt: now(),
        ...(mode === "paused" ? { status: "paused" as const, reason: "Paused by the user" } : { status: "complete" as const }),
      }
      h.goals.set(sid, previous)
      const key = missionDocKey(store.projectToken, m.id)
      const stored = h.storageData.get(key)
      assert.ok(stored && typeof stored === "object" && !Array.isArray(stored))
      h.storageData.set(key, {
        ...stored, status: "idle", launches: 1,
        runs: [{ id: "prior", trigger: "schedule", scheduleID: "daily", status: "completed", startedAt: clock - 10, endedAt: clock }],
        goal: { goalID: previous.id, status: previous.status, restartResumes: 1, updatedAt: clock },
      })
      starting = true
      await h.callRpc("control", { missionID: m.id, action: "start" })
      starting = false
      const started = (await store.get(m.id))!
      assert.equal(started.status, "running")
      assert.equal(started.runs.length, 2)
      assert.equal(started.runs[1]?.trigger, "manual")
      if (mode !== "normal") {
        assert.equal(started.goal?.armingPreviousID, previous.id)
        assert.equal(started.goal?.restartResumes, 0)
        assert.equal(started.goal?.goalID, undefined)
        assert.deepEqual(h.goals.get(sid), previous)
        const runtime = new MissionRuntimeV3(h.ctx, store, { now })
        await runtime.handleGoalChanged(sid, previous)
        assert.equal((await store.get(m.id))?.goal?.armingPreviousID, previous.id)
        if (mode === "idle after refusal") {
          h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
          await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
          assert.equal((await store.get(m.id))?.runs.at(-1)?.status, "completed")
          assert.deepEqual(h.goals.get(sid), previous)
          return
        }
        if (mode.startsWith("pause")) {
          if (mode === "paused") await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
          if (mode === "pause after clear") {
            h.goals.set(sid, null)
            await runtime.handleGoalChanged(sid, null)
          }
          await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
          const paused = { ...previous, status: "paused" as const, reason: "Paused by the user" }
          h.goals.set(sid, paused)
          await assert.rejects(h.callRpc("control", { missionID: m.id, action: "resume" }),
            (error: any) => error?.data?.code === "conflict")
          assert.equal((await store.get(m.id))?.status, "paused")
          assert.deepEqual(h.goals.get(sid), paused)
          assert.equal(h.commands.some(c => c.text === "resume"), false)
          h.goals.set(sid, null)
          await h.callRpc("control", { missionID: m.id, action: "resume" })
        } else {
          await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
        }
      }
      const current = (await store.get(m.id))!
      assert.equal(current.status, "running")
      assert.equal(current.runs.at(-1)?.id, started.runs[1]?.id)
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.notEqual(current.goal?.goalID, previous.id)
      assert.equal(current.goal?.goalID, h.goals.get(sid)?.id)
    } finally { await h.dispose() }
  })
}

it("Resume continues the paused pass and its own Goal", async () => {
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true })
  try {
    const m: MissionDocV3 = await h.callRpc("create", { ...brief, start: true })
    const goal = h.goals.get(m.sessionID!)!
    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    assert.equal(h.goals.get(m.sessionID!)?.status, "paused")
    await assert.rejects(h.callRpc("control", { missionID: m.id, action: "start" }),
      (error: any) => error?.data?.code === "conflict")
    const { mission } = await h.callRpc("control", { missionID: m.id, action: "resume" })
    assert.equal(mission.runs.at(-1).id, m.runs[0]!.id)
    assert.equal(h.goals.get(m.sessionID!)?.id, goal.id)
    assert.equal(h.goals.get(m.sessionID!)?.status, "active")
  } finally { await h.dispose() }
})

for (const reason of ["Paused by the user", MISSION_GOAL_RESTART_REASON]) {
  it(`isolates a pre-existing paused Goal on an adopted session without armingPreviousID (${reason})`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
    try {
      const sid = "ses_adopted_paused"
      h.sessions.set(sid, { id: sid, title: "User session", projectID: "prj_demo" })
      const foreign = {
        id: "user_paused", objective: "User work", status: "paused" as const,
        reason, rounds: 1, maxRounds: 20, boot: "boot_1", updatedAt: now(),
      }
      h.goals.set(sid, foreign)
      const m: MissionDocV3 = await h.callRpc("create", { title: "Adopt", objective: "Inspect", sessionID: sid, start: true })
      const store = harnessStore(h, m)
      assert.equal(m.status, "running")
      assert.equal(m.goal, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.length, 0)
      assert.equal(h.prompts.length, 1)

      const runtime = new MissionRuntimeV3(h.ctx, store, { now })
      await runtime.handleGoalChanged(sid, foreign)
      await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
      assert.equal((await store.get(m.id))?.goal, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.length, 0)

      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      assert.equal((await store.get(m.id))?.goal, undefined)
      await assert.rejects(h.callRpc("control", { missionID: m.id, action: "resume" }),
        (error: any) => error?.data?.code === "conflict")
      assert.equal((await store.get(m.id))?.status, "paused")
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.length, 0)

      h.goals.set(sid, null)
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      const resumed = (await store.get(m.id))!
      assert.equal(resumed.status, "running")
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.notEqual(resumed.goal?.goalID, foreign.id)
      assert.equal(resumed.goal?.goalID, h.goals.get(sid)?.id)
    } finally { await h.dispose() }
  })
}

for (const trigger of ["manual", "schedule"] as const) for (const reason of ["Paused by the user", MISSION_GOAL_RESTART_REASON]) {
  it(`isolates a foreign paused Goal after a prior pass cleared its Goal (${trigger}, ${reason})`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { ...brief, start: false })
      const store = harnessStore(h, m)
      const sid = m.sessionID!
      const key = missionDocKey(store.projectToken, m.id)
      const stored = h.storageData.get(key)
      assert.ok(stored && typeof stored === "object" && !Array.isArray(stored))
      // Pass 1 cleared its Goal (goalID: undefined), leaving no armingPreviousID for pass 2.
      h.storageData.set(key, {
        ...stored, status: "idle", launches: 1,
        runs: [{ id: "prior", trigger: "schedule", scheduleID: "daily", status: "completed", startedAt: clock - 10, endedAt: clock }],
        goal: { restartResumes: 3, updatedAt: clock },
      })
      const foreign = {
        id: "foreign_paused", objective: "User work", status: "paused" as const,
        reason, rounds: 2, maxRounds: 20, boot: "boot_2", updatedAt: now(),
      }
      h.goals.set(sid, foreign)
      if (trigger === "manual") {
        await h.callRpc("control", { missionID: m.id, action: "start" })
      } else {
        clock += 86_400_000
        const res = await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "daily" }, sid, m.schedules[0]!.automationID)
        assert.equal(res.outcome, "fired")
      }
      assert.equal(h.commands.length, 0)
      assert.deepEqual(h.goals.get(sid), foreign)

      // While the new pass is busy, foreign pause events (including restart pauses) must not resume or fail it.
      h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()) }
      const runtime = new MissionRuntimeV3(h.ctx, store, { now })
      await runtime.handleGoalChanged(sid, foreign)
      await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
      const running = (await store.get(m.id))!
      assert.equal(running.status, "running")
      assert.equal(running.goal?.goalID, undefined)
      assert.equal(h.commands.length, 0)
      assert.deepEqual(h.goals.get(sid), foreign)

      // Once the scheduled pass genuinely becomes idle after launch, it settles without clearing the foreign Goal.
      h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      const settled = (await store.get(m.id))!
      assert.equal(settled.status, "idle")
      assert.equal(settled.runs.at(-1)?.status, "failed")
      assert.equal(settled.goal?.goalID, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.length, 0)
    } finally { await h.dispose() }
  })
}

it("does not bind a pre-existing completed Goal on an unarmed pass without armingPreviousID", async () => {
  let clock = 1_760_000_000_000
  const now = () => ++clock
  let refuse = false
  const h = await createMockPluginHarness({
    autonomous: false, skipStartupReconcile: true, now,
    failGoalCommand: () => refuse,
  })
  try {
    const sid = "ses_adopted_complete"
    h.sessions.set(sid, { id: sid, title: "User session", projectID: "prj_demo" })
    const prior = {
      id: "prior_complete", objective: "Old user work", status: "complete" as const,
      rounds: 3, maxRounds: 20, boot: "boot_1", updatedAt: now(),
    }
    h.goals.set(sid, prior)
    const m: MissionDocV3 = await h.callRpc("create", { ...brief, sessionID: sid, start: false })
    const store = harnessStore(h, m)
    refuse = true
    await h.callRpc("control", { missionID: m.id, action: "start" })
    refuse = false
    assert.equal((await store.get(m.id))?.goal, undefined)

    const runtime = new MissionRuntimeV3(h.ctx, store, { now })
    await runtime.handleGoalChanged(sid, prior)
    assert.equal((await store.get(m.id))?.goal, undefined)

    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    assert.equal((await store.get(m.id))?.goal, undefined)
    await h.callRpc("control", { missionID: m.id, action: "resume" })
    const resumed = (await store.get(m.id))!
    assert.equal(resumed.status, "running")
    assert.equal(h.goals.get(sid)?.status, "active")
    assert.notEqual(resumed.goal?.goalID, prior.id)
  } finally { await h.dispose() }
})

for (const when of ["before pause", "before resume", "while arming"] as const) {
  for (const reason of ["Paused by the user", MISSION_GOAL_RESTART_REASON]) {
    it(`does not bind or resume a different paused Goal (${when}, ${reason})`, async () => {
      let clock = 1_760_000_000_000
      const now = () => ++clock
      const h = await createMockPluginHarness({
        autonomous: false, skipStartupReconcile: true, now,
        deferGoalCommand: when === "while arming",
      })
      try {
        const m: MissionDocV3 = await h.callRpc("create", { title: "Active", objective: "Work", start: true })
        const store = harnessStore(h, m)
        const sid = m.sessionID!
        const runtime = new MissionRuntimeV3(h.ctx, store, { now })
        const foreign = {
          id: "foreign_paused", objective: "Manual goal", status: "paused" as const,
          reason, rounds: 1, maxRounds: 20, boot: "boot_2", updatedAt: now(),
        }
        const beforeEvents = h.commands.length
        if (when === "before pause" || when === "while arming") {
          h.goals.set(sid, foreign)
          await runtime.handleGoalChanged(sid, foreign)
          await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
          assert.equal(h.commands.slice(beforeEvents).some(c => c.text === "resume"), false)
          assert.notEqual((await store.get(m.id))?.goal?.goalID, foreign.id)
          assert.deepEqual(h.goals.get(sid), foreign)
          await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
        } else {
          await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
          h.goals.set(sid, foreign)
          await runtime.handleGoalChanged(sid, foreign)
          await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
        }
        const pausedDoc = (await store.get(m.id))!
        assert.equal(pausedDoc.status, "paused")
        assert.notEqual(pausedDoc.goal?.goalID, foreign.id)
        const before = h.commands.length
        await assert.rejects(h.callRpc("control", { missionID: m.id, action: "resume" }),
          (error: any) => error?.data?.code === "conflict")
        assert.equal((await store.get(m.id))?.status, "paused")
        assert.deepEqual(h.goals.get(sid), foreign)
        assert.equal(h.commands.slice(before).some(c => c.text === "resume"), false)

        if (when !== "while arming") {
          h.goals.set(sid, null)
          await h.callRpc("control", { missionID: m.id, action: "resume" })
          const resumed = (await store.get(m.id))!
          assert.equal(resumed.status, "running")
          assert.equal(h.goals.get(sid)?.status, "active")
          assert.notEqual(resumed.goal?.goalID, foreign.id)
        }
      } finally { await h.dispose() }
    })
  }
}

for (const bound of [false, true]) {
  it(`paused Mission ignores a foreign Goal transitioning active to paused (bound: ${bound})`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    let refuse = false
    const h = await createMockPluginHarness({
      autonomous: false, skipStartupReconcile: true, now,
      failGoalCommand: () => refuse,
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { ...brief, start: false })
      const store = harnessStore(h, m)
      const sid = m.sessionID!
      refuse = !bound
      await h.callRpc("control", { missionID: m.id, action: "start" })
      refuse = false
      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      const pausedBefore = (await store.get(m.id))!
      assert.equal(pausedBefore.status, "paused")

      const runtime = new MissionRuntimeV3(h.ctx, store, { now })
      const foreignActive = {
        id: "foreign_manual", objective: "User goal", status: "active" as const,
        rounds: 0, maxRounds: 20, boot: "boot_1", updatedAt: now(),
      }
      h.goals.set(sid, foreignActive)
      await runtime.handleGoalChanged(sid, foreignActive)
      assert.notEqual((await store.get(m.id))?.goal?.goalID, foreignActive.id)

      const foreignPaused = { ...foreignActive, status: "paused" as const, reason: "Paused by the user", updatedAt: now() }
      h.goals.set(sid, foreignPaused)
      await runtime.handleGoalChanged(sid, foreignPaused)
      assert.notEqual((await store.get(m.id))?.goal?.goalID, foreignPaused.id)

      const before = h.commands.length
      await assert.rejects(h.callRpc("control", { missionID: m.id, action: "resume" }),
        (error: any) => error?.data?.code === "conflict")
      assert.equal((await store.get(m.id))?.status, "paused")
      assert.deepEqual(h.goals.get(sid), foreignPaused)
      assert.equal(h.commands.slice(before).some(c => c.text === "resume"), false)
    } finally { await h.dispose() }
  })
}

it("pausing while a queued /goal resume is still pending still allows resuming its own Goal", async () => {
  let clock = 1_760_000_000_000
  const now = () => ++clock
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const m: MissionDocV3 = await h.callRpc("create", { ...brief, start: true })
    const store = harnessStore(h, m)
    const sid = m.sessionID!
    const own = h.goals.get(sid)!
    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    const paused = h.goals.get(sid)!
    assert.equal(paused.id, own.id)
    assert.equal(paused.status, "paused")

    // Queue /goal resume without immediately flipping the native Goal to active.
    const realCommand = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof realCommand>[0]) =>
        input.text === "resume" ? Effect.sync(() => { h.commands.push(input) }) : realCommand(input),
    })
    await h.callRpc("control", { missionID: m.id, action: "resume" })
    const queuing = (await store.get(m.id))!
    assert.equal(queuing.status, "running")
    assert.equal(queuing.goal?.goalID, own.id)
    assert.ok(queuing.goal?.armingAt !== undefined)

    // Pausing before the queued resume executes must snapshot the own paused Goal and clear armingAt.
    Object.assign(h.ctx.session, { command: realCommand })
    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    const repaused = (await store.get(m.id))!
    assert.equal(repaused.status, "paused")
    assert.equal(repaused.goal?.goalID, own.id)
    assert.equal(repaused.goal?.armingAt, undefined)

    // Subsequent resume must succeed on the Mission's own Goal.
    await h.callRpc("control", { missionID: m.id, action: "resume" })
    const resumed = (await store.get(m.id))!
    assert.equal(resumed.status, "running")
    assert.equal(resumed.goal?.goalID, own.id)
    assert.equal(h.goals.get(sid)?.id, own.id)
    assert.equal(h.goals.get(sid)?.status, "active")
  } finally { await h.dispose() }
})

for (const mode of ["bound", "arming"] as const) {
  it(`scheduled pass waits for idle before settling on a foreign restart pause (${mode})`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    const h = await createMockPluginHarness({
      autonomous: false, skipStartupReconcile: true, now,
      deferGoalCommand: mode === "arming",
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { ...brief, start: true })
      const store = harnessStore(h, m)
      const sid = m.sessionID!
      const ownID = m.goal?.goalID
      const foreign = {
        id: "foreign_restart", objective: "Manual goal", status: "paused" as const,
        reason: MISSION_GOAL_RESTART_REASON, rounds: 1, maxRounds: 20, boot: "boot_2", updatedAt: now(),
      }
      h.goals.set(sid, foreign)
      h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()) }
      const before = h.commands.length
      const runtime = new MissionRuntimeV3(h.ctx, store, { now })
      await runtime.handleGoalChanged(sid, foreign)
      await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
      const stillRunning = (await store.get(m.id))!
      assert.equal(stillRunning.status, "running")
      assert.equal(stillRunning.goal?.goalID, ownID)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.deepEqual(h.commands.slice(before), [])

      h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      const settled = (await store.get(m.id))!
      assert.equal(settled.status, "idle")
      assert.equal(settled.runs.at(-1)?.status, "failed")
      assert.equal(settled.goal?.goalID, ownID)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.deepEqual(h.commands.slice(before), [])
    } finally { await h.dispose() }
  })
}

for (const state of ["bound", "arming", "previous"] as const) {
  it(`does not pause, adopt, or resume onto a foreign active Goal (${state})`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    let starting = false
    const h = await createMockPluginHarness({
      autonomous: false, skipStartupReconcile: true, now,
      deferGoalCommand: state === "arming",
      failGoalCommand: () => starting && state === "previous",
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { title: "Work", objective: "Finish", start: state !== "previous" })
      const store = harnessStore(h, m)
      const sid = m.sessionID!
      const foreign = {
        id: state === "previous" ? "previous_goal" : "foreign_active",
        objective: "Manual active goal", status: "active" as const,
        rounds: 1, maxRounds: 20, boot: "boot_1", updatedAt: now(),
      }
      if (state === "previous") {
        const key = missionDocKey(store.projectToken, m.id)
        const stored = h.storageData.get(key)
        assert.ok(stored && typeof stored === "object" && !Array.isArray(stored))
        h.storageData.set(key, {
          ...stored, status: "idle", launches: 1,
          runs: [{ id: "prior", trigger: "manual", status: "completed", startedAt: clock - 10, endedAt: clock }],
          goal: { goalID: foreign.id, status: "complete", restartResumes: 0, updatedAt: clock },
        })
        h.goals.set(sid, foreign)
        starting = true
        await h.callRpc("control", { missionID: m.id, action: "start" })
        starting = false
      } else {
        h.goals.set(sid, foreign)
      }

      const before = h.commands.length
      const runtime = new MissionRuntimeV3(h.ctx, store, { now })
      await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
      const afterReconcile = (await store.get(m.id))!
      assert.notEqual(afterReconcile.goal?.goalID, foreign.id)
      if (state === "arming") assert.ok(afterReconcile.goal?.armingAt !== undefined)
      if (state === "previous") assert.equal(afterReconcile.goal?.armingPreviousID, foreign.id)

      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.slice(before).some(c => c.text === "pause"), false)
      assert.notEqual((await store.get(m.id))?.goal?.goalID, foreign.id)

      await h.callRpc("control", { missionID: m.id, action: "resume" })
      assert.equal((await store.get(m.id))?.status, "running")
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.notEqual((await store.get(m.id))?.goal?.goalID, foreign.id)
      assert.equal(h.commands.slice(before).length, 0)
    } finally { await h.dispose() }
  })
}

for (const status of ["active", "paused"] as const) {
  it(`unarmed paused Mission isolates a foreign ${status} Goal on Resume`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    let refuse = false
    const h = await createMockPluginHarness({
      autonomous: false, skipStartupReconcile: true, now,
      failGoalCommand: () => refuse,
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { title: "Work", objective: "Finish", start: false })
      const store = harnessStore(h, m)
      const sid = m.sessionID!
      refuse = true
      await h.callRpc("control", { missionID: m.id, action: "start" })
      refuse = false
      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      const before = h.commands.length
      const foreign = {
        id: `foreign_${status}`, objective: "Manual goal", status,
        ...(status === "paused" ? { reason: "Paused by the user" } : {}),
        rounds: 0, maxRounds: 20, boot: "boot_1", updatedAt: now(),
      }
      h.goals.set(sid, foreign)
      if (status === "paused") {
        await assert.rejects(h.callRpc("control", { missionID: m.id, action: "resume" }),
          (error: any) => error?.data?.code === "conflict")
        assert.equal((await store.get(m.id))?.status, "paused")
      } else {
        await h.callRpc("control", { missionID: m.id, action: "resume" })
        assert.equal((await store.get(m.id))?.status, "running")
      }
      assert.equal((await store.get(m.id))?.goal, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.slice(before).length, 0)
    } finally { await h.dispose() }
  })
}

it("idle Mission does not pause or adopt a foreign Goal on events, pause, or stop", async () => {
  let clock = 1_760_000_000_000
  const now = () => ++clock
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const sid = "ses_idle_adopted"
    h.sessions.set(sid, { id: sid, title: "User session", projectID: "prj_demo" })
    const m: MissionDocV3 = await h.callRpc("create", { ...brief, sessionID: sid, start: false })
    const store = harnessStore(h, m)
    const foreignActive = {
      id: "user_active", objective: "User work", status: "active" as const,
      rounds: 0, maxRounds: 20, boot: "boot_1", updatedAt: now(),
    }
    h.goals.set(sid, foreignActive)
    const runtime = new MissionRuntimeV3(h.ctx, store, { now })
    await runtime.handleGoalChanged(sid, foreignActive)
    assert.equal((await store.get(m.id))?.goal, undefined)

    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    assert.equal((await store.get(m.id))?.status, "paused")
    assert.equal((await store.get(m.id))?.goal, undefined)
    assert.deepEqual(h.goals.get(sid), foreignActive)
    assert.equal(h.commands.length, 0)

    const foreignPaused = { ...foreignActive, status: "paused" as const, reason: "Paused by the user", updatedAt: now() }
    h.goals.set(sid, foreignPaused)
    await runtime.handleGoalChanged(sid, foreignPaused)
    assert.equal((await store.get(m.id))?.goal, undefined)

    await h.callRpc("control", { missionID: m.id, action: "stop" })
    assert.equal((await store.get(m.id))?.status, "stopped")
    assert.equal((await store.get(m.id))?.goal, undefined)
    assert.deepEqual(h.goals.get(sid), foreignPaused)
    assert.equal(h.commands.length, 0)
  } finally { await h.dispose() }
})

it("unarmed running pass does not adopt or pause a foreign active Goal started after admission", async () => {
  let clock = 1_760_000_000_000
  const now = () => ++clock
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const sid = "ses_adopted_later_active"
    h.sessions.set(sid, { id: sid, title: "User session", projectID: "prj_demo" })
    const prePaused = {
      id: "user_goal", objective: "User work", status: "paused" as const,
      reason: "Paused by the user", rounds: 1, maxRounds: 20, boot: "boot_1", updatedAt: now(),
    }
    h.goals.set(sid, prePaused)
    const m: MissionDocV3 = await h.callRpc("create", { title: "Adopt", objective: "Inspect", sessionID: sid, start: true })
    const store = harnessStore(h, m)
    assert.equal(m.goal, undefined)

    // User manually resumes their own Goal after the Mission started unarmed.
    const userActive = { ...prePaused, status: "active" as const, reason: undefined, updatedAt: now() }
    h.goals.set(sid, userActive)
    const runtime = new MissionRuntimeV3(h.ctx, store, { now })
    await runtime.handleGoalChanged(sid, userActive)
    await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
    assert.equal((await store.get(m.id))?.goal, undefined)

    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    assert.equal((await store.get(m.id))?.goal, undefined)
    assert.deepEqual(h.goals.get(sid), userActive)
    assert.equal(h.commands.length, 0)

    await h.callRpc("control", { missionID: m.id, action: "resume" })
    assert.equal((await store.get(m.id))?.status, "running")
    assert.equal((await store.get(m.id))?.goal, undefined)
    assert.deepEqual(h.goals.get(sid), userActive)
    assert.equal(h.commands.length, 0)
  } finally { await h.dispose() }
})

for (const status of ["active", "paused"] as const) {
  it(`shell pass does not pause or adopt a foreign Goal on pause or stop (${status})`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    let started!: () => void
    const shellStarted = new Promise<void>(resolve => { started = resolve })
    let release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    const h = await createMockPluginHarness({
      autonomous: false, skipStartupReconcile: true, now,
      runShell: async () => { started(); await gate; return { exitCode: 0, output: "ok" } },
    })
    try {
      const sid = `ses_shell_${status}`
      h.sessions.set(sid, { id: sid, title: "Shell session", projectID: "prj_demo" })
      const m: MissionDocV3 = await h.callRpc("create", {
        title: "Shell", objective: "Run command", sessionID: sid, start: false,
        schedules: [{
          id: "sch_shell", name: "Shell", kind: "shell", enabled: true, command: "echo ok",
          trigger: { type: "every", every: "5 minutes" },
        }],
      })
      const store = harnessStore(h, m)
      const tick = h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sch_shell" }, sid, m.schedules[0]!.automationID)
      await shellStarted
      const foreign = {
        id: "user_goal", objective: "User work", status,
        ...(status === "paused" ? { reason: "Paused by the user" } : {}),
        rounds: 1, maxRounds: 20, boot: "boot_1", updatedAt: now(),
      }
      h.goals.set(sid, foreign)
      const runtime = new MissionRuntimeV3(h.ctx, store, { now })
      await runtime.handleGoalChanged(sid, foreign)
      assert.equal((await store.get(m.id))?.goal, undefined)

      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      assert.equal((await store.get(m.id))?.goal, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.length, 0)

      await h.callRpc("control", { missionID: m.id, action: "stop" })
      assert.equal((await store.get(m.id))?.goal, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.length, 0)

      release()
      await tick
    } finally { release?.(); await h.dispose() }
  })
}

for (const variant of [
  { status: "active" as const, label: "active" },
  { status: "paused" as const, reason: "Paused by the user", label: "user paused" },
  { status: "paused" as const, reason: MISSION_GOAL_RESTART_REASON, label: "restart paused" },
]) {
  it(`does not bind, pause, or resume a same-objective Goal that differs from observedID (${variant.label})`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now, deferGoalCommand: true })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { title: "Work", objective: "Finish", start: true })
      const store = harnessStore(h, m)
      const sid = m.sessionID!
      const objective = h.commands[0]!.text
      const key = missionDocKey(store.projectToken, m.id)
      const stored = h.storageData.get(key) as Record<string, any>
      const { armingID: _armingID, ...storedGoal } = stored.goal
      h.storageData.set(key, {
        ...stored,
        goal: { ...storedGoal, observedID: "own_observed" },
      })
      const foreign = {
        id: "foreign_same_text", objective, status: variant.status,
        ...(variant.reason ? { reason: variant.reason } : {}),
        rounds: 0, maxRounds: 20, boot: "boot_1", updatedAt: now(),
      }
      h.goals.set(sid, foreign)

      const before = h.commands.length
      const runtime = new MissionRuntimeV3(h.ctx, store, { now })
      await runtime.handleGoalChanged(sid, foreign)
      await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
      assert.equal((await store.get(m.id))?.goal?.goalID, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.slice(before).some(c => c.text === "resume"), false)

      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.slice(before).some(c => c.text === "pause"), false)
      assert.equal((await store.get(m.id))?.goal?.goalID, undefined)

      if (variant.status === "paused") {
        await assert.rejects(h.callRpc("control", { missionID: m.id, action: "resume" }),
          (error: any) => error?.data?.code === "conflict")
        assert.equal((await store.get(m.id))?.status, "paused")
      } else {
        await h.callRpc("control", { missionID: m.id, action: "resume" })
        assert.equal((await store.get(m.id))?.status, "running")
      }
      assert.equal((await store.get(m.id))?.goal?.goalID, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.slice(before).some(c => c.text === "resume"), false)
    } finally { await h.dispose() }
  })
}

it("pausing an idle scheduled Mission (graceful or forced) does not pause an adopted pre-existing active Goal", async () => {
  let clock = 1_760_000_000_000
  const now = () => ++clock
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const sid = "ses_idle_adopted_active"
    h.sessions.set(sid, { id: sid, title: "Existing", projectID: "prj_demo" })
    const existing = {
      id: "pre_active", objective: "Existing active goal", status: "active" as const,
      rounds: 2, maxRounds: 20, boot: "boot_1", updatedAt: clock - 1_000,
    }
    h.goals.set(sid, existing)
    const m: MissionDocV3 = await h.callRpc("create", { ...brief, sessionID: sid, start: true })
    const store = harnessStore(h, m)
    assert.equal(m.goal?.goalID, existing.id)

    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sid)
    assert.equal((await store.get(m.id))?.status, "idle")
    assert.deepEqual(h.goals.get(sid), existing)

    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    assert.equal((await store.get(m.id))?.status, "paused")
    assert.deepEqual(h.goals.get(sid), existing)
    assert.equal(h.commands.length, 0)

    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: false })
    assert.equal((await store.get(m.id))?.status, "paused")
    assert.deepEqual(h.goals.get(sid), existing)
    assert.equal(h.commands.length, 0)
  } finally { await h.dispose() }
})

for (const status of ["active", "paused"] as const) {
  it(`confirmGoalClear does not adopt a foreign replacement Goal (${status})`, async () => {
    let clock = 1_760_000_000_000
    const now = () => ++clock
    const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { ...brief, start: false })
      const store = harnessStore(h, m)
      const sid = m.sessionID!
      const key = missionDocKey(store.projectToken, m.id)
      const stored = h.storageData.get(key)
      assert.ok(stored && typeof stored === "object" && !Array.isArray(stored))
      h.storageData.set(key, {
        ...stored, status: "idle", launches: 1,
        runs: [{ id: "prior", trigger: "schedule", scheduleID: "daily", status: "completed", startedAt: clock - 10, endedAt: clock }],
        goal: { goalID: "own_1", status: "active", issued: true, restartResumes: 0, updatedAt: clock },
        pendingGoalClear: { sessionID: sid, goalID: "own_1" },
      })
      const foreign = {
        id: "foreign_1", objective: "User work", status,
        ...(status === "paused" ? { reason: "Paused by the user" } : {}),
        rounds: 1, maxRounds: 20, boot: "boot_1", updatedAt: now(),
      }
      h.goals.set(sid, foreign)

      const runtime = new MissionRuntimeV3(h.ctx, store, { now })
      await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
      const cleaned = (await store.get(m.id))!
      assert.equal(cleaned.pendingGoalClear, undefined)
      assert.equal(cleaned.goal?.goalID, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)

      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      assert.equal((await store.get(m.id))?.goal?.goalID, undefined)
      assert.deepEqual(h.goals.get(sid), foreign)
      assert.equal(h.commands.length, 0)
    } finally { await h.dispose() }
  })
}

it("pause does not adopt a foreign paused Goal that replaced its own Goal before confirmation read", async () => {
  let clock = 1_760_000_000_000
  const now = () => ++clock
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const m: MissionDocV3 = await h.callRpc("create", { title: "Work", objective: "Finish", start: true })
    const store = harnessStore(h, m)
    const sid = m.sessionID!
    const foreign = {
      id: "foreign_replaced", objective: "User work", status: "paused" as const,
      reason: "Paused by the user", rounds: 1, maxRounds: 20, boot: "boot_1", updatedAt: now(),
    }
    const realCommand = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof realCommand>[0]) =>
        input.text === "pause"
          ? Effect.sync(() => { h.commands.push(input); h.goals.set(sid, foreign) })
          : realCommand(input),
    })

    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    Object.assign(h.ctx.session, { command: realCommand })
    const paused = (await store.get(m.id))!
    assert.equal(paused.status, "paused")
    assert.equal(paused.goal?.goalID, undefined)

    const before = h.commands.length
    await assert.rejects(h.callRpc("control", { missionID: m.id, action: "resume" }),
      (error: any) => error?.data?.code === "conflict")
    assert.equal((await store.get(m.id))?.status, "paused")
    assert.deepEqual(h.goals.get(sid), foreign)
    assert.equal(h.commands.slice(before).some(c => c.text === "resume"), false)

    h.goals.set(sid, null)
    await h.callRpc("control", { missionID: m.id, action: "resume" })
    const resumed = (await store.get(m.id))!
    assert.equal(resumed.status, "running")
    assert.notEqual(resumed.goal?.goalID, foreign.id)
    assert.equal(h.goals.get(sid)?.status, "active")
  } finally { await h.dispose() }
})

it("initial creation on an adopted session still adopts a pre-existing active Goal without clearing it on report", async () => {
  let clock = 1_760_000_000_000
  const now = () => ++clock
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const sid = "ses_adopted_active_inverse"
    h.sessions.set(sid, { id: sid, title: "Existing", projectID: "prj_demo" })
    const existing = {
      id: "pre_active", objective: "Existing active goal", status: "active" as const,
      rounds: 2, maxRounds: 20, boot: "boot_1", updatedAt: clock - 1_000,
    }
    h.goals.set(sid, existing)
    const m: MissionDocV3 = await h.callRpc("create", { title: "Adopt", objective: "Coordinate", sessionID: sid, start: true })
    const store = harnessStore(h, m)
    assert.equal(m.status, "running")
    assert.equal(m.goal?.goalID, existing.id)
    assert.equal(h.commands.length, 0)

    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    assert.equal(h.goals.get(sid)?.id, existing.id)
    assert.equal(h.goals.get(sid)?.status, "paused")

    await h.callRpc("control", { missionID: m.id, action: "resume" })
    assert.equal(h.goals.get(sid)?.id, existing.id)
    assert.equal(h.goals.get(sid)?.status, "active")

    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sid)
    assert.equal((await store.get(m.id))?.status, "completed")
    assert.equal(h.goals.get(sid)?.id, existing.id)
    assert.equal(h.commands.some(c => c.text === "clear"), false)
  } finally { await h.dispose() }
})

it("still resumes a migrated V2 running Mission without runs on restart pause", async () => {
  let clock = 1_760_000_000_000
  const now = () => ++clock
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
  try {
    const m: MissionDocV3 = await h.callRpc("create", { title: "Migrated", objective: "Finish", start: false })
    const store = harnessStore(h, m)
    const sid = m.sessionID!
    const key = missionDocKey(store.projectToken, m.id)
    const stored = h.storageData.get(key)
    assert.ok(stored && typeof stored === "object" && !Array.isArray(stored))
    h.storageData.set(key, { ...stored, status: "running", runs: [] })
    const paused = {
      id: "legacy_goal", objective: "Finish", status: "paused" as const,
      reason: MISSION_GOAL_RESTART_REASON, rounds: 1, maxRounds: 20, boot: "boot_prev", updatedAt: now(),
    }
    h.goals.set(sid, paused)
    const runtime = new MissionRuntimeV3(h.ctx, store, { now })
    await runtime.reconcileStartup({ missionIDs: [m.id], retryDelayMs: 0 })
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    assert.equal(h.goals.get(sid)?.status, "active")
  } finally { await h.dispose() }
})
