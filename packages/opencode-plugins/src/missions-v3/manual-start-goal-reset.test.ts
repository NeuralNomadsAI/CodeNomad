import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime } from "effect"
import { MissionRuntimeV3 } from "./runtime"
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
