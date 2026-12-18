import assert from "node:assert/strict"
import { describe, it } from "node:test"
import type { Schema } from "effect"
import { migrateLegacyMissionsV2ToV3 } from "./migrate"
import { assertProfilesFit } from "./runtime-helpers"
import { MISSION_MAX_NODES, projectTokenFor, type MissionDocV3 } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness } from "./test-harness"
import { createMemoryStorage, forgetRepair } from "./test-migrate"

describe("legacy launch and task continuity", () => {
  const project = "prj_demo", directory = "/repo/demo", id = "msn_watch"
  const token = projectTokenFor(project, directory)
  const document = `codenomad-missions/documents-v1/project/${token}/missions/${id}`
  const journal = `codenomad-missions/v2/${token}/${id}`
  const cron = { kind: "cron", expression: "0 9 * * *", zone: "UTC" }
  const configuration = { title: "Watch", objective: "Check", template: "custom", coordinatorSessionID: "ses_watch" }

  for (const migrated of [false, true]) it(`resumes an admitted one-time pass in place (migrated=${migrated})`, async () => {
    const storage = createMemoryStorage()
    await storage.set(document, {
      id, state: "paused", firstPlayedAt: 400, launchedCount: 1,
      configuration: { ...configuration, launch: migrated ? { when: [{ kind: "now" }] } : { timing: { kind: "immediate" } } },
      oneTime: { coordinatorSessionID: "ses_watch", firstPlay: { admittedAt: 500 } },
    })
    if (migrated) {
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 1000)
      const key = `missions-v3/${token}/${id}`
      const { launches: _, ...old } = storage.data.get(key) as Record<string, Schema.Json>
      await storage.set(key, { ...old, title: "Edited", runs: [] })
      await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 1000, launches: true })
    }
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const { mission } = await h.callRpc("control", { missionID: id, action: "resume" })
      assert.equal(mission.status, "running")
      assert.equal(mission.launches, 1)
      assert.deepEqual(mission.runs.map((r: MissionDocV3["runs"][number]) => [r.trigger, r.startedAt]), [["manual", 500]])
      assert.equal(mission.title, migrated ? "Edited" : configuration.title)
      assert.equal(h.commands.length, 1)
    } finally { await h.dispose() }
  })

  it("does not restore an admitted one-time pass into a different coordinator's conversation", async () => {
    const storage = createMemoryStorage()
    await storage.set(document, {
      id, state: "paused", configuration: { ...configuration, launch: { when: [] } },
      oneTime: { coordinatorSessionID: "ses_watch", firstPlay: { admittedAt: 500 } },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 1000)
    const key = `missions-v3/${token}/${id}`
    const old = { ...storage.data.get(key) as Record<string, Schema.Json>, sessionID: "ses_other", runs: [] }
    await storage.set(key, old)
    forgetRepair(storage)
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    assert.deepEqual(await storage.get(key), old)
  })

  it("resumes a paused document schedule between passes without starting a manual pass", async () => {
    const storage = createMemoryStorage()
    await storage.set(document, { id, state: "paused", configuration: { ...configuration, launch: { when: [cron] } } })
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const before = (await h.callRpc("get", { missionID: id })).mission
      assert.equal(before.status, "paused")
      assert.equal(before.runs.length, 0)
      const { mission } = await h.callRpc("control", { missionID: id, action: "resume" })
      assert.deepEqual([mission.status, h.automations.size, h.commands.length], ["idle", 1, 0])
    } finally {
      await h.dispose()
    }
  })

  it("does not turn a schedule with an unsupported condition into an immediate launch", async () => {
    const storage = createMemoryStorage()
    await storage.set(document, {
      id, state: "running",
      configuration: { ...configuration, launch: { when: [cron, { kind: "mission-completed", missionID: "msn_other" }] } },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const doc = await new MissionStoreV3(storage, project, directory).get(id)
    assert.ok(doc)
    assert.deepEqual(doc.runs.map(r => [r.trigger, r.status]), [])
    assert.notEqual(doc.status, "running")
  })

  it("keeps only admitted passages when a scheduled document is paused", async () => {
    const storage = createMemoryStorage()
    for (const admittedAt of [null, 1000]) {
      const missionID = `${id}_${admittedAt}`
      const coordinatorSessionID = `ses_${missionID}`
      await storage.set(`${document}_${admittedAt}`, {
        id: missionID, state: "paused", configuration: { ...configuration, coordinatorSessionID, launch: { when: [cron] } },
        pending: { admittedAt, coordinatorSessionID },
      })
    }
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const store = new MissionStoreV3(storage, project, directory)
    assert.deepEqual((await store.get(`${id}_null`))?.runs, [])
    const active = await store.get(`${id}_1000`)
    assert.equal(active?.status, "paused")
    assert.deepEqual(active.runs.map(r => [r.trigger, r.status, r.startedAt]), [["schedule", "running", 1000]])
  })

  it("keeps valid profile fields without exporting an obsolete role on first conversion", async () => {
    const storage = createMemoryStorage()
    const coordinator = { agent: "build" }
    await storage.set(document, {
      id, state: "running",
      configuration: { ...configuration, launch: { when: [cron] }, profiles: {
        coordinator, roles: { specialist: { agent: "general" }, worker: { agent: "general" } },
      } },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const doc = await new MissionStoreV3(storage, project, directory).get(id)
    assert.ok(doc)
    assert.deepEqual(doc.profiles?.coordinator, coordinator)
    assert.deepEqual(doc.profiles?.roles, { specialist: { agent: "general" } })
    assert.doesNotThrow(() => assertProfilesFit(doc.profiles, doc.template))
  })

  for (const mode of ["repaired", "reloaded", "history", "reassigned", "initial", "withdrawn"]) {
    it(`one-time restart preserves the worker's current assignment (${mode})`, async () => {
      const storage = createMemoryStorage()
      const worker = "ses_worker", coordinator = "ses_watch", other = "ses_other"
      const event = (createdAt: number, fields: Record<string, Schema.Json>) =>
        storage.set(`${journal}/${createdAt}`, { version: 1, missionID: id, projectID: project, createdAt, ...fields })
      await event(10, { type: "mission.created", title: "Work", objective: "Check", coordinator: { sessionID: coordinator } })
      await event(20, { type: "task.created", task: { key: "scan", title: "Scan", executionMode: { kind: "native" } } })
      await event(30, { type: "task.native-bound", taskKey: "scan", actor: { sessionID: worker } })
      await event(40, { type: "task.reported", report: { taskKey: "scan", sessionId: coordinator,
        outcome: "blocked", summary: "Before", delivery: "coordinator-readout" } })
      await event(50, { type: "mission.control-requested", action: "stop" })
      await event(60, { type: "task.reported", report: { taskKey: "scan", sessionId: worker,
        outcome: "completed", summary: "Late", late: true, delivery: "native-return" } })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 100)
      const store = new MissionStoreV3(storage, project, directory)
      const { workerOrder: _, workerExecution: _execution, ...doc } = (await store.get(id))!
      const assigned = mode === "repaired" || mode === "reloaded"
      if (mode !== "initial") {
        const nodes = [{ ...doc.nodes[0], status: "completed", summary: "Late", updatedAt: 60 }]
        const reports = doc.reports.map(({ late: _late, ...r }) => r)
        await storage.set(`missions-v3/${token}/${id}`, { ...doc, nodes, reports } as Schema.Json)
        await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 100, missionIDs: [] })
      }
      if (assigned) {
        const nodes = [{ ...doc.nodes[0], id: "tsk_current", key: "current", status: "running" }]
        await storage.set(`missions-v3/${token}/msn_active`, { ...doc, id: "msn_active", rootID: "msn_active",
          createdAt: 1, sessionID: other, status: "running", nodes, reports: [],
          runs: [{ id: "run_other", trigger: "manual", startedAt: 1, status: "running" }] } as Schema.Json)
      }
      const sessions = new Map([worker, coordinator, other].map(sid => [sid, { id: sid, title: sid, projectID: project }]))
      const load = () => createMockPluginHarness({ storageData: storage.data, sessions, skipStartupReconcile: true })
      let h = await load()
      try {
        const { mission } = await h.callRpc("control", { missionID: id, action: "start" })
        assert.deepEqual([mission.status, mission.runs.at(-1).status, h.goals.get(coordinator)?.status], ["running", "running", "active"])
        if (mode === "reloaded") { await h.dispose(); h = await load() }
        if (mode === "reassigned") await h.callTool("mission_task",
          { action: "update", key: "scan", status: "ready", sessionID: worker }, coordinator)
        if (mode === "withdrawn") {
          await h.callTool("mission_task", { action: "create", key: "future", sessionID: worker, status: "ready" }, coordinator)
          await h.callTool("mission_task", { action: "update", key: "future", status: "cancelled" }, coordinator)
          await h.dispose()
          h = await load()
        }
        const before = (await store.get(id))!
        const sent = h.prompts.length
        const { report } = await h.callTool("mission_report", { outcome: "completed", summary: "After" }, worker)
        const historical = mode === "history" || mode === "initial" || mode === "withdrawn"
        assert.deepEqual([report.nodeKey, report.late], [assigned ? "current" : "scan", historical])
        assert.deepEqual(h.prompts.slice(sent).map(p => p.sessionID), historical ? [] : [assigned ? other : coordinator])
        const saved = (await store.get(id))!
        if (assigned) {
          assert.deepEqual(saved, before)
          assert.equal((await store.get("msn_active"))!.nodes[0]?.summary, "After")
        }
        assert.equal(saved.nodes[0]?.summary, mode === "reassigned" ? "After" : "Before")
      } finally { await h.dispose() }
    })
  }

  for (const mode of ["marked", "unmarked", "edited", "changed readout", "restart", "restart reassigned", "restart same",
    "restart blocked", "restart replaced"]) {
    it(`restores a native readout overwritten by late evidence after Stop (${mode})`, async () => {
      const storage = createMemoryStorage()
      const event = (createdAt: number, fields: Record<string, Schema.Json>) =>
        storage.set(`${journal}/${createdAt}`, { version: 1, missionID: id, projectID: project, createdAt, ...fields })
      await event(10, { type: "mission.created", title: "Work", objective: "Check", coordinator: { sessionID: "ses_watch" } })
      await event(20, { type: "task.created", task: { key: "scan", title: "Scan", executionMode: { kind: "native" } } })
      const binding = { generation: 1, parentSessionID: "ses_watch", toolCallID: "call_1", parentMessageID: "msg_1" }
      await event(30, { type: "task.native-bound", taskKey: "scan", actor: { sessionID: "ses_worker" }, binding })
      await event(40, { type: "task.reported", report: { id: "before", taskKey: "scan", sessionId: "ses_watch",
        outcome: "completed", summary: "Before", delivery: "coordinator-readout" } })
      await event(50, { type: "mission.control-requested", action: "stop" })
      await event(60, { type: "task.reported", report: { id: "late", taskKey: "scan", sessionId: "ses_worker",
        outcome: "failed", summary: "Late", late: true, delivery: "native-return", nativeCall: binding } })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 100)
      const store = new MissionStoreV3(storage, project, directory)
      const { workerOrder: _, workerExecution: _execution, ...fresh } = (await store.get(id))!
      const restart = mode.startsWith("restart")
      const old = { ...fresh.nodes[0]!, status: "failed", summary: mode === "edited" ? "New" : "Late", updatedAt: 60,
        ...(mode === "restart reassigned" ? { sessionID: "ses_other", updatedAt: 150, title: "Reassigned" } : {}),
        ...(mode === "restart blocked" ? { status: "blocked", updatedAt: 150 } : {}),
        ...(mode === "restart same" ? { summaryStatus: "failed", updatedAt: 150 } : {}),
        ...(mode === "restart replaced" ? { id: "tsk_new", createdAt: 120, updatedAt: 150 } : {}) }
      const reports = fresh.reports.map(({ late, ...r }) => mode === "changed readout" && !late ? { ...r, evidence: ["edit"] } : r)
      const runs = [{ id: "run_new", startedAt: 120, status: "running", trigger: "manual" }]
      await storage.set(`missions-v3/${token}/${id}`, { ...fresh, nodes: [old], reports,
        ...(restart ? { status: "running", runs, launches: 1, revision: 3, updatedAt: 150 } : {}) } as Schema.Json)
      await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 100, missionIDs: [] })
      if (mode === "unmarked") forgetRepair(storage)
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 200)
      const saved = (await store.get(id))!
      if (restart) {
        assert.deepEqual([saved.status, saved.runs, saved.launches], ["running", runs, 1])
        assert.equal(saved.workerExecution, undefined)
        assert.equal(saved.workerOrder, undefined)
        const ambiguous = mode === "restart reassigned" || mode === "restart blocked"
        assert.deepEqual(saved.reports, ambiguous ? [fresh.reports[0], reports[1]] : fresh.reports)
        assert.deepEqual(saved.nodes, [mode === "restart" ? { ...old, summary: "Before" } : old])
        return
      }
      if (mode === "edited" || mode === "changed readout") return assert.deepEqual(saved.nodes[0], old)
      assert.deepEqual(saved.nodes, fresh.nodes)
      assert.deepEqual(saved.reports, fresh.reports)
    })
  }

  for (const source of ["initial", "marked", "unmarked", "edited", "reassigned", "same", "changed report", "finished"]) {
    it(`withdraws only proven open work from a stopped v2 journal (${source})`, async () => {
      const storage = createMemoryStorage()
      const event = (createdAt: number, fields: Record<string, Schema.Json>) =>
        storage.set(`${journal}/${createdAt}`, { version: 1, missionID: id, projectID: project, createdAt, ...fields })
      await event(10, { type: "mission.created", title: "Work", objective: "Check", coordinator: { sessionID: "ses_watch" } })
      const keys = ["scan", "ready", "waiting", "completed", "failed", "blocked"]
      for (const [i, key] of keys.entries()) {
        await event(20 + i, { type: "task.created", task: { key, title: key, blockedBy: key === "waiting" ? ["scan"] : [] } })
      }
      await event(30, { type: "task.dispatching", taskKey: "scan", actor: { sessionID: "ses_worker" } })
      for (const [i, outcome] of ["completed", "failed", "blocked"].entries()) {
        await event(40 + i, { type: "task.reported", report: { taskKey: outcome, outcome, summary: outcome } })
      }
      if (source === "finished") await event(49, { type: "mission.finished", outcome: "completed" })
      await event(50, { type: "mission.control-requested", action: "stop" })
      await event(60, { type: "task.reported", report: {
        id: "rpt_late", taskKey: "scan", sessionId: "ses_worker", outcome: "completed", summary: "Late", late: true,
      } })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 100)
      const store = new MissionStoreV3(storage, project, directory)
      const fresh = (await store.get(id))!
      if (source === "finished") {
        assert.equal(fresh.status, "completed")
        return
      }
      const task = fresh.nodes[0]!
      const previous = { ...task, status: "completed", summary: "Late", updatedAt: 60,
        ...(source === "edited" ? { summary: "New", updatedAt: 150 } : {}),
        ...(["reassigned", "same"].includes(source) ? { sessionID: "ses_other", updatedAt: 150 } : {}),
        ...(source === "same" ? { summaryStatus: "completed" } : {}) }
      if (source !== "initial") {
        const reports = fresh.reports.map(({ late, ...r }) => source === "changed report" && late ? { ...r, evidence: ["edit"] } : r)
        const key = `missions-v3/${token}`
        const nodes = [previous, ...fresh.nodes.slice(1, 3).map(n => ({ ...n, status: "ready" })), ...fresh.nodes.slice(3)]
        const { workerOrder: _, workerExecution: _execution, ...old } = fresh
        await storage.set(`${key}/${id}`, { ...old, nodes, reports } as Schema.Json)
        await storage.set(`${key}/_repaired_v2`, { version: 3, repairedAt: 100, missionIDs: [] })
        if (source === "unmarked") forgetRepair(storage)
        await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 200)
      }
      const saved = (await store.get(id))!
      assert.equal(saved.status, "stopped")
      if (source === "reassigned" || source === "same") {
        assert.deepEqual(saved.nodes[0], previous)
        assert.deepEqual(saved.reports.filter(r => r.nodeKey === "scan").map(r => [r.sessionID, r.summary, r.late]),
          [["ses_worker", "Late", source === "same" ? true : undefined]])
        return
      }
      if (["edited", "changed report"].includes(source)) {
        assert.deepEqual(saved.nodes[0], previous)
        return
      }
      assert.deepEqual(saved.nodes.map(n => n.status), ["cancelled", "cancelled", "cancelled", "completed", "failed", "blocked"])
      assert.equal(saved.nodes[0]?.sessionID, "ses_worker")
      assert.equal(saved.nodes[0]?.summary, undefined)
      assert.deepEqual(saved.reports.filter(r => r.nodeKey === "scan").map(r => [r.summary, r.late]), [["Late", true]])
    })
  }

  it("does not make a dispatched worker ready again on a progress report", async () => {
    const storage = createMemoryStorage()
    await storage.set(`${journal}/1`, { type: "mission.created", createdAt: 10, title: "Work", objective: "Check" })
    await storage.set(`${journal}/2`, { type: "task.created", createdAt: 20, task: { key: "scan", title: "Scan" } })
    await storage.set(`${journal}/3`, { type: "task.dispatching", createdAt: 30, taskKey: "scan", actor: { sessionID: "ses_worker" } })
    await storage.set(`${journal}/4`, {
      type: "task.reported", createdAt: 40,
      report: { taskKey: "scan", sessionId: "ses_worker", outcome: "progress", summary: "Half done" },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const doc = await new MissionStoreV3(storage, project, directory).get(id)
    assert.equal(doc?.reports[0]?.outcome, "progress")
    assert.equal(doc?.nodes[0]?.sessionID, "ses_worker")
    assert.equal(doc?.nodes[0]?.status, "running")
  })

  it("routes an implicit report to the live schedule when an older Mission used the same conversation", async () => {
    const storage = createMemoryStorage()
    await storage.set(document, {
      id, state: "running", createdAt: 200,
      configuration: { ...configuration, launch: { when: [cron] } },
    })
    await storage.set(`codenomad-missions/documents-v1/project/${token}/missions/msn_old`, {
      id: "msn_old", state: "finished", createdAt: 100, configuration: { ...configuration, title: "Older" },
    })
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const m: MissionDocV3 = (await h.callRpc("get", { missionID: id })).mission
      const tick = await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: m.schedules[0]!.id }, m.sessionID!)
      assert.equal(tick.outcome, "fired")
      const result = await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID!)
      const current = (await h.callRpc("get", { missionID: id })).mission
      assert.deepEqual([result.mission.id, current.status, current.runs.at(-1)?.status], [id, "idle", "completed"])
    } finally {
      await h.dispose()
    }
  })

  it("does not leave a child attached to a full parent whose plan has no link to it", async () => {
    const storage = createMemoryStorage()
    await storage.set(`${journal}/1`, { type: "mission.created", createdAt: 10, title: "Parent", objective: "Work" })
    for (let i = 0; i < MISSION_MAX_NODES; i++) {
      await storage.set(`${journal}/task_${i}`, {
        type: "task.created", createdAt: 20 + i, task: { key: `task_${i}`, title: `Task ${i}` },
      })
    }
    await storage.set(`codenomad-missions/v2/${token}/msn_child/1`, {
      type: "mission.created", createdAt: 30 + MISSION_MAX_NODES, title: "Child", objective: "Check", preparedBy: { missionID: id },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const store = new MissionStoreV3(storage, project, directory)
    const parent = await store.get(id), child = await store.get("msn_child")
    assert.ok(parent && child)
    assert.equal(parent.nodes.filter(n => n.kind === "task").length, MISSION_MAX_NODES)
    assert.deepEqual([child.parentID, child.rootID, child.autoReport], [null, child.id, false])
  })
})
