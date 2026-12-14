import assert from "node:assert/strict"
import { it } from "node:test"
import { deferCoordinatorSignal, withGoalControl } from "./runtime-locks"
import type { MissionDocV3, MissionRunV3 } from "./schema"
import { createMockPluginHarness, harnessStore } from "./test-harness"

it("a late command result neither steals the coordinator's signal nor admits an older activation", async () => {
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true })
  try {
    const mission: MissionDocV3 = await h.callRpc("create", { title: "Mixed", objective: "Verify", start: true })
    const store = harnessStore(h, mission)
    const run = mission.runs[0]!
    const command: MissionRunV3 = {
      id: "run_command", trigger: "schedule", status: "completed", startedAt: run.startedAt - 1, endedAt: run.startedAt + 1,
    }
    const mixed = { ...mission, goal: undefined, runs: [run, command] }
    const other = { ...mixed, runs: [{ ...run, id: "run_other" }, command] }
    const received: string[] = []
    const signal = (doc: MissionDocV3, id: string, updatedAt: number) =>
      deferCoordinatorSignal(store.projectToken, doc, {
        id, updatedAt, objective: "Verify", status: "active", boot: "boot", rounds: 0, maxRounds: 20,
      }, async () => { received.push(id) })
    await withGoalControl(store, mission, async () => {
      signal(mixed, "current", run.startedAt)
    })
    await withGoalControl(store, mixed, async () => {
      signal(mixed, "stale", run.startedAt - 1)
      signal(other, "unrelated", run.startedAt + 2)
    })
    const closed: MissionDocV3 = {
      ...mixed, status: "completed", reportedRunID: run.id,
      runs: [{ ...run, status: "completed", endedAt: run.startedAt + 2 }, command],
    }
    await withGoalControl(store, mixed, async () => {
      deferCoordinatorSignal(store.projectToken, closed, null, async () => { received.push("closed") })
    })
    assert.deepEqual(received, ["current", "closed"])
  } finally { await h.dispose() }
})
