import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Automation } from "@opencode/schema/automation"
import { ProjectID } from "@opencode/schema/project-id"
import { Session } from "@opencode/schema/session"
import { Effect, type Schema } from "effect"
import { migrateLegacyMissionsV2ToV3 } from "./migrate"
import { MissionRuntimeV3 } from "./runtime"
import { missionMigratedKey, projectTokenFor, stableToken, type MissionDocV3 } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness } from "./test-harness"
import { createMemoryStorage } from "./test-migrate"

describe("resuming intact converted calendars", () => {
  const projectID = "prj_demo", projectCanonical = "/repo/demo", id = "msn_saved"
  const token = projectTokenFor(projectID, projectCanonical)
  const key = `missions-v3/${token}/${id}`
  const title = "Daily", sessionID = "ses_saved"
  const trigger = { type: "cron", cron: "0 9 * * *", tz: "UTC" } as const
  const cron = { kind: "cron", expression: trigger.cron, zone: trigger.tz }
  const schedule = {
    id: `sch_${stableToken(`${id}\0${0}\0${JSON.stringify(trigger)}`, 16)}`, name: title, kind: "mission", trigger,
  } as const

  // Persist the launch fields written by the original converter, independently of the current conversion.
  async function restart(kind: "pause" | "active" | "no-session" | "delay" | "unanchored", count = 0, change?: "edited" | "repaired") {
    const storage = createMemoryStorage()
    const paused = kind === "pause" || kind === "active"
    const delayed = kind === "delay"
    const owner: Record<string, string> = kind === "no-session" ? {} : { coordinatorSessionID: sessionID }
    const history = Array.from({ length: count }, (_, i) => ({
      id: `psg_${i}`, createdAt: 10 + i, admittedAt: 10 + i, settledAt: 11 + i, outcome: "completed",
    }))
    await storage.set(`codenomad-missions/documents-v1/project/${token}/missions/${id}`, {
      id, projectID, projectCanonical, createdAt: 1, revision: 6, state: paused ? "paused" : "running",
      firstPlayedAt: kind === "unanchored" ? null : 5, history, launchedCount: count ? 39 : kind === "active" ? 1 : 0,
      pending: kind === "active" ? { admittedAt: 500, coordinatorSessionID: sessionID } : null,
      oneShotAt: delayed ? 10500 : null,
      configuration: { title, objective: title, ...owner, launch: {
        timing: delayed ? { kind: "in", delayMs: 10000 } : cron, condition: null,
        ends: { maxLaunches: count ? 40 : null, at: count ? 4000 : null, afterMs: kind === "unanchored" ? 10000 : null },
      } },
    })
    const old: MissionDocV3 = {
      version: 3, id, projectID, projectCanonical, parentID: null, rootID: id, title, objective: title, template: "custom",
      status: paused ? "paused" : delayed ? "running" : "idle", ...(kind === "no-session" ? {} : { sessionID }),
      autoReport: false, nodes: [], reports: [], schedules: delayed ? [] : [{ ...schedule, enabled: !paused }],
      runs: delayed ? [{ id: `run_${stableToken(`${id}\0active`, 16)}`, trigger: "manual", startedAt: 5, status: "running" }]
        : history.map(h => ({ id: h.id, trigger: "schedule", status: "completed", startedAt: h.createdAt, endedAt: h.settledAt })),
      createdAt: 1, revision: change ? 7 : 6, updatedAt: change ? 1500 : kind === "unanchored" ? 1 : 5,
    }
    if (change === "repaired") {
      await storage.set(key, { ...old, launches: 1, runs: [
        { id: `run_${stableToken(`${id}\0active`, 16)}`, trigger: "schedule", status: "running", startedAt: 500 },
      ] } as Schema.Json)
    } else await storage.set(key, old as Schema.Json)
    await storage.set(missionMigratedKey(token), { version: 3, migratedAt: 1000, missionIDs: [id] })
    await storage.set(`missions-v3/${token}/_repaired_v2`, {
      version: 3, repairedAt: 1501, missionIDs: change === "repaired" ? [id] : [], launches: 2,
    })
    const now = () => 2000
    const store = new MissionStoreV3(storage, projectID, projectCanonical, now)
    const h = await createMockPluginHarness({ storageData: storage.data, now, skipStartupReconcile: true })
    h.sessions.set(sessionID, { id: sessionID, title, projectID })
    await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup()
    return { h, get: () => store.get(id), resume: () => h.callRpc("control", { missionID: id, action: "resume" }) }
  }

  for (const count of [0, 30]) it(`restores a paused admitted pass with ${count} older receipts`, async () => {
    const { h, get, resume } = await restart("active", count)
    try {
      const { mission } = await resume()
      assert.deepEqual([mission.status, mission.runs.at(-1)?.startedAt, h.commands.length], ["running", 500, 1])
      if (count) {
        assert.deepEqual([mission.launches, mission.launchLimit, mission.launchEndsAt], [39, 40, 4000])
        assert.deepEqual([mission.runs.length, mission.runs[0].id], [30, "psg_1"])
      }
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      assert.deepEqual([(await get())?.status, h.automations.size], ["idle", 1])
    } finally { await h.dispose() }
  })

  it("re-enables the rule disabled by conversion between passes", async () => {
    const { h, resume } = await restart("pause")
    try {
      const { mission } = await resume()
      assert.deepEqual([mission.status, h.commands.length, h.automations.size], ["idle", 0, 1])
    } finally { await h.dispose() }
  })

  it("keeps a rule disabled after a later v3 edit", async () => {
    const { h, get } = await restart("pause", 0, "edited")
    try { assert.equal((await get())?.schedules[0].enabled, false) } finally { await h.dispose() }
  })

  it("completes a recorded partial repair without admitting its pass twice", async () => {
    const { h, get, resume } = await restart("active", 0, "repaired")
    try {
      await resume()
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      const doc = await get()
      assert.deepEqual([doc?.status, doc?.launches, doc?.runs.length, h.automations.size], ["idle", 1, 1, 1])
    } finally { await h.dispose() }
  })

  it("binds an idle converted document with no session to its own coordinator", async () => {
    const { h, get } = await restart("no-session")
    try {
      const doc = await get()
      assert.ok(doc?.sessionID && h.automations.get(doc.schedules[0].automationID!)?.sessionID === doc.sessionID)
    } finally { await h.dispose() }
  })

  it("restores the original due instant instead of waking a synthetic manual pass", async () => {
    const { h, get } = await restart("delay")
    try {
      const doc = await get()
      assert.deepEqual([h.commands.length, doc?.status, doc?.runs.length, h.automations.size], [0, "idle", 0, 1])
      assert.deepEqual(doc?.schedules[0].trigger, { type: "at", at: new Date(10500).toISOString() })
    } finally { await h.dispose() }
  })

  it("suspends the conversion of an unanchored relative deadline", async () => {
    const { h, get } = await restart("unanchored")
    try { assert.deepEqual([(await get())?.status, h.automations.size], ["paused", 0]) } finally { await h.dispose() }
  })
})

describe("legacy launch and task continuity", () => {
  const project = "prj_demo", directory = "/repo/demo", id = "msn_watch"
  const token = projectTokenFor(project, directory)
  const document = `codenomad-missions/documents-v1/project/${token}/missions/${id}`
  const journal = `codenomad-missions/v2/${token}/${id}`
  const cron = { kind: "cron", expression: "0 9 * * *", zone: "UTC" }

  async function calendarFixture(admittedAt: number | null, withSession = true, stopped?: "paused" | "active",
    scenario?: "reopened" | "blocked" | "manual placeholder" | "retired" | "reuse", late = true) {
    const storage = createMemoryStorage()
    const coordinator: Record<string, string> = withSession ? { coordinatorSessionID: "ses_watch" } : {}
    await storage.set(document, {
      id, state: "running", configuration: { title: "Watch", objective: "Check", ...coordinator, launch: { when: [] } },
      oneTime: { ...coordinator, firstPlay: { admittedAt } },
    })
    await storage.set(`codenomad-missions/calendar-v1/${token}/cal_watch`, {
      launched: { at: 1000, missionID: id, automationID: "aut_watch", run: 1,
        ...(scenario === "manual placeholder" ? { placeholder: true } :
          stopped ? { outcome: scenario === "reopened" ? "failed" : "stopped" } : {}) },
    })
    if (stopped) {
      if (scenario === "manual placeholder") {
        await storage.set(`${journal}/prepared`, { type: "mission.created", createdAt: 900, prepared: true,
          title: "Watch", objective: "Check", coordinator: { sessionID: "ses_watch" } })
        await storage.set(`${journal}/start`, { type: "mission.control-requested", action: "start", createdAt: 1050 })
      }
      if (scenario === "reopened") {
        await storage.set(`${journal}/fail`, { type: "mission.finished", outcome: "failed", createdAt: 1020 })
        await storage.set(`${journal}/retry`, { type: "mission.reopened", createdAt: 1050 })
      }
      if (scenario === "reuse") {
        await storage.set(`${journal}/a`, { type: "task.created", createdAt: 1010, task: { key: "first", title: "First" } })
        await storage.set(`${journal}/b`, { type: "task.dispatching", createdAt: 1020, taskKey: "first", actor: { sessionID: "ses_worker" } })
        await storage.set(`${journal}/c`, { type: "task.reported", createdAt: 1030,
          report: { taskKey: "first", sessionId: "ses_worker", outcome: "completed", summary: "Keep" } })
      }
      await storage.set(`${journal}/1`, { type: "task.created", createdAt: 1100, task: { key: "scan", title: "Scan" } })
      await storage.set(`${journal}/2`, { type: scenario === "blocked" ? "task.native-bound" : "task.dispatching",
        createdAt: 1200, taskKey: "scan", actor: { sessionID: "ses_worker" } })
      if (scenario === "retired") {
        await storage.set(`${journal}/sent`, { type: "task.dispatched", taskKey: "scan", createdAt: 1210 })
        await storage.set(`${journal}/revision`, { type: "mission.revised", createdAt: 1250, retiredTasks: [{ taskKey: "scan" }] })
      }
      if (scenario === "blocked") await storage.set(`${journal}/before`, { type: "task.reported", createdAt: 1250,
        report: { taskKey: "scan", sessionId: "ses_watch", delivery: "coordinator-readout", outcome: "blocked", summary: "Before" } })
      await storage.set(`${journal}/3`, { type: "mission.control-requested", action: "stop", createdAt: 1300 })
      if (late) await storage.set(`${journal}/4`, { type: "task.reported", createdAt: 1400,
        report: { taskKey: "scan", sessionId: "ses_worker", outcome: "completed", summary: "Late", late: true } })
    }
    await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 2000, async () => [{
      id: Automation.ID.make("aut_watch"), projectID: ProjectID.make(project), directory,
      sessionID: Session.ID.make(`ses_cn_schedule_calendar_${token}`),
      name: "Watch", status: stopped ?? "paused", tz: "UTC", trigger: { type: "cron", cron: cron.expression },
      action: {
        type: "code", code: "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
        args: { calendar: "cal_watch", title: "Watch", prepared: id },
      },
    }])
    return storage
  }

  for (const admittedAt of [1000, null]) it(`resumes a paused calendar only with an admitted pass (${admittedAt})`, async () => {
    const storage = await calendarFixture(admittedAt)
    const doc = await new MissionStoreV3(storage, project, directory).get(id)
    assert.equal(doc?.status, "paused")
    assert.equal(doc.schedules[0]?.id, "cal:cal_watch")
    assert.deepEqual(doc.runs.map(r => [r.trigger, r.status, r.startedAt]), admittedAt ? [["schedule", "running", admittedAt]] : [])
  })

  for (const started of [false, true]) for (const explicit of [false, true]) {
    it(`routes a return after a single stopped dispatch and cancellation (started: ${started}, explicit: ${explicit})`, async () => {
      const storage = await calendarFixture(1000, true, "active", "blocked", false)
      const store = new MissionStoreV3(storage, project, directory)
      const worker = "ses_worker", coordinator = "ses_watch"
      const load = () => createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
      const h = await load()
      try {
        await h.callTool("mission_task", { action: "create", key: "future", sessionID: worker, status: "ready" }, coordinator)
        if (started) await h.callTool("mission_task", { action: "update", key: "future", status: "running" }, coordinator)
        await h.callTool("mission_task", { action: "update", key: "future", status: "cancelled" }, coordinator)
      } finally { await h.dispose() }
      const next = await load()
      try {
        const before = (await store.get(id))!
        const target = started ? "future" : "scan"
        const input = { outcome: "failed", summary: "Return", evidence: ["receipt"] }
        const { report } = await next.callTool("mission_report", { ...input, ...(explicit ? { taskKey: target } : {}) }, worker)
        assert.deepEqual([report.nodeKey, report.late], [target, true])
        await assert.rejects(next.callTool("mission_report", { ...input, taskKey: started ? "scan" : "future" }, worker), /assigned task/)
        const saved = (await store.get(id))!
        assert.deepEqual(saved.reports, [...before.reports, report])
        assert.deepEqual(saved.nodes, before.nodes)
        assert.equal(saved.nodes[0]?.summary, "Before")
        assert.equal(next.prompts.length, 0)
      } finally { await next.dispose() }
    })
  }

  for (const original of ["blocked", "running"]) for (const action of ["report", "stop"]) {
    it(`keeps a current assignment after V2 Stop (${original}, ${action})`, async () => {
      const storage = await calendarFixture(1000, true, action === "report" ? "active" : "paused",
        original === "blocked" ? "blocked" : undefined, false)
      const worker = "ses_worker", coordinator = "ses_watch"
      const store = new MissionStoreV3(storage, project, directory)
      const { workerOrder: _, workerExecution: _execution, ...converted } = (await store.get(id))!
      const node = { ...converted.nodes[0]!, status: "running", summaryStatus: "running", summary: "Reassigned", updatedAt: 2500 }
      await storage.set(`missions-v3/${token}/${id}`, { ...converted, runs: [], nodes: [node], revision: 2, updatedAt: 2500,
        reports: converted.reports.map(({ late: _late, ...r }) => r) } as Schema.Json)
      await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 2000, missionIDs: [] })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 3000)
      const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
      try {
        h.sessions.set(coordinator, { id: coordinator, projectID: project, title: "Watch" })
        h.sessions.set(worker, { id: worker, projectID: project, title: "Scan", parentID: coordinator })
        const before = (await store.get(id))!
        assert.deepEqual(before.nodes, [node])
        assert.equal(before.runs.at(-1)?.status, "stopped")
        if (action === "stop") {
          await h.callRpc("control", { missionID: id, action: "stop", expectedRevision: before.revision })
          assert.deepEqual(h.interruptedSessions.sort(), [coordinator, worker].sort())
          assert.equal((await store.get(id))!.nodes[0]?.status, "cancelled")
        } else {
          const { report } = await h.callTool("mission_report", { outcome: "completed", summary: "After" }, worker)
          assert.deepEqual([report.nodeKey, report.late], ["scan", false])
          const saved = (await store.get(id))!
          assert.deepEqual([saved.nodes[0]?.status, saved.nodes[0]?.summary], ["completed", "After"])
        }
        assert.equal(h.prompts.length, 0)
      } finally { await h.dispose() }
    })
  }

  for (const mode of ["ready", "blocked", "running", "pending", "retained", "cancelled", "coordinator"]) {
    it(`inactive assignment requires an explicit worker on open work (${mode})`, async () => {
      const storage = await calendarFixture(1000, true, "active", "blocked", false)
      const coordinator = "ses_watch", worker = "ses_worker"
      const store = new MissionStoreV3(storage, project, directory)
      const sessions = new Map([coordinator, worker].map(sid => [sid, { id: sid, title: sid, projectID: project }]))
      const load = () => createMockPluginHarness({ storageData: storage.data, sessions, skipStartupReconcile: true })
      let h = await load()
      try {
        await h.callRpc("control", { missionID: id, action: "start" })
        const update = (fields: Record<string, unknown>) =>
          h.callTool("mission_task", { action: "update", key: "scan", ...fields }, coordinator)
        const input = { outcome: "completed", summary: "After" }
        const runtime = new MissionRuntimeV3(h.ctx, store)
        const previous = await runtime.resolveSessionContext(worker)
        assert.equal(previous.taskKey, "scan")
        if (mode === "pending") await h.callTool("mission_task", { action: "create", key: "gate" }, coordinator)
        const status = mode === "retained" || mode === "coordinator" ? "ready" : mode
        await update({ status, ...(mode !== "retained" ? { sessionID: worker } : {}), ...(mode === "pending" ? { blockedBy: ["gate"] } : {}) })
        await h.dispose()
        h = await load()
        if (mode === "cancelled") await assert.rejects(update({ status: "ready", sessionID: worker }), /cancelled/)
        if (mode === "pending") {
          const waiting = await store.get(id)
          await assert.rejects(h.callTool("mission_report", input, worker))
          assert.deepEqual(await store.get(id), waiting)
          await h.callTool("mission_report", { ...input, taskKey: "gate" }, coordinator)
        }
        const before = (await store.get(id))!
        assert.equal(before.nodes[0]?.summary, "Before")
        const evidence = mode === "retained" || mode === "cancelled"
        if (!evidence) {
          // A report admitted by the old context must not complete the new assignment.
          await assert.rejects(new MissionRuntimeV3(h.ctx, store).report({
            missionID: id, callerSessionID: worker, taskKey: previous.taskKey, workerTaskID: previous.taskID,
            workerOrder: previous.workerOrder, outcome: "failed", summary: "Old evidence",
          }), /changed/)
          assert.deepEqual(await store.get(id), before)
        }
        const { report } = mode === "coordinator"
          ? await h.callTool("mission_report", { ...input, taskKey: "scan" }, coordinator)
          : await h.callTool("mission_report", input, worker)
        const saved = (await store.get(id))!
        assert.deepEqual([report.nodeKey, report.late], ["scan", evidence])
        assert.deepEqual(saved.reports, [...before.reports, report])
        if (evidence) assert.deepEqual(saved.nodes, before.nodes)
        else assert.deepEqual([saved.nodes[0]?.status, saved.nodes[0]?.summary], ["completed", "After"])
        assert.deepEqual(h.prompts.map(p => p.sessionID), evidence || mode === "coordinator" ? [] : [coordinator])
      } finally { await h.dispose() }
    })
  }

  for (const keep of ["first", "scan", "both", "chain"]) {
    it(`dependency archive respects the last dispatch of a stopped calendar (${keep})`, async () => {
      const storage = await calendarFixture(1000, true, "active", "reuse")
      const worker = "ses_worker", coordinator = "ses_watch"
      const input = { outcome: "failed", summary: "Evidence" }
      const store = new MissionStoreV3(storage, project, directory)
      for (const reload of [false, true]) {
        const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
        try {
          h.sessions.set(coordinator, { id: coordinator, projectID: project, title: "Watch" })
          h.sessions.set(worker, { id: worker, projectID: project, title: "Worker" })
          if (!reload) {
            if (keep === "chain") {
              await h.callTool("mission_task", { action: "create", key: "middle", status: "completed", blockedBy: ["first"] }, coordinator)
            }
            const blockedBy = keep === "both" ? ["first", "scan"] : [keep === "chain" ? "middle" : keep]
            await h.callTool("mission_task", { action: "create", key: "child", blockedBy }, coordinator)
            assert.equal((await h.callTool("mission_report", input, worker)).report.nodeKey, "scan")
            await h.callRpc("control", { missionID: id, action: "start" })
          }
          const before = (await store.get(id))!
          const sent = h.prompts.length
          if (keep === "first" || keep === "chain") {
            assert.deepEqual(before.nodes.map(n => n.key), keep === "chain" ? ["first", "middle", "child"] : ["first", "child"])
            assert.equal(before.nodes[0]?.summary, "Keep")
            assert.ok(before.reports.some(r => r.nodeKey?.endsWith(":scan") && r.summary === "Evidence" && r.late))
            for (const fields of [{}, { taskKey: "first" }, { taskKey: "scan" }]) {
              await assert.rejects(h.callTool("mission_report", { ...input, ...fields }, worker), /assigned task worker/)
            }
            await assert.rejects(h.callTool("mission_task", { action: "interrupt", key: "first" }, coordinator))
            assert.deepEqual(h.interruptedSessions, [])
            assert.deepEqual(await store.get(id), before)
          } else {
            const { report } = await h.callTool("mission_report", input, worker)
            assert.deepEqual([report.nodeKey, report.late], ["scan", true])
          }
          assert.equal(h.prompts.length, sent)
          if (reload && (keep === "first" || keep === "chain")) {
            await h.callTool("mission_task", { action: "create", key: "scan", status: "running", sessionID: worker }, coordinator)
            const { report } = await h.callTool("mission_report", input, worker)
            assert.deepEqual([report.nodeKey, report.late], ["scan", false])
            assert.equal(h.prompts.at(-1)?.sessionID, coordinator)
          }
        } finally { await h.dispose() }
      }
    })
  }

  for (const scenario of ["retired", "blocked", "manual placeholder"] as const) {
    it(`calendar binding accepts evidence only for a stopped worker (${scenario})`, async () => {
      const storage = await calendarFixture(1000, true, "active", scenario)
      const worker = "ses_worker"
      const read = () => new MissionStoreV3(storage, project, directory).get(id)
      const before = (await read())!
      for (const explicit of [false, true]) {
        const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
        try {
          h.sessions.set(worker, { id: worker, projectID: project, title: "Work" })
          const tools = { mission_manage: {}, mission_task: {}, mission_read: {}, mission_report: {} }
          await Effect.runPromise(h.contextHooks[0]!({ sessionID: worker, tools, system: [] }))
          assert.deepEqual(Object.keys(tools).sort(), ["mission_read", "mission_report"])
          await assert.rejects(h.callTool("mission_manage", { action: "update", missionID: id, title: "Wrong" }, worker), /not allowed/)
          const { report } = await h.callTool("mission_report", { outcome: "failed", summary: "Late evidence",
            ...(explicit ? { missionID: id, taskKey: "scan" } : {}) }, worker)
          assert.deepEqual([report.nodeKey, report.late], ["scan", true])
          const saved = (await read())!
          assert.deepEqual(saved.nodes, before.nodes)
          assert.deepEqual(saved.reports.at(-1), report)
          await assert.rejects(h.callTool("mission_task", { action: "interrupt", key: "scan" }, "ses_watch"))
          assert.deepEqual([h.prompts, h.interruptedSessions], [[], []])
        } finally { await h.dispose() }
      }
    })
  }

  for (const mode of ["active", "tied", "archive", "delete"]) {
    it(`calendar binding cannot fall back to another history (${mode})`, async () => {
      const active = mode === "active"
      const storage = await calendarFixture(1000, true, "active")
      const store = new MissionStoreV3(storage, project, directory)
      const doc = (await store.get(id))!
      const other = "msn_earlier"
      const task = { ...doc.nodes[0]!, id: "tsk_first", key: "first", status: active ? "running" : "completed", summary: "First" }
      await storage.set(`missions-v3/${token}/${other}`, { ...doc, id: other, rootID: other, sessionID: "ses_earlier",
        status: active ? "running" : "completed", nodes: [task], workerOrder: {}, workerExecution: {}, reports: [], schedules: [], runs: [] } as Schema.Json)
      const input = { outcome: "failed", summary: "Late evidence" }
      for (const reload of [false, true]) {
        const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
        try {
          if (!reload && (mode === "archive" || mode === "delete")) {
            h.sessions.set("ses_watch", { id: "ses_watch", projectID: project, title: "Watch" })
            await h.callRpc("control", { missionID: id, action: mode === "archive" ? "start" : "delete", deleteSessions: false })
          }
          const report = h.callTool("mission_report", input, "ses_worker")
          if (active) {
            assert.equal((await report).report.nodeKey, "first")
            await assert.rejects(h.callTool("mission_report", { ...input, missionID: id, taskKey: "scan" }, "ses_worker"), /assigned Mission/)
          } else {
            await assert.rejects(report, /ambiguous/i)
            await assert.rejects(h.callTool("mission_manage", { action: "update", missionID: other, title: "Wrong" }, "ses_worker"), /ambiguous/i)
            assert.equal((await store.get(other))!.nodes[0]!.summary, "First")
          }
          if (active || mode === "tied") assert.deepEqual(await store.get(id), doc)
          else if (reload) {
            const next = await h.callRpc("create", { title: "Next", objective: "Next" })
            await h.callTool("mission_task", { action: "create", key: "next", sessionID: "ses_worker", status: "running" }, next.sessionID)
            assert.equal((await h.callTool("mission_report", input, "ses_worker")).report.nodeKey, "next")
          }
        } finally { await h.dispose() }
      }
    })
  }

  for (const [status, scenario, repair] of [
    ["active"], ["paused"], ["active", "reopened"], ["active", "blocked"], ["paused", "blocked", true],
    ["active", "manual placeholder"], ["paused", "manual placeholder", true],
  ] as const) it(`routes a reassigned worker after calendar Stop (${status}, ${scenario}, repair=${!!repair})`, async () => {
    const storage = await calendarFixture(1000, true, status, scenario)
    if (repair) {
      const key = `missions-v3/${token}/${id}`
      const stored = storage.data.get(key) as unknown as MissionDocV3
      const { workerOrder: _, workerExecution: _execution, uncountedPassTasks: _uncounted, ...old } = stored
      const nodes = [{ ...old.nodes[0]!, status: "completed", summary: "Late", updatedAt: 1400 }]
      await storage.set(key, { ...old, nodes, runs: [], reports: old.reports.map(({ late: _late, ...r }) => r) } as Schema.Json)
      await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 2000, missionIDs: [] })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 3000)
    }
    const doc = (await new MissionStoreV3(storage, project, directory).get(id))!
    assert.equal(doc.status, status === "active" ? "idle" : "paused")
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const owner = await h.callRpc("create", { title: "New", objective: "Next" })
      await h.callTool("mission_task", { action: "create", key: "new", status: "running", sessionID: "ses_worker" }, owner.sessionID)
      const { report } = await h.callTool("mission_report", { outcome: "progress", summary: "Next" }, "ses_worker")
      assert.equal(report.nodeKey, "new")
      assert.equal(h.prompts.at(-1)?.sessionID, owner.sessionID)
      if (scenario === "manual placeholder") {
        assert.deepEqual([doc.id, doc.launches, doc.runs], [id, 0, []])
        assert.deepEqual(doc.reports.map(r => [r.summary, r.late]), [["Late", true]])
        h.sessions.set(doc.sessionID!, { id: doc.sessionID!, title: "Watch", projectID: project })
        const { mission: prepared } = await h.callTool("mission_task",
          { action: "create", key: "prepared", status: "completed", summary: "Keep" }, doc.sessionID!)
        assert.ok(!("uncountedPassTasks" in prepared))
        if (status === "paused") await h.callRpc("control", { missionID: id, action: "start" })
        else assert.equal((await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: "cal:cal_watch" }, doc.sessionID!)).outcome, "fired")
        const { mission } = await h.callTool("mission_task", { action: "create", key: "scan" }, doc.sessionID!)
        assert.deepEqual([mission.launches, mission.runs.length], [1, 1])
        assert.equal((await new MissionStoreV3(storage, project, directory).get(id))!.uncountedPassTasks, undefined)
        assert.deepEqual(mission.nodes.map((n: { key: string }) => n.key), ["prepared", "scan"])
        assert.equal(mission.nodes[0].summary, "Keep")
        assert.notEqual(mission.nodes[1].id, doc.nodes[0]!.id)
        assert.equal(mission.nodes[1].summary, undefined)
        assert.deepEqual(mission.reports, [{ ...doc.reports[0], nodeKey: `${doc.nodes[0]!.id}:scan` }])
      } else assert.equal(doc.runs.at(-1)?.status, "stopped")
      assert.equal(doc.nodes[0]?.sessionID, "ses_worker")
      assert.equal(doc.nodes[0]?.status, scenario === "blocked" ? "blocked" : "cancelled")
      assert.equal(doc.nodes[0]?.summary, scenario === "blocked" ? "Before" : undefined)
    } finally { await h.dispose() }
  })

  for (const action of ["pause", "stop"]) for (const launch of ["start", "resume"]) {
    it(`checks the parent before a migrated calendar ${launch} after ${action}`, async () => {
      const storage = launch === "resume" ? await calendarFixture(1000) : await calendarFixture(null, false)
      const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Check" })
        await h.callRpc("control", { missionID: parent.id, action })
        const before = await h.callRpc("update", { missionID: id, parentID: parent.id })
        assert.equal(before.sessionID, launch === "resume" ? "ses_watch" : undefined)
        const commands = h.commands.length
        const sessions = [...h.sessions.keys()]
        for (let i = 0; i < 2; i++) {
          await assert.rejects(h.callRpc("control", { missionID: id, action: launch }), { data: { code: "conflict" } })
        }
        const child = (await h.callRpc("document", { missionID: id })).mission
        assert.deepEqual([child.sessionID, child.revision, [...h.sessions.keys()]], [before.sessionID, before.revision, sessions])
        assert.deepEqual([child.status, h.commands.length - commands, h.goals.get(child.sessionID)?.status], ["paused", 0, undefined])
        await h.callRpc("update", { missionID: id, parentID: null })
        const { mission } = await h.callRpc("control", { missionID: id, action: launch })
        assert.equal(h.goals.get(mission.sessionID)?.status, "active")
      } finally { await h.dispose() }
    })
  }

  it("releases a new calendar session when an ancestor move wins during Start", async () => {
    const storage = await calendarFixture(null, false)
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check" })
      await h.callRpc("control", { missionID: parent.id, action: "pause" })
      const draft = await h.callRpc("create", { title: "Draft", objective: "Check", start: false })
      await h.callRpc("update", { missionID: id, parentID: draft.id })
      const sessions = [...h.sessions.keys()]
      const create = h.ctx.session.create
      Object.assign(h.ctx.session, {
        create: (i: Parameters<typeof create>[0]) => create(i).pipe(Effect.tap(() =>
          Effect.promise(() => h.callRpc("update", { missionID: draft.id, parentID: parent.id })))),
      })
      await assert.rejects(h.callRpc("control", { missionID: id, action: "start" }), { data: { code: "conflict" } })
      assert.equal((await h.callRpc("document", { missionID: id })).mission.rootID, parent.id)
      assert.deepEqual([...h.sessions.keys()], sessions)
    } finally { await h.dispose() }
  })
})
