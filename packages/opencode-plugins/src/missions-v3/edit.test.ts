import assert from "node:assert/strict"
import { it } from "node:test"
import { createMockPluginHarness } from "./test-harness"

it("keeps the registered schedule referenced by the saved child after a parent write failure", async () => {
  let failing = ""
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
    failStorageSet: key => !!failing && key.endsWith(`/${failing}`) })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Child", objective: "Check", start: false })
    failing = root.id
    await assert.rejects(h.callRpc("update", { missionID: child.id, title: "Daily", scheduleEnabled: true,
      schedules: [{ id: "s", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }],
    }))
    const stored = (await h.callRpc("document", { missionID: child.id })).mission
    assert.deepEqual([...h.automations.keys()], stored.schedules.map((s: { automationID: string }) => s.automationID))
  } finally { await h.dispose() }
})

it("preserves the working Automation and the whole Mission when OpenCode refuses a replacement", async () => {
  const options = { autonomous: true, skipStartupReconcile: true, failAutomation: false }
  const h = await createMockPluginHarness(options)
  try {
    const m = await h.callRpc("create", { title: "Keep", objective: "Verify", schedules: [
      { id: "s", name: "Daily", kind: "mission", enabled: true, trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } },
    ] })
    options.failAutomation = true
    await assert.rejects(h.callRpc("update", { missionID: m.id, title: "Changed", schedules: [
      { ...m.schedules[0], trigger: { type: "cron", cron: "invalid", tz: "UTC" } },
    ] }))
    assert.deepEqual((await h.callRpc("document", { missionID: m.id })).mission, m)
    assert.deepEqual([...h.automations.keys()], [m.schedules[0].automationID])
  } finally { await h.dispose() }
})

it("detaching a prerequisite neither releases work early nor strands it after completion", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Prerequisite", objective: "Check" })
    const plan = async () => (await h.callRpc("document", { missionID: root.id })).mission.nodes
    const key = (await plan())[0].key
    await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [key] }, root.sessionID)
    const detach = () => h.callRpc("update", { missionID: child.id, parentID: null })
    await assert.rejects(detach())
    assert.equal((await plan())[1].status, "pending")
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
    await detach()
    const remaining = await plan()
    assert.equal(remaining.length, 1)
    assert.equal(remaining[0].status, "ready")
    assert.deepEqual(remaining[0].blockedBy, [])
  } finally { await h.dispose() }
})

it("removing a schedule keeps a completed child resolved in the parent plan", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Check", objective: "Verify", start: true,
      schedules: [{ id: "s", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }],
    })
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
    const other = await h.callRpc("create", { title: "Other", objective: "Check" })
    await h.callRpc("update", { missionID: child.id, parentID: other.id })
    assert.equal((await h.callRpc("document", { missionID: other.id })).mission.nodes[0].status, "completed")
    await h.callRpc("update", { missionID: child.id, parentID: null })
    await h.callRpc("update", { missionID: child.id, parentID: root.id })
    assert.equal((await h.callRpc("document", { missionID: root.id })).mission.nodes[0].status, "completed")
    const archived = await h.callRpc("update", { missionID: child.id, schedules: [], title: "Archived" })
    assert.equal(archived.status, "completed")
    const node = (await h.callRpc("document", { missionID: root.id })).mission.nodes[0]
    assert.equal(node.title, "Archived")
    assert.equal(node.status, "completed")
    assert.equal(node.summary, "Done")
    await h.callTool("mission_report", { outcome: "completed", summary: "Verified" }, root.sessionID)
  } finally { await h.dispose() }
})

it("enabling a migrated calendar restores its missing conversation before registering the schedule", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [
      { id: "s", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } },
    ] })
    await h.callRpc("control", { missionID: m.id, action: "pause" })
    const key = [...h.storageData.keys()].find(k => k.endsWith(`/${m.id}`))!
    const { sessionID, ...paused } = h.storageData.get(key) as Record<string, string>
    h.storageData.set(key, { ...paused, migrationCalendarDirectory: "/repo/demo" })
    const saved = await h.callRpc("update", { missionID: m.id, scheduleEnabled: true })
    assert.ok(saved.sessionID && saved.sessionID !== sessionID)
    assert.equal(h.automations.get(saved.schedules[0].automationID)?.sessionID, saved.sessionID)
    const draft = await h.callRpc("create", { title: "Imported", objective: "Check", start: false })
    const original = [...h.storageData.keys()].find(k => k.endsWith(`/${draft.id}`))!
    const { sessionID: oldID, ...withoutSession } = h.storageData.get(original) as Record<string, string>
    h.storageData.set(original, withoutSession)
    const converted = await h.callRpc("update", { missionID: draft.id, scheduleEnabled: true, schedules: saved.schedules })
    assert.ok(converted.sessionID && converted.sessionID !== oldID)
    assert.equal(h.automations.get(converted.schedules[0].automationID)?.sessionID, converted.sessionID)
  } finally { await h.dispose() }
})

it("edits the existing coordinator and schedule together without restarting or replacing the Mission", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check", start: false })
    const m = await h.callRpc("create", { parentID: root.id, title: "Draft", objective: "Check", start: false })
    const update = (patch: object) => h.callRpc("update", { missionID: m.id, ...patch })
    const profiles = { coordinator: { agent: "build", model: { providerID: "demo", id: "m", variant: "high" } } }
    const saved = await update({
      expectedRevision: m.revision, title: "Daily", template: "debug", profiles, scheduleEnabled: true,
      schedules: [{ id: "s", name: "Daily", kind: "mission", enabled: true, trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }],
    })
    assert.equal(saved.sessionID, m.sessionID)
    assert.equal(saved.status, "idle")
    assert.equal(h.automations.size, 1)
    assert.equal((await h.callRpc("document", { missionID: root.id })).mission.nodes[0].title, "Daily")
    await assert.rejects(update({ expectedRevision: m.revision, schedules: [] }))
    const paused = await update({ scheduleEnabled: false })
    assert.equal(paused.status, "paused")
    assert.equal(h.automations.size, 0)
    await update({ scheduleEnabled: true })
    const manual = await update({ schedules: [], parentID: null })
    assert.equal(manual.status, "draft")
    assert.equal(manual.parentID, null)
    assert.deepEqual(manual.profiles, profiles)
    assert.equal(h.prompts.length, 0)
    assert.equal(h.automations.size, 0)
    await h.callRpc("control", { missionID: m.id, action: "start" })
    await assert.rejects(update({ scheduleEnabled: false, schedules: saved.schedules }))
    assert.equal((await update({ notes: "In progress" })).status, "running")
  } finally { await h.dispose() }
})
