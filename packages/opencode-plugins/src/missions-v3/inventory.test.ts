import assert from "node:assert/strict"
import { it } from "node:test"
import { Schema } from "effect"
import { InventoryOutput } from "./inventory"
import { missionDocKey, projectTokenFor } from "./schema"
import { createMockPluginHarness } from "./test-harness"

it("lists every Mission and its calendars without transferring the project's task and report bodies", async () => {
  const h = await createMockPluginHarness()
  try {
    const token = projectTokenFor("prj_demo", "/repo/demo")
    const base = await h.callRpc("create", { title: "Nightly", objective: "Check changes", start: false })
    const evidence = "a".repeat(90_000)
    for (let i = 0; i < 104; i++) {
      const id = `msn_${i}`
      h.storageData.set(missionDocKey(token, id), {
        ...base, id, rootID: id, createdAt: base.createdAt + i + 1,
        objective: "x".repeat(1003) + "🌍", notes: "Calendar notes",
        nodes: [{ id: "n", key: "t", kind: "task", title: "Work", role: "worker", brief: evidence,
          status: "running", sessionID: "worker", blockedBy: [], createdAt: 1, updatedAt: 2 }],
        reports: [{ id: "r", nodeKey: "t", sessionID: "worker", outcome: "progress",
          summary: "Running", evidence: [evidence], next: [], createdAt: 2 }],
        schedules: i === 0 ? [{ id: "sch_1", name: "Every day", kind: "mission", enabled: true,
          trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }] : [],
      })
    }
    const read = async (view: string, offset: number) => {
      const result = await h.callRpc("inventory", { view, offset })
      assert.ok(Buffer.byteLength(JSON.stringify(result)) < 4 * 1024 * 1024)
      return Schema.decodeUnknownSync(InventoryOutput)(result)
    }
    const first = await read("summaries", 0)
    assert.equal(first.total, 105)
    assert.equal(first.missions[0]?.id, "msn_103")
    assert.equal(first.missions[0]?.actorCount, 2)
    assert.equal(first.missions[0]?.taskCount, 1)
    assert.equal(first.missions[0]?.objective, "x".repeat(1003))
    const ids = new Set(first.missions.map(d => d.id))
    for (const offset of [50, 100]) {
      const page = await read("summaries", offset)
      assert.equal(page.order, first.order)
      for (const d of page.missions) ids.add(d.id)
    }
    assert.equal(ids.size, first.total)
    const calendars = await read("calendars", 0)
    assert.equal(calendars.total, 1)
    assert.equal(calendars.missions[0]?.notes, "Calendar notes")
    assert.equal(calendars.missions[0]?.schedules[0]?.id, "sch_1")
    assert.equal((await h.callRpc("document", { missionID: "msn_0" })).mission.nodes[0].brief, evidence)
  } finally {
    await h.dispose()
  }
})
