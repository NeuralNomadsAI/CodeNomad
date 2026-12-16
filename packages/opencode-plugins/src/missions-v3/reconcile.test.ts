import assert from "node:assert/strict"
import { describe, it } from "node:test"
import type { Goal } from "@opencode/schema/goal"
import { Deferred, Effect, type Schema } from "effect"
import { MISSION_GOAL_RESTART_REASON } from "./runtime"
import type { MissionDocV3 } from "./schema"
import { createMockPluginHarness, waitUntil, type MockHarness, type MockHarnessOptions } from "./test-harness"

const goalCommands = (h: MockHarness, sessionID: string | undefined) =>
  h.commands.filter(c => c.sessionID === sessionID && c.name === "goal")

async function seedMissions(
  specs: ReadonlyArray<{ title: string; start?: boolean }>,
): Promise<{ storageData: Map<string, Schema.Json>; missions: MissionDocV3[] }> {
  const storageData = new Map<string, Schema.Json>()
  const first = await createMockPluginHarness({ storageData })
  const missions: MissionDocV3[] = []
  try {
    for (const spec of specs) {
      missions.push(await first.callRpc("create", {
        title: spec.title,
        objective: spec.title,
        ...(spec.start !== undefined ? { start: spec.start } : {}),
      }))
    }
  } finally {
    await first.dispose()
  }
  return { storageData, missions }
}

async function restartWithActivationGate(
  storageData: Map<string, Schema.Json>,
  extra: Omit<MockHarnessOptions, "storageData" | "activation"> = {},
) {
  const activation = await Effect.runPromise(Deferred.make<void>())
  const activate = () => void Effect.runPromise(Deferred.succeed(activation, undefined))
  const started = createMockPluginHarness({
    storageData,
    activation,
    reconcileRetryDelayMs: 5,
    ...extra,
  })
  const setup = await Promise.race([
    started.then(() => "finished" as const),
    new Promise<"blocked">(resolve => setTimeout(() => resolve("blocked"), 500)),
  ])
  return {
    setup,
    activate,
    harness: await (setup === "finished" ? started : (activate(), started)),
  }
}

describe("missions-v3 startup reconciliation & concurrency", () => {
  it("finishes plugin setup before arming running Missions and emits changed event once activated", async () => {
    const { storageData, missions: [mission] } = await seedMissions([{ title: "Restarted" }])
    const { setup, activate, harness } = await restartWithActivationGate(storageData)
    try {
      assert.equal(setup, "finished")
      assert.equal(goalCommands(harness, mission!.sessionID).length, 0)
      activate()
      await waitUntil(() => goalCommands(harness, mission!.sessionID).length === 1)
      assert.equal(harness.rpcEvents.some(e => e.name === "changed" && (e.data as any).missionID === mission!.id), true)
    } finally {
      await harness.dispose()
    }
  })

  it("cancels even the in-flight Mission #1 command on dispose and lets a replacement instance take over cleanly", async () => {
    const { storageData, missions: [first, second] } = await seedMissions([{ title: "First" }, { title: "Second" }])
    let commandWaiting!: () => void
    const waited = new Promise<void>(resolve => { commandWaiting = resolve })

    const { setup, activate, harness } = await restartWithActivationGate(storageData, {
      onSessionCallWaiting: (name) => {
        if (name === "command") commandWaiting()
      },
    })
    assert.equal(setup, "finished")
    // Wait deterministically until Mission #1 is actually blocked awaiting Plugin.awaitActivation.
    await waited
    await harness.dispose()
    activate()
    await new Promise(resolve => setTimeout(resolve, 40))

    // Neither Mission #1 (already in-flight) nor Mission #2 may receive a zombie command from the disposed instance.
    assert.equal(goalCommands(harness, first!.sessionID).length, 0)
    assert.equal(goalCommands(harness, second!.sessionID).length, 0)

    // A replacement plugin instance is NOT stuck behind the disposed instance's lock and reconciles both Missions.
    const replacement = await createMockPluginHarness({ storageData, reconcileRetryDelayMs: 5 })
    try {
      await waitUntil(() =>
        goalCommands(replacement, first!.sessionID).length === 1
        && goalCommands(replacement, second!.sessionID).length === 1,
      )
    } finally {
      await replacement.dispose()
    }
  })

  it("resumes a restart-paused goal once when its change event races startup reconciliation", async () => {
    const { storageData, missions: [mission] } = await seedMissions([{ title: "Restarted" }])
    const paused: Goal.State = {
      id: `goal_${mission!.sessionID}`,
      objective: "Restarted",
      status: "paused",
      reason: MISSION_GOAL_RESTART_REASON,
      rounds: 1,
      maxRounds: 20,
      boot: "boot_before_restart",
      updatedAt: 1,
    }
    const goals = new Map<string, Goal.State | null>([[mission!.sessionID!, paused]])
    const { setup, activate, harness } = await restartWithActivationGate(storageData, { goals })
    try {
      assert.equal(setup, "finished")
      await harness.emitGoalChanged(mission!.sessionID!, paused)
      activate()
      await waitUntil(() => harness.commands.some(c => c.sessionID === mission!.sessionID && c.text === "resume"))
      await new Promise(resolve => setTimeout(resolve, 40))
      const resumes = harness.commands.filter(c => c.sessionID === mission!.sessionID && c.text === "resume")
      assert.equal(resumes.length, 1)
      const stored = (await harness.callRpc("get", { missionID: mission!.id })).mission as MissionDocV3
      assert.equal(stored.goal?.restartResumes, 1)
      assert.equal(stored.goal?.lastResumedBoot, "boot_before_restart")
    } finally {
      await harness.dispose()
    }
  })

  it("isolates a failing Mission so subsequent Missions still reconcile", async () => {
    const { storageData, missions: [first, second] } = await seedMissions([{ title: "Corrupt" }, { title: "Healthy" }])
    const harness = await createMockPluginHarness({
      storageData,
      reconcileRetryDelayMs: 5,
      failStorageGet: key => key.endsWith(`/${first!.id}`),
    })
    try {
      await waitUntil(() => goalCommands(harness, second!.sessionID).length === 1)
      assert.equal(goalCommands(harness, first!.sessionID).length, 0)
    } finally {
      await harness.dispose()
    }
  })

  it("retries transiently unavailable goal RPC and transient startup scan failure", async () => {
    const { storageData, missions: [mission] } = await seedMissions([{ title: "Transient" }])
    let scanFailures = 1
    let goalReadFailures = 1
    const harness = await createMockPluginHarness({
      storageData,
      reconcileRetryDelayMs: 5,
      failStorageScan: () => (scanFailures > 0 ? (scanFailures--, true) : false),
      failGoalRead: () => (goalReadFailures > 0 ? (goalReadFailures--, true) : false),
    })
    try {
      await waitUntil(() => goalCommands(harness, mission!.sessionID).length === 1)
      assert.equal(scanFailures, 0)
      assert.equal(goalReadFailures, 0)
    } finally {
      await harness.dispose()
    }
  })

  it("does not double-arm an existing draft Mission started right after boot while queued goal command is pending", async () => {
    const { storageData, missions: [draft] } = await seedMissions([{ title: "DraftToStart", start: false }])
    const activation = await Effect.runPromise(Deferred.make<void>())
    const harness = await createMockPluginHarness({
      storageData,
      activation,
      deferGoalCommand: true,
      reconcileRetryDelayMs: 5,
    })
    try {
      // Activate, then immediately start the pre-existing draft Mission (whose live goal remains null under deferGoalCommand).
      await Effect.runPromise(Deferred.succeed(activation, undefined))
      const started = await harness.callRpc("control", { missionID: draft!.id, action: "start" })
      assert.equal(started.mission.status, "running")
      await new Promise(resolve => setTimeout(resolve, 40))
      assert.equal(goalCommands(harness, draft!.sessionID).length, 1)
    } finally {
      await harness.dispose()
    }
  })

  it("does not re-arm a Mission paused or deleted concurrently during startup reconciliation", async () => {
    const { storageData, missions: [first, second, third, fourth] } = await seedMissions([
      { title: "FirstRunning" },
      { title: "PauseMe" },
      { title: "DeleteMe" },
      { title: "StillRunning" },
    ])
    let firstWaiting!: () => void
    const waited = new Promise<void>(resolve => { firstWaiting = resolve })

    const { setup, activate, harness } = await restartWithActivationGate(storageData, {
      onSessionCallWaiting: (name, input: any) => {
        if (name === "command" && input?.sessionID === first!.sessionID) firstWaiting()
      },
    })
    try {
      assert.equal(setup, "finished")
      await waited
      // While Mission #1 is awaiting activation, pause #2 and delete #3 before reconciliation reaches them.
      harness.sessions.set(second!.sessionID!, { id: second!.sessionID!, title: second!.title, projectID: second!.projectID })
      await harness.callRpc("control", { missionID: second!.id, action: "pause" })
      await harness.callRpc("delete", { missionID: third!.id })
      activate()
      await waitUntil(() =>
        goalCommands(harness, first!.sessionID).length === 1
        && goalCommands(harness, fourth!.sessionID).length === 1,
      )
      await new Promise(resolve => setTimeout(resolve, 40))
      assert.equal(goalCommands(harness, second!.sessionID).length, 0)
      assert.equal(goalCommands(harness, third!.sessionID).length, 0)
      const secondDoc = (await harness.callRpc("get", { missionID: second!.id })).mission as MissionDocV3
      assert.equal(secondDoc.status, "paused")
    } finally {
      await harness.dispose()
    }
  })

  it("syncs non-restart paused goal state without resuming it", async () => {
    const { storageData, missions: [mission] } = await seedMissions([{ title: "Stalled" }])
    const paused: Goal.State = {
      id: `goal_${mission!.sessionID}`,
      objective: "Stalled",
      status: "paused",
      reason: "Reached max rounds",
      rounds: 20,
      maxRounds: 20,
      boot: "boot_1",
      updatedAt: 1,
    }
    const goals = new Map<string, Goal.State | null>([[mission!.sessionID!, paused]])
    const harness = await createMockPluginHarness({ storageData, goals, reconcileRetryDelayMs: 5 })
    try {
      await waitUntil(() => harness.rpcEvents.some(e => e.name === "changed" && (e.data as any).missionID === mission!.id))
      assert.equal(goalCommands(harness, mission!.sessionID).length, 0)
      const stored = (await harness.callRpc("get", { missionID: mission!.id })).mission as MissionDocV3
      assert.equal(stored.goal?.status, "paused")
      assert.equal(stored.goal?.restartResumes, 0)
    } finally {
      await harness.dispose()
    }
  })

  it("does not block goal.changed events on the same or another Mission behind a slow shell schedule tick", async () => {
    let shellStarted!: () => void
    const started = new Promise<void>(resolve => { shellStarted = resolve })
    let releaseShell!: () => void
    const gate = new Promise<void>(resolve => { releaseShell = resolve })

    const harness = await createMockPluginHarness({
      runShell: async () => {
        shellStarted()
        await gate
        return { exitCode: 0, output: "done" }
      },
    })
    try {
      const missionA: MissionDocV3 = await harness.callRpc("create", {
        title: "Mission A",
        objective: "Shell schedule",
        schedules: [{
          id: "sch_slow",
          name: "Slow shell",
          kind: "shell",
          enabled: true,
          command: "sleep 60",
          trigger: { type: "every", every: "5 minutes" },
        }],
      })
      const missionB: MissionDocV3 = await harness.callRpc("create", {
        title: "Mission B",
        objective: "Independent goal",
        start: true,
      })

      // Start a slow shell tick on Mission A (simulates 60s shell command).
      const tickPromise = harness.callTool(
        "codenomad_mission_tick",
        { missionID: missionA.id, scheduleID: "sch_slow" },
        missionA.sessionID!,
      )
      await started

      // While Mission A's shell tick is still blocked, goal.changed events on BOTH A (state sync)
      // and B (restart resume) must process immediately without waiting behind the shell tick.
      const pausedA: Goal.State = {
        id: "g_a", objective: "A", status: "paused", reason: "User paused",
        rounds: 1, maxRounds: 20, boot: "boot_old_a", updatedAt: 1,
      }
      const pausedB: Goal.State = {
        id: "g_b", objective: "B", status: "paused", reason: MISSION_GOAL_RESTART_REASON,
        rounds: 1, maxRounds: 20, boot: "boot_old_b", updatedAt: 1,
      }
      await harness.emitGoalChanged(missionA.sessionID!, pausedA)
      await harness.emitGoalChanged(missionB.sessionID!, pausedB)

      await waitUntil(() =>
        harness.commands.some(c => c.sessionID === missionB.sessionID && c.text === "resume")
        && harness.rpcEvents.some(e => e.name === "changed" && (e.data as any).missionID === missionA.id),
      )
      const docA = (await harness.callRpc("get", { missionID: missionA.id })).mission as MissionDocV3
      assert.equal(docA.goal?.status, "paused")

      // Release shell tick and confirm it still completes cleanly.
      releaseShell()
      const tickRes = await tickPromise
      assert.equal(tickRes.outcome, "fired")
    } finally {
      releaseShell?.()
      await harness.dispose()
    }
  })
})
