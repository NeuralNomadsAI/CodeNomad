import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON } from "./runtime"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness } from "./test-harness"

describe("MissionRuntimeV3 & missionsV3Plugin", () => {
  it("creates root Mission, spawns child sub-Mission, delegates task, and reports upward to parent automatically", async () => {
    const h = await createMockPluginHarness()
    try {
      const root: MissionDocV3 = await h.callRpc("create", {
        title: "Ship v3",
        objective: "Build and verify recursive Missions v3",
        template: "delivery",
      })
      assert.equal(root.status, "running")
      assert.equal(root.parentID, null)
      assert.equal(root.rootID, root.id)
      assert.ok(root.sessionID)
      assert.equal(h.commands.some(c => c.sessionID === root.sessionID && c.name === "goal"), true)
      assert.equal(h.prompts.some(p => p.sessionID === root.sessionID && p.text.includes("Ship v3")), true)
      assert.equal(h.rpcEvents.some(e => e.name === "changed" && (e.data as any).missionID === root.id), true)

      const child: MissionDocV3 = await h.callTool(
        "mission_manage",
        {
          action: "create",
          title: "Storage Subsystem",
          objective: "Implement store and migrations",
          template: "delivery",
        },
        root.sessionID!,
      )
      assert.equal(child.parentID, root.id)
      assert.equal(child.rootID, root.id)
      assert.equal(child.autoReport, true)
      assert.ok(child.sessionID)
      assert.notEqual(child.sessionID, root.sessionID)

      const parentTree = await h.callTool("mission_read", {}, root.sessionID!)
      assert.equal(parentTree.mission.nodes.length, 1)
      assert.equal(parentTree.mission.nodes[0].kind, "mission")
      assert.equal(parentTree.mission.nodes[0].childMissionID, child.id)
      assert.equal(parentTree.mission.nodes[0].status, "running")
      assert.equal(parentTree.rollup.totalMissions, 2)

      await h.callTool(
        "mission_task",
        {
          action: "create",
          key: "write_store",
          title: "Write MissionStoreV3",
          brief: "Implement CAS store with cycle checks",
          role: "implementer",
          status: "running",
          sessionID: "ses_worker_store",
        },
        child.sessionID!,
      )

      const workerReport = await h.callTool(
        "mission_report",
        {
          outcome: "completed",
          summary: "MissionStoreV3 implemented with 100% passing unit tests.",
          evidence: ["bun test store.test.ts: 6 pass"],
        },
        "ses_worker_store",
      )
      assert.equal(workerReport.mission, undefined)
      assert.equal(h.prompts.some(p => p.sessionID === child.sessionID && p.text.includes("[Task · Write MissionStoreV3]")), true)

      const childReport = await h.callTool(
        "mission_report",
        {
          outcome: "completed",
          summary: "Storage subsystem ready and verified.",
          evidence: ["typecheck: 0 errors"],
          next: ["Wire RPC handlers"],
        },
        child.sessionID!,
      )
      assert.equal(childReport.mission.status, "completed")
      assert.equal(childReport.notifiedParent, true)

      const updatedParent = await h.callRpc("get", { missionID: root.id })
      assert.equal(updatedParent.mission.nodes[0].status, "completed")
      assert.equal(updatedParent.mission.nodes[0].summary, "Storage subsystem ready and verified.")
      const upwardPrompt = h.prompts.find(
        p => p.sessionID === root.sessionID && p.text.startsWith("[Sub-mission · Storage Subsystem]\n\nStorage subsystem ready and verified."),
      )
      assert.ok(upwardPrompt)
      assert.equal(upwardPrompt.delivery, "queue")
    } finally {
      await h.dispose()
    }
  })

  it("cascades pause, resume, stop, and delete across nested sub-Missions and their Automations", async () => {
    const h = await createMockPluginHarness()
    try {
      const root: MissionDocV3 = await h.callRpc("create", { title: "Root", objective: "Top level" })
      const child: MissionDocV3 = await h.callRpc("create", {
        parentID: root.id,
        title: "Child",
        objective: "Mid level",
        schedules: [{
          id: "sch_c",
          name: "Child cron",
          kind: "mission",
          enabled: true,
          trigger: { type: "cron", cron: "0 8 * * *", tz: "UTC" },
        }],
      })
      const grand: MissionDocV3 = await h.callRpc("create", {
        parentID: child.id,
        title: "Grandchild",
        objective: "Leaf level",
        schedules: [{
          id: "sch_g",
          name: "Grand cron",
          kind: "mission",
          enabled: true,
          trigger: { type: "every", every: "30 minutes" },
        }],
      })
      assert.equal(h.automations.size, 2)

      await h.callRpc("control", { missionID: root.id, action: "pause" })
      assert.equal(h.automations.size, 0)
      assert.equal((await h.callRpc("get", { missionID: root.id })).mission.status, "paused")
      assert.equal((await h.callRpc("get", { missionID: child.id })).mission.status, "paused")
      assert.equal((await h.callRpc("get", { missionID: grand.id })).mission.status, "paused")
      assert.equal(h.goals.get(root.sessionID!)?.status, "paused")

      await h.callRpc("control", { missionID: root.id, action: "resume" })
      assert.equal(h.automations.size, 2)
      assert.equal((await h.callRpc("get", { missionID: root.id })).mission.status, "running")
      assert.equal((await h.callRpc("get", { missionID: child.id })).mission.status, "idle")
      assert.equal((await h.callRpc("get", { missionID: grand.id })).mission.status, "idle")

      await h.callRpc("control", { missionID: child.id, action: "stop" })
      assert.equal(h.automations.size, 0)
      assert.equal((await h.callRpc("get", { missionID: root.id })).mission.status, "running")
      assert.equal((await h.callRpc("get", { missionID: child.id })).mission.status, "stopped")
      assert.equal((await h.callRpc("get", { missionID: grand.id })).mission.status, "stopped")

      const deleted = await h.callRpc("delete", { missionID: root.id })
      assert.deepEqual(new Set(deleted.affectedIDs), new Set([root.id, child.id, grand.id]))
      assert.deepEqual((await h.callRpc("list")).missions, [])
      assert.equal(h.removedSessions.includes(root.sessionID!), true)
      assert.equal(h.removedSessions.includes(child.sessionID!), true)
      assert.equal(h.removedSessions.includes(grand.sessionID!), true)
    } finally {
      await h.dispose()
    }
  })

  it("supports mission_task update & interrupt, child deletion unlinking from parent, and local files-changed condition", async () => {
    const fs = await import("node:fs/promises")
    const os = await import("node:os")
    const path = await import("node:path")
    const { evaluateConditions } = await import("./events")

    const tmpRoot = await fs.mkdtemp(path.join(os.tmpdir(), "missions-v3-ev-"))
    try {
      await fs.writeFile(path.join(tmpRoot, "notes.txt"), "v1")
      const r1 = await evaluateConditions([{ kind: "files-changed", paths: ["notes.txt"] }], tmpRoot, [])
      assert.equal(r1.status, "unchanged")
      assert.equal(r1.checkpoints.length, 1)

      const r2 = await evaluateConditions([{ kind: "files-changed", paths: ["notes.txt"] }], tmpRoot, r1.checkpoints)
      assert.equal(r2.status, "unchanged")

      await fs.writeFile(path.join(tmpRoot, "notes.txt"), "v2")
      const r3 = await evaluateConditions([{ kind: "files-changed", paths: ["notes.txt"] }], tmpRoot, r2.checkpoints)
      assert.equal(r3.status, "changed")
      assert.ok(r3.summary?.includes("notes.txt"))

      const bad = await evaluateConditions([{ kind: "files-changed", paths: ["../escape.txt"] }], tmpRoot, [])
      assert.equal(bad.status, "unread")
    } finally {
      await fs.rm(tmpRoot, { recursive: true, force: true })
    }

    const h = await createMockPluginHarness()
    try {
      const root: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Manage child & task" })
      const child: MissionDocV3 = await h.callRpc("create", { parentID: root.id, title: "Disposable Child", objective: "To delete" })
      assert.equal((await h.callRpc("get", { missionID: root.id })).mission.nodes.length, 1)

      await h.callTool(
        "mission_task",
        { action: "create", key: "t_run", title: "Run job", sessionID: "ses_job_1", status: "running" },
        root.sessionID!,
      )
      await h.callTool(
        "mission_task",
        { action: "update", key: "t_run", summary: "Halfway there" },
        root.sessionID!,
      )
        h.sessions.set("ses_job_1", { id: "ses_job_1", title: "Run job", projectID: root.projectID })
        await h.callTool("mission_task", { action: "interrupt", key: "t_run" }, root.sessionID!)
      assert.equal(h.interruptedSessions.includes("ses_job_1"), true)
      const afterInterrupt = await h.callRpc("get", { missionID: root.id })
      const taskNode = afterInterrupt.mission.nodes.find((n: any) => n.key === "t_run")
      assert.equal(taskNode.status, "cancelled")

      // Deleting child removes its kind:"mission" node from parent
      await h.callRpc("delete", { missionID: child.id })
      const afterChildDelete = await h.callRpc("get", { missionID: root.id })
      assert.equal(afterChildDelete.mission.nodes.some((n: any) => n.childMissionID === child.id), false)
    } finally {
      await h.dispose()
    }
  })

  it("briefs the coordinator from playbooks.json, hands each task its role assignment, and gives sub-missions root conversations", async () => {
    const h = await createMockPluginHarness()
    try {
      const root: MissionDocV3 = await h.callRpc("create", { title: "Fix crash", objective: "Fix the crash", template: "debug" })
      const opening = h.prompts.find(p => p.sessionID === root.sessionID)!.text
      assert.match(opening, /using the Debugging playbook/)
      assert.match(opening, /Do not turn this playbook into a blind pipeline/)
      assert.match(opening, /Sub-missions: when part of the objective is a workstream of its own/)

      const created = await h.callTool("mission_task",
        { action: "create", key: "diag", title: "Diagnose", brief: "Reproduce it", role: "diagnostician" }, root.sessionID!)
      assert.match(created.assignment, /Role: Diagnostician \(diagnostician\)/)
      assert.match(created.assignment, /Deliverable: For outcome completed, return an artifact exactly shaped as \{"kind":"diagnosis"/)
      assert.match(created.assignment, /<task-brief>Reproduce it<\/task-brief>/)

      const artifact = { kind: "diagnosis", confirmedHypothesis: "race" }
      const reported = await h.callTool("mission_report",
        { taskKey: "diag", outcome: "completed", summary: "Cause found.", artifact }, root.sessionID!)
      assert.deepEqual(reported.report.artifact, artifact)

      // A sub-mission's coordinator is a root conversation, so it can delegate its own tasks.
      const child: MissionDocV3 = await h.callTool("mission_manage",
        { action: "create", parentID: root.id, title: "Sub", objective: "Own workstream" }, root.sessionID!)
      assert.equal(child.parentID, root.id)
      assert.equal(h.sessions.get(child.sessionID!)?.parentID, undefined)
    } finally {
      await h.dispose()
    }
  })

  it("runs the coordinator with its profile and tells it each role's execution", async () => {
    const h = await createMockPluginHarness()
    try {
      const coordinator = { agent: "build", model: { providerID: "anthropic", id: "claude-opus-5-5", variant: "high" } }
      const specialist = { model: { providerID: "openai", id: "gpt-6.2-sol", variant: "high" } }
      const m: MissionDocV3 = await h.callRpc("create", {
        title: "Profiled", objective: "Run with chosen models", profiles: { coordinator, roles: { specialist } },
      })
      assert.deepEqual({ agent: h.sessions.get(m.sessionID!)?.agent, model: h.sessions.get(m.sessionID!)?.model }, coordinator)

      // A conversation given to coordinate is switched before it starts.
      h.sessions.set("ses_given", { id: "ses_given", title: "Given", projectID: "prj_demo", model: specialist.model })
      await h.callRpc("create", { title: "Given", objective: "Adopt", sessionID: "ses_given", start: true, profiles: { coordinator } })
      assert.deepEqual(h.sessions.get("ses_given")?.model, coordinator.model)
      h.sessions.set("ses_foreign", { id: "ses_foreign", title: "Foreign", projectID: "prj_other" })
      await assert.rejects(h.callRpc("create", { title: "Foreign", objective: "Adopt", sessionID: "ses_foreign" }), /not a conversation of this project/)

      const system: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: m.sessionID!, system }))
      assert.match(system.map(s => s.text).join("\n"), /specialist → model openai\/gpt-6\.2-sol#high/)

      // CodeNomad rejects a whole Missions list over one profile outside its playbook, so such a profile is refused.
      await assert.rejects(h.callRpc("update", { missionID: m.id, profiles: { roles: { worker: specialist } } }), /not in the custom playbook/)
      await assert.rejects(h.callRpc("update", { missionID: m.id, template: "compare" }), /not in the compare playbook/)
      await assert.rejects(h.callRpc("create", { title: "Cmp", objective: "Compare", template: "compare" }), /two distinct models/)
      await assert.rejects(h.callRpc("create", {
        title: "Ping", objective: "Ping",
        schedules: [{ id: "sch_p", name: "Ping", kind: "prompt", enabled: true, trigger: { type: "every", every: "1 hour" } }],
      }), /prompt schedule needs a prompt/)
    } finally {
      await h.dispose()
    }
  })

  it("handles idempotent start, task interruption on stop, parent node sync, shared session preservation on delete, and failed goal command", async () => {
    let failGoal = false
    const h = await createMockPluginHarness({ failGoalCommand: () => failGoal })
    try {
      const root: MissionDocV3 = await h.callRpc("create", { title: "Root", objective: "Top" })
      const child: MissionDocV3 = await h.callRpc("create", {
        parentID: root.id,
        title: "Child",
        objective: "Sub",
        start: false,
      })
      const started = await h.callRpc("control", { missionID: child.id, action: "start" })
      assert.equal(started.mission.status, "running")
      assert.equal(started.mission.runs.length, 1)

      // Calling start again on a running Mission is an idempotent no-op
      const startAgain = await h.callRpc("control", { missionID: child.id, action: "start" })
      assert.deepEqual(startAgain.affectedIDs, [])
      assert.equal(startAgain.mission.runs.length, 1)

      // Stop interrupts running tasks, marks them cancelled, and syncs parent mission node
      h.sessions.set("ses_sub_worker", { id: "ses_sub_worker", title: "Sub Worker", projectID: child.projectID, parentID: child.sessionID })
      await h.callTool("mission_task", {
        action: "create",
        key: "t_sub",
        title: "Sub Worker",
        status: "running",
        sessionID: "ses_sub_worker",
      }, child.sessionID!)
      await h.callRpc("control", { missionID: child.id, action: "stop" })
      assert.equal(h.interruptedSessions.includes("ses_sub_worker"), true)
      const stoppedChild = (await h.callRpc("get", { missionID: child.id })).mission
      assert.equal(stoppedChild.nodes.find((n: any) => n.key === "t_sub").status, "cancelled")
      const parentAfterStop = (await h.callRpc("get", { missionID: root.id })).mission
      assert.equal(parentAfterStop.nodes.find((n: any) => n.childMissionID === child.id).status, "cancelled")

      // Deleting a child sub-Mission individually must clear/interrupt/remove child.sessionID while leaving root.sessionID intact
      await h.callRpc("delete", { missionID: child.id, deleteSessions: true })
      assert.equal(h.interruptedSessions.includes(child.sessionID!), true)
      assert.equal(h.removedSessions.includes(child.sessionID!), true)
      assert.equal(h.removedSessions.includes(root.sessionID!), false)
      const parentAfterChildDelete = (await h.callRpc("get", { missionID: root.id })).mission
      assert.equal(parentAfterChildDelete.nodes.some((n: any) => n.childMissionID === child.id), false)

      // Shared sessionID (e.g., from legacy migrated storage) is NOT removed if another surviving Mission uses it
      h.sessions.set("ses_shared", { id: "ses_shared", title: "Shared", projectID: "prj_demo" })
      const sharedA: MissionDocV3 = await h.callRpc("create", {
        title: "Shared A",
        objective: "A",
        sessionID: "ses_shared",
        start: false,
      })
      await assert.rejects(
        h.callRpc("create", {
          title: "Shared B",
          objective: "B",
          sessionID: "ses_shared",
          start: false,
        }),
        (err: any) => err?.data?.code === "conflict",
      )
      const sharedB: MissionDocV3 = {
        ...sharedA,
        id: "msn_shared_legacy_b",
        rootID: "msn_shared_legacy_b",
        title: "Shared B",
        objective: "B",
      }
      h.storageData.set(
        missionDocKey(projectTokenFor("prj_demo", "/repo/demo"), sharedB.id),
        sharedB as any,
      )
      await h.callRpc("delete", { missionID: sharedA.id, deleteSessions: true })
      assert.equal(h.removedSessions.includes("ses_shared"), false)
      await h.callRpc("delete", { missionID: sharedB.id, deleteSessions: true })
      assert.equal(h.removedSessions.includes("ses_shared"), true)

      // Failed sendGoalCommand must NOT increment restartResumes or mark goal active
      failGoal = true
      await h.emitGoalChanged(root.sessionID!, {
        id: root.goal!.goalID!,
        objective: "Root",
        status: "paused",
        reason: MISSION_GOAL_RESTART_REASON,
        rounds: 1,
        maxRounds: 20,
        boot: "boot_fail",
        updatedAt: Date.now(),
      })
      const afterFailedGoal = (await h.callRpc("get", { missionID: root.id })).mission
      assert.equal(afterFailedGoal.goal?.restartResumes, 0)
      assert.equal(afterFailedGoal.goal?.status, "paused")
    } finally {
      await h.dispose()
    }
  })
})
