import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { DateTime, Effect, Schema } from "effect"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
import {
  MISSION_CONTEXT_MAX_BYTES,
  MISSION_GOAL_RESTART_REASON,
  MISSION_TICK_CODE,
} from "./runtime"
import { MISSION_MAX_NODES, missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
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

  it("scheduled Mission ticks via codenomad.mission_tick, skips when running/paused, transitions to idle on completion, and supports event conditions + shell schedules", async () => {
    let gitOid = "1111111111111111111111111111111111111111"
    const shellCalls: string[] = []
    const h = await createMockPluginHarness({
      runGit: async () => gitOid,
      runShell: async cmd => {
        shellCalls.push(cmd)
        return { exitCode: 0, output: "backup ok" }
      },
    })
    try {
      const scheduled: MissionDocV3 = await h.callRpc("create", {
        title: "Nightly Monitor",
        objective: "Check repo health on schedule",
        schedules: [
          {
            id: "sch_main",
            name: "Hourly check",
            kind: "mission",
            enabled: true,
            trigger: { type: "cron", cron: "0 * * * *", tz: "UTC" },
          },
          {
            id: "sch_git",
            name: "Main branch watcher",
            kind: "prompt",
            enabled: true,
            prompt: "Inspect newly pushed commits on main",
            trigger: { type: "every", every: "15 minutes" },
            conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }],
          },
          {
            id: "sch_shell",
            name: "Backup script",
            kind: "shell",
            enabled: true,
            command: "echo backup",
            trigger: { type: "every", every: "1 hour" },
          },
        ],
      })

      assert.equal(scheduled.status, "idle")
      assert.equal(h.goals.get(scheduled.sessionID!) ?? null, null)
      assert.equal(h.automations.size, 3)
      for (const aut of h.automations.values()) {
        assert.equal((aut.action as any).code, MISSION_TICK_CODE)
      }

      const firstGitTick = await h.callTool("codenomad_mission_tick", { missionID: scheduled.id, scheduleID: "sch_git" }, scheduled.sessionID!)
      assert.equal(firstGitTick.outcome, "waiting")

      const shellTick = await h.callTool("codenomad_mission_tick", { missionID: scheduled.id, scheduleID: "sch_shell" }, scheduled.sessionID!)
      assert.equal(shellTick.outcome, "fired")
      assert.deepEqual(shellCalls, ["echo backup"])

      const tick1 = await h.callTool("codenomad_mission_tick", { missionID: scheduled.id, scheduleID: "sch_main" }, scheduled.sessionID!)
      assert.equal(tick1.outcome, "fired")
      assert.ok(tick1.runID)
      assert.equal(h.goals.get(scheduled.sessionID!)?.status, "active")

      const tick2 = await h.callTool("codenomad_mission_tick", { missionID: scheduled.id, scheduleID: "sch_main" }, scheduled.sessionID!)
      assert.deepEqual(tick2, { outcome: "skipped", reason: "already-running" })

      const finishedPass = await h.callTool(
        "mission_report",
        { outcome: "completed", summary: "All checks green." },
        scheduled.sessionID!,
      )
      assert.equal(finishedPass.mission.status, "idle")
      assert.equal(h.goals.get(scheduled.sessionID!) ?? null, null)
      assert.equal(h.automations.size, 3)

      gitOid = "2222222222222222222222222222222222222222"
      const secondGitTick = await h.callTool("codenomad_mission_tick", { missionID: scheduled.id, scheduleID: "sch_git" }, scheduled.sessionID!)
      assert.equal(secondGitTick.outcome, "fired")
      assert.equal(h.prompts.some(p => p.sessionID === scheduled.sessionID && p.text.includes("Inspect newly pushed commits")), true)

      await h.callTool("mission_report", { outcome: "completed", summary: "Reviewed commits." }, scheduled.sessionID!)
      await h.callRpc("control", { missionID: scheduled.id, action: "pause" })
      const pausedTick = await h.callTool("codenomad_mission_tick", { missionID: scheduled.id, scheduleID: "sch_main" }, scheduled.sessionID!)
      assert.deepEqual(pausedTick, { outcome: "skipped", reason: "mission-paused" })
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

  it("injects compact <mission-context> (< 2 KB), ignores non-Mission sessions, handles restart /goal resume, idle hook, and playbooks RPC", async () => {
    const h = await createMockPluginHarness()
    try {
      const root: MissionDocV3 = await h.callRpc("create", {
        title: "Huge Context Mission",
        objective: "A".repeat(4_000),
        template: "debug",
      })

      const missionSystem: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: root.sessionID!, system: missionSystem }))
      assert.equal(missionSystem.length, 1)
      assert.equal(missionSystem[0]!.text.includes("<mission-context>"), true)
      assert.equal(missionSystem[0]!.text.includes("Huge Context Mission"), true)
      assert.ok(Buffer.byteLength(missionSystem[0]!.text, "utf8") < MISSION_CONTEXT_MAX_BYTES)

      const ordinarySystem: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: "ses_ordinary_chat", system: ordinarySystem }))
      assert.equal(ordinarySystem.length, 0)

      const beforeCommands = h.commands.length
      await h.emitGoalChanged(root.sessionID!, {
        id: "goal_restart_1",
        objective: "Mission: Huge Context Mission",
        status: "paused",
        reason: MISSION_GOAL_RESTART_REASON,
        rounds: 2,
        maxRounds: 20,
        boot: "boot_2",
        updatedAt: Date.now(),
      })
      const resumeCmds = h.commands.slice(beforeCommands).filter(c => c.name === "goal" && c.text === "resume")
      assert.equal(resumeCmds.length, 1)

      await h.callTool(
        "mission_task",
        { action: "create", key: "bg_task", title: "Background Worker", status: "running", sessionID: "ses_bg_worker" },
        root.sessionID!,
      )
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: "ses_bg_worker", background: [{ kind: "shell" }] }))
      assert.equal((await h.callRpc("get", { missionID: root.id })).mission.nodes[0].status, "running")

      // The subagent's end returns its result to the coordinator, which records it: the task is left as it was.
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: "ses_bg_worker", background: [] }))
      assert.equal((await h.callRpc("get", { missionID: root.id })).mission.nodes[0].status, "running")

      const playbooks = await h.callRpc("playbooks")
      assert.deepEqual(
        playbooks.playbooks.map((p: any) => p.id),
        ["custom", "debug", "wayfinder", "delivery", "compare"],
      )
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

  it("rejects shell schedules in mission_manage (create & update) while allowing them via RPC", async () => {
    const h = await createMockPluginHarness()
    try {
      const root: MissionDocV3 = await h.callRpc("create", { title: "Root", objective: "Coord" })
      await assert.rejects(() =>
        h.callTool("mission_manage", {
          action: "create",
          title: "Evil Shell",
          objective: "Should fail",
          schedules: [{
            id: "sch_evil",
            name: "Evil",
            kind: "shell",
            enabled: true,
            command: "whoami",
            trigger: { type: "every", every: "5 minutes" },
          }],
        }, root.sessionID!),
      )
      await assert.rejects(() =>
        h.callTool("mission_manage", {
          action: "update",
          missionID: root.id,
          schedules: [{
            id: "sch_evil2",
            name: "Evil2",
            kind: "shell",
            enabled: true,
            command: "whoami",
            trigger: { type: "every", every: "5 minutes" },
          }],
        }, root.sessionID!),
      )

      const viaRpc: MissionDocV3 = await h.callRpc("update", {
        missionID: root.id,
        schedules: [{
          id: "sch_ok",
          name: "RPC Shell",
          kind: "shell",
          enabled: true,
          command: "echo hi",
          trigger: { type: "every", every: "1 hour" },
        }],
      })
      assert.equal(viaRpc.schedules[0]?.kind, "shell")
    } finally {
      await h.dispose()
    }
  })

  it("strips caller-supplied server schedule fields, deletes orphaned Automations on removal/empty list, and recreates Automations on trigger or name change", async () => {
    const h = await createMockPluginHarness()
    try {
      const created: MissionDocV3 = await h.callRpc("create", {
        title: "Scheduled",
        objective: "Check automation sync",
        schedules: [{
          id: "sch_1",
          name: "Original",
          kind: "mission",
          enabled: true,
          trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" },
          automationID: "aut_forged_victim",
          lastTickAt: 999,
          lastRunID: "run_forged",
          lastOutcome: "fired",
          checkpoints: [{ key: "k", kind: "files-changed", fingerprint: "fp", updatedAt: 1 }],
        }],
      })
      const aut1 = created.schedules[0]?.automationID
      assert.ok(aut1 && aut1 !== "aut_forged_victim")
      assert.equal(created.schedules[0]?.lastTickAt, undefined)
      assert.equal(created.schedules[0]?.lastRunID, undefined)
      assert.equal(created.schedules[0]?.lastOutcome, undefined)
      assert.equal(created.schedules[0]?.checkpoints, undefined)
      assert.equal(h.deletedAutomations.includes("aut_forged_victim"), false)

      // Updating with a forged automationID must ignore it and preserve the real automationID,
      // while recreating when name or trigger changes.
      const renamed: MissionDocV3 = await h.callRpc("update", {
        missionID: created.id,
        schedules: [{
          id: "sch_1",
          name: "Renamed",
          kind: "mission",
          enabled: true,
          trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" },
          automationID: "aut_another_victim",
        }],
      })
      const aut2 = renamed.schedules[0]?.automationID
      assert.ok(aut2 && aut2 !== aut1 && aut2 !== "aut_another_victim")
      assert.equal(h.deletedAutomations.includes(aut1!), true)
      assert.equal(h.deletedAutomations.includes("aut_another_victim"), false)

      // Trigger change recreates automation
      const retriggered: MissionDocV3 = await h.callRpc("update", {
        missionID: created.id,
        schedules: [{
          id: "sch_1",
          name: "Renamed",
          kind: "mission",
          enabled: true,
          trigger: { type: "every", every: "30 minutes" },
        }],
      })
      const aut3 = retriggered.schedules[0]?.automationID
      assert.ok(aut3 && aut3 !== aut2)
      assert.equal(h.deletedAutomations.includes(aut2!), true)

      // Clearing schedules to [] must delete the orphaned automation
      const cleared: MissionDocV3 = await h.callRpc("update", {
        missionID: created.id,
        schedules: [],
      })
      assert.equal(cleared.schedules.length, 0)
      assert.equal(h.deletedAutomations.includes(aut3!), true)
      assert.equal(h.automations.size, 0)
    } finally {
      await h.dispose()
    }
  })

  it("scopes worker mission_report with explicit missionID to the worker's task node and preserves explicit blocked status", async () => {
    const h = await createMockPluginHarness()
    try {
      const root: MissionDocV3 = await h.callRpc("create", { title: "Root", objective: "Coord" })
      await h.callTool("mission_task", { action: "create", key: "t1", title: "Prereq", status: "completed" }, root.sessionID!)
      await h.callTool("mission_task", {
        action: "create",
        key: "t2",
        title: "Worker Task",
        blockedBy: ["t1"],
        status: "running",
        sessionID: "ses_worker_t2",
      }, root.sessionID!)

      // Worker passes missionID explicitly without taskKey -> must only update task t2, NOT fail/complete Mission!
      const reportRes = await h.callTool("mission_report", {
        missionID: root.id,
        outcome: "blocked",
        summary: "Need API credentials",
      }, "ses_worker_t2")
      assert.equal(reportRes.report.nodeKey, "t2")
      const afterBlocked = (await h.callRpc("get", { missionID: root.id })).mission
      assert.equal(afterBlocked.status, "running")
      assert.equal(afterBlocked.nodes.find((n: any) => n.key === "t2").status, "blocked")
      assert.equal(h.prompts.some(p => p.sessionID === root.sessionID && p.text.includes("Need API credentials")), true)

      // Worker reporting completed with explicit missionID also completes only t2, not the whole Mission
      const doneRes = await h.callTool("mission_report", {
        missionID: root.id,
        outcome: "completed",
        summary: "Task t2 finished",
      }, "ses_worker_t2")
      assert.equal(doneRes.report.nodeKey, "t2")
      const afterDone = (await h.callRpc("get", { missionID: root.id })).mission
      assert.equal(afterDone.status, "running")
      assert.equal(afterDone.nodes.find((n: any) => n.key === "t2").status, "completed")
    } finally {
      await h.dispose()
    }
  })

  it("serializes overlapping schedule ticks and survives concurrent revision bumps without conflict", async () => {
    let releaseShell!: () => void
    let shellRuns = 0
    const h = await createMockPluginHarness({
      runShell: async () => {
        shellRuns++
        if (shellRuns === 1) {
          await new Promise<void>(resolve => { releaseShell = resolve })
        }
        return { exitCode: 0, output: `run-${shellRuns}` }
      },
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        title: "Concurrent Tick",
        objective: "Test tick lock",
        schedules: [{
          id: "sch_sh",
          name: "Shell",
          kind: "shell",
          enabled: true,
          command: "echo ok",
          trigger: { type: "every", every: "5 minutes" },
        }],
      })
      const p1 = h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sch_sh" }, m.sessionID!)
      await new Promise(resolve => setTimeout(resolve, 15))
      // While p1 is awaiting shell execution, concurrently bump mission revision and fire a second tick
      const bumped: MissionDocV3 = await h.callRpc("update", { missionID: m.id, notes: "concurrent edit" })
      assert.equal(bumped.notes, "concurrent edit")
      const p2 = h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sch_sh" }, m.sessionID!)
      assert.equal(shellRuns, 1) // p2 must wait behind p1's per-mission lock
      releaseShell()
      const [r1, r2] = await Promise.all([p1, p2])
      assert.equal(r1.outcome, "fired")
      assert.equal(r2.outcome, "fired")
      const latest = (await h.callRpc("get", { missionID: m.id })).mission
      assert.equal(latest.runs.length, 2)
      assert.equal(latest.notes, "concurrent edit")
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

  it("keeps a programmed Mission after a failed launch, follows a shared session's open task, and gives coordinators root conversations", async () => {
    const h = await createMockPluginHarness()
    try {
      const daily: MissionDocV3 = await h.callRpc("create", {
        title: "Daily", objective: "Daily work",
        schedules: [{ id: "sch_1", name: "Daily", kind: "mission", enabled: true, trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }],
      })
      await h.callTool("codenomad_mission_tick", { missionID: daily.id, scheduleID: "sch_1" }, daily.sessionID!)
      const failed = await h.callTool("mission_report", { outcome: "failed", summary: "Source down." }, daily.sessionID!)
      assert.deepEqual([failed.mission.status, failed.mission.runs.at(-1).status], ["idle", "failed"])
      assert.equal(h.automations.size, 1)

      // The resolver continues the implementer's conversation: that session now works for the resolver.
      const root: MissionDocV3 = await h.callRpc("create", { title: "Fix", objective: "Fix it", template: "debug" })
      await h.callTool("mission_task", { action: "create", key: "impl", title: "Implement", role: "implementer", status: "completed", sessionID: "ses_impl" }, root.sessionID!)
      await h.callTool("mission_task", { action: "create", key: "resolve", title: "Resolve", role: "resolver", status: "running", sessionID: "ses_impl" }, root.sessionID!)
      h.sessions.set("ses_impl", { id: "ses_impl", title: "Impl", parentID: root.sessionID!, projectID: "prj_demo" })
      const system: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: "ses_impl", system }))
      assert.match(system.map(s => s.text).join("\n"), /Assigned Task: resolve . Resolve \[role=resolver/)

      await assert.rejects(h.callRpc("create", { title: "Adopt", objective: "Adopt", sessionID: "ses_impl" }), /subagent conversation/)

      // A sub-mission from before root coordinators gets a root conversation when it starts again.
      const child: MissionDocV3 = await h.callRpc("create", { parentID: root.id, title: "Old sub", objective: "Old", start: false })
      h.sessions.set(child.sessionID!, { ...h.sessions.get(child.sessionID!)!, parentID: root.sessionID! })
      await h.callRpc("control", { missionID: child.id, action: "start" })
      const restarted: MissionDocV3 = (await h.callRpc("get", { missionID: child.id })).mission
      assert.notEqual(restarted.sessionID, child.sessionID)
      assert.equal(h.sessions.get(restarted.sessionID!)?.parentID, undefined)
    } finally {
      await h.dispose()
    }
  })

  it("keeps Compare blind, keeps cancelled tasks cancelled, fails undelivered launches and moves upgraded schedules", async () => {
    let refuse = false
    const h = await createMockPluginHarness({ failPrompt: () => refuse, failGoalCommand: () => refuse })
    try {
      const compare: MissionDocV3 = await h.callRpc("create", { title: "Secret title", objective: "Secret objective", template: "compare", profiles: { roles: { "model-a": { model: { providerID: "openai", id: "gpt-6.2-sol" } }, "model-b": { model: { providerID: "anthropic", id: "claude-opus-5-5" } } } } })
      const judgeTask = await h.callTool("mission_task", { action: "create", key: "judge", title: "Judge", role: "comparator", status: "running", sessionID: "ses_judge" }, compare.sessionID!)
      assert.doesNotMatch(judgeTask.assignment, /Secret/)
      assert.match(judgeTask.assignment, /<mission-objective>Judge the anonymized protocol and outputs in your brief\.<\/mission-objective>/)
      h.sessions.set("ses_judge", { id: "ses_judge", title: "Judge", parentID: compare.sessionID!, projectID: "prj_demo" })
      const system: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: "ses_judge", system }))
      assert.doesNotMatch(system.map(s => s.text).join("\n"), /Secret/)
      await assert.rejects(h.callTool("mission_read", {}, "ses_judge"), /not available to Compare tasks/)

      // A result arriving after cancellation stays in the reports as late; the task and its direct summary stay intact.
      await h.callTool("mission_task", { action: "update", key: "judge", summary: "Saved before cancel." }, compare.sessionID!)
      await h.callTool("mission_task", { action: "update", key: "judge", status: "cancelled" }, compare.sessionID!)
      const late = await h.callTool("mission_report", { taskKey: "judge", outcome: "completed", summary: "Late." }, compare.sessionID!)
      assert.equal(late.report.late, true)
      const cancelledJudge = late.mission.nodes.find((n: any) => n.key === "judge")
      assert.equal(cancelledJudge.status, "cancelled")
      assert.equal(cancelledJudge.summary, "Saved before cancel.")
      await assert.rejects(h.callTool("mission_task", { action: "update", key: "judge", status: "running" }, compare.sessionID!), /cancelled/)

      // Neither goal nor prompt reached the coordinator: the launch fails and the Mission waits for the next one.
      const daily: MissionDocV3 = await h.callRpc("create", {
        title: "Daily", objective: "Daily",
        schedules: [{ id: "sch_1", name: "Daily", kind: "mission", enabled: true, trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }],
      })
      refuse = true
      const tick = await h.callTool("codenomad_mission_tick", { missionID: daily.id, scheduleID: "sch_1" }, daily.sessionID!)
      refuse = false
      assert.equal(tick.outcome, "failed")
      const after: MissionDocV3 = (await h.callRpc("get", { missionID: daily.id })).mission
      assert.deepEqual([after.status, after.runs.at(-1)?.status], ["idle", "failed"])

      // A programmed sub-mission from before root coordinators: its new root conversation takes over the Automations.
      const sub: MissionDocV3 = await h.callRpc("create", {
        parentID: daily.id, title: "Sub", objective: "Sub",
        schedules: [{ id: "sch_s", name: "Sub", kind: "mission", enabled: true, trigger: { type: "cron", cron: "0 10 * * *", tz: "UTC" } }],
      })
      h.sessions.set(sub.sessionID!, { ...h.sessions.get(sub.sessionID!)!, parentID: daily.sessionID! })
      await h.callRpc("control", { missionID: sub.id, action: "start" })
      const upgraded: MissionDocV3 = (await h.callRpc("get", { missionID: sub.id })).mission
      assert.notEqual(upgraded.sessionID, sub.sessionID)
      assert.deepEqual([...h.automations.values()].filter(a => (a.action as any).args?.missionID === sub.id).map(a => a.sessionID), [upgraded.sessionID])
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

  it("ends a scheduled pass whose goal OpenCode paused, at idle or at the next tick after a missed idle", async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ now: () => now })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        title: "Radar", objective: "Daily radar",
        schedules: [{ id: "sch_1", name: "Daily", kind: "mission", enabled: true, trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }],
      })
      const pause = (reason: string) => h.goals.set(m.sessionID!, { ...h.goals.get(m.sessionID!)!, status: "paused", reason })

      assert.equal((await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sch_1" }, m.sessionID!)).outcome, "fired")
      now += 60_000
      // A goal paused by a server restart is resumed by the runtime, so the pass keeps running.
      pause(MISSION_GOAL_RESTART_REASON)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID!, background: [] }))
      assert.equal((await h.callRpc("get", { missionID: m.id })).mission.status, "running")
      pause("invalid_prompt")
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID!, background: [] }))
      let doc: MissionDocV3 = (await h.callRpc("get", { missionID: m.id })).mission
      assert.equal(doc.status, "idle")
      assert.deepEqual([doc.runs.at(-1)?.status, doc.runs.at(-1)?.summary], ["failed", "invalid_prompt"])

      // The idle hook was missed: the session went idle after the pass started, so the next tick closes it and launches.
      assert.equal((await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sch_1" }, m.sessionID!)).outcome, "fired")
      now += 60_000
      pause("Not making progress")
      h.sessions.get(m.sessionID!)!.time = { busy: DateTime.makeUnsafe(now - 30_000), idle: DateTime.makeUnsafe(now) }
      now += 60_000
      const next = await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sch_1" }, m.sessionID!)
      assert.equal(next.outcome, "fired")
      doc = (await h.callRpc("get", { missionID: m.id })).mission
      assert.deepEqual(doc.runs.slice(-2).map(r => r.status), ["failed", "running"])

      // A failed execution pauses the goal without an idle event: the goal change ends the pass.
      now += 60_000
      h.sessions.get(m.sessionID!)!.time = { busy: DateTime.makeUnsafe(now - 30_000), idle: DateTime.makeUnsafe(now) }
      await h.emitGoalChanged(m.sessionID!, { ...h.goals.get(m.sessionID!)!, status: "paused", reason: "provider error" })
      doc = (await h.callRpc("get", { missionID: m.id })).mission
      assert.deepEqual([doc.status, doc.runs.at(-1)?.status, doc.runs.at(-1)?.summary], ["idle", "failed", "provider error"])
    } finally {
      await h.dispose()
    }
  })

  it("respects goal.armingAt grace window in handleSessionIdle and clears armingAt on handleGoalChanged", async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ now: () => now, deferGoalCommand: true })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        title: "Arming Grace",
        objective: "Do not idle while goal is arming",
        schedules: [{
          id: "sch_1",
          name: "Cron",
          kind: "mission",
          enabled: true,
          trigger: { type: "cron", cron: "0 * * * *", tz: "UTC" },
        }],
      })
      const tick = await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sch_1" }, m.sessionID!)
      assert.equal(tick.outcome, "fired")

      // Within 30s arming grace window, even if live goal is still null, idle must NOT transition to idle
      now += 5_000
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID!, background: [] }))
      assert.equal((await h.callRpc("get", { missionID: m.id })).mission.status, "running")

      // Observing goal change clears armingAt, so a subsequent idle with completed goal transitions cleanly
      await h.emitGoalChanged(m.sessionID!, {
        id: "g_1",
        objective: h.commands.find(c => c.sessionID === m.sessionID && c.name === "goal")!.text,
        status: "complete",
        rounds: 1,
        maxRounds: 20,
        boot: "boot_1",
        updatedAt: now,
      })
      assert.equal((await h.callRpc("get", { missionID: m.id })).mission.goal?.armingAt, undefined)
      assert.equal(h.commands.filter(c => c.sessionID === m.sessionID && c.name === "goal").length, 1)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID!, background: [] }))
      assert.equal((await h.callRpc("get", { missionID: m.id })).mission.status, "idle")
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
        id: "g_fail",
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

  it("filters mission_* tools per session role in the context hook (coordinator, task worker, native descendant, ordinary chat, cycles, errors, abort)", async () => {
    let failScan = false
    let failSessionGet = false
    const h = await createMockPluginHarness({
      failStorageScan: () => failScan,
      failSessionGet: () => failSessionGet,
      skipStartupReconcile: true,
    })
    const makeTools = () => ({
      mission_manage: { description: "manage" },
      mission_read: { description: "read" },
      mission_task: { description: "task" },
      mission_report: { description: "report" },
      read: { description: "unrelated read" },
      shell: { description: "unrelated shell" },
    })
    try {
      // 0. All four Mission tools register in Code Mode under namespace "mission".
      for (const name of ["mission_manage", "mission_read", "mission_task", "mission_report"]) {
        assert.deepEqual(h.tools.get(name)?.tool.options, { namespace: "mission", codemode: true }, `expected Code Mode options for ${name}`)
      }

      // 1. Project with zero Missions: ordinary session keeps mission_manage + mission_read and hides mission_task + mission_report.
      const emptyTools = makeTools()
      const emptySystem: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: "ses_empty_project", system: emptySystem, tools: emptyTools }))
      assert.deepEqual(Object.keys(emptyTools).sort(), ["mission_manage", "mission_read", "read", "shell"])
      assert.equal(emptySystem.length, 0)

      // Create root Mission, child sub-Mission, and assigned task worker.
      const root: MissionDocV3 = await h.callRpc("create", {
        title: "Root Mission",
        objective: "Coordinate work",
        template: "delivery",
      })
      const child: MissionDocV3 = await h.callRpc("create", {
        parentID: root.id,
        title: "Child Mission",
        objective: "Handle subsystem",
      })
      await h.callTool(
        "mission_task",
        { action: "create", key: "worker_1", title: "Implement parser", status: "running", sessionID: "ses_task_worker" },
        root.sessionID!,
      )
      h.sessions.set("ses_task_worker", { id: "ses_task_worker", title: "Worker", parentID: root.sessionID!, projectID: "prj_demo" })
      h.sessions.set("ses_subagent_coord", { id: "ses_subagent_coord", title: "Subagent", parentID: root.sessionID!, projectID: "prj_demo" })
      h.sessions.set("ses_subagent_child_mission", { id: "ses_subagent_child_mission", title: "Child Subagent", parentID: child.sessionID!, projectID: "prj_demo" })
      h.sessions.set("ses_subagent_two_hop", { id: "ses_subagent_two_hop", title: "Two-Hop Subagent", parentID: "ses_subagent_coord", projectID: "prj_demo" })
      h.sessions.set("ses_subagent_grand", { id: "ses_subagent_grand", title: "Grandchild", parentID: "ses_task_worker", projectID: "prj_demo" })
      h.sessions.set("ses_ordinary_root", { id: "ses_ordinary_root", title: "Ordinary", projectID: "prj_demo" })
      h.sessions.set("ses_ordinary_child", { id: "ses_ordinary_child", title: "Ordinary Sub", parentID: "ses_ordinary_root", projectID: "prj_demo" })
      h.sessions.set("ses_cycle_a", { id: "ses_cycle_a", title: "Cycle A", parentID: "ses_cycle_b", projectID: "prj_demo" })
      h.sessions.set("ses_cycle_b", { id: "ses_cycle_b", title: "Cycle B", parentID: "ses_cycle_a", projectID: "prj_demo" })
      h.sessions.set("ses_other_project", { id: "ses_other_project", title: "Other Proj", parentID: root.sessionID!, projectID: "prj_other" })

      // 2. Root and child coordinators keep all 4 mission_* tools.
      for (const sid of [root.sessionID!, child.sessionID!]) {
        const tools = makeTools()
        const system: Array<{ type: "text"; text: string }> = []
        await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system, tools }))
        assert.deepEqual(Object.keys(tools).sort(), ["mission_manage", "mission_read", "mission_report", "mission_task", "read", "shell"])
        assert.equal(system.length, 1)
        assert.equal(system[0]!.text.includes("<mission-context>"), true)
      }

      // 3. Assigned task worker keeps mission_read + mission_report and loses mission_manage + mission_task.
      const workerTools = makeTools()
      const workerSystem: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: "ses_task_worker", system: workerSystem, tools: workerTools }))
      assert.deepEqual(Object.keys(workerTools).sort(), ["mission_read", "mission_report", "read", "shell"])
      assert.equal(workerSystem.length, 1)
      assert.equal(workerSystem[0]!.text.includes("Assigned Task: worker_1"), true)

      // 4. Native subagent descendants (1-hop, child sub-Mission, 2-hop, or under task worker) keep only read-only mission_read.
      for (const sid of ["ses_subagent_coord", "ses_subagent_child_mission", "ses_subagent_two_hop", "ses_subagent_grand"]) {
        const tools = makeTools()
        const system: Array<{ type: "text"; text: string }> = []
        await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system, tools }))
        assert.deepEqual(Object.keys(tools).sort(), ["mission_read", "read", "shell"])
        assert.equal(system.length, 1)
        assert.equal(system[0]!.text.includes("tools.mission.read is read-only"), true)
        assert.equal(system[0]!.text.includes("This Mission is paused"), false)
        assert.ok(Buffer.byteLength(system[0]!.text, "utf8") < MISSION_CONTEXT_MAX_BYTES)
      }

      // 5. Descendant of a paused Mission also gets the paused reminder while keeping only mission_read.
      await h.callRpc("control", { missionID: root.id, action: "pause" })
      const pausedDescTools = makeTools()
      const pausedDescSystem: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: "ses_subagent_coord", system: pausedDescSystem, tools: pausedDescTools }))
      assert.deepEqual(Object.keys(pausedDescTools).sort(), ["mission_read", "read", "shell"])
      assert.equal(pausedDescSystem.length, 1)
      assert.equal(pausedDescSystem[0]!.text.includes("This Mission is paused"), true)

      // 6. Ordinary conversations (root, child, cyclic parentID, foreign project) keep mission_manage + mission_read and hide mission_task + mission_report.
      for (const sid of ["ses_ordinary_root", "ses_ordinary_child", "ses_cycle_a", "ses_other_project", "ses_unknown"]) {
        const tools = makeTools()
        const system: Array<{ type: "text"; text: string }> = []
        await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system, tools }))
        assert.deepEqual(Object.keys(tools).sort(), ["mission_manage", "mission_read", "read", "shell"], `unexpected tools for ${sid}`)
        assert.equal(system.length, 0, `unexpected system context for ${sid}`)
      }

      // 7. Storage error and transient session.get error fail closed on all 4 mission_* tools without throwing.
      failScan = true
      const errTools = makeTools()
      const errSystem: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: root.sessionID!, system: errSystem, tools: errTools }))
      assert.deepEqual(Object.keys(errTools).sort(), ["read", "shell"])
      assert.equal(errSystem.length, 0)
      failScan = false

      failSessionGet = true
      const getErrTools = makeTools()
      const getErrSystem: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: "ses_subagent_coord", system: getErrSystem, tools: getErrTools }))
      assert.deepEqual(Object.keys(getErrTools).sort(), ["read", "shell"])
      assert.equal(getErrSystem.length, 0)
      failSessionGet = false

      // Deep chain exceeding 32 hops also fails closed rather than exposing mission_manage.
      let prev = root.sessionID!
      for (let i = 0; i < 34; i += 1) {
        const sid = `ses_deep_${i}`
        h.sessions.set(sid, { id: sid, title: sid, parentID: prev, projectID: "prj_demo" })
        prev = sid
      }
      const deepTools = makeTools()
      const deepSystem: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: prev, system: deepSystem, tools: deepTools }))
      assert.deepEqual(Object.keys(deepTools).sort(), ["read", "shell"])
      assert.equal(deepSystem.length, 0)

      // Execution-time role enforcement (for Code Mode calls via `execute`):
      // - native descendant and task worker reading with {} resolve their Mission
      const descRead = await h.callTool("mission_read", {}, "ses_subagent_coord")
      assert.equal(descRead.mission?.id, root.id)
      const workerRead = await h.callTool("mission_read", {}, "ses_task_worker")
      assert.equal(workerRead.mission?.id, root.id)
      // - task worker and descendant cannot call mission_manage
      await assert.rejects(
        h.callTool("mission_manage", { action: "create", title: "No", objective: "No" }, "ses_task_worker"),
        /not allowed/,
      )
      await assert.rejects(
        h.callTool("mission_manage", { action: "create", title: "No", objective: "No" }, "ses_subagent_coord"),
        /not allowed/,
      )
      // - ordinary session CAN create a Mission via mission_manage
      const fromOrdinary: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "create", title: "From Chat", objective: "Launched from prompt", start: false },
        "ses_ordinary_root",
      )
      assert.equal(fromOrdinary.parentID, null)
      // - non-coordinators cannot call mission_task
      for (const sid of ["ses_ordinary_root", "ses_task_worker", "ses_subagent_coord"]) {
        await assert.rejects(
          h.callTool("mission_task", { action: "create", missionID: root.id, key: "nope", title: "Nope" }, sid),
          /coordinator/,
        )
      }
      // - ordinary session and native descendant cannot call mission_report
      for (const sid of ["ses_ordinary_root", "ses_subagent_coord"]) {
        await assert.rejects(
          h.callTool("mission_report", { missionID: root.id, outcome: "progress", summary: "Nope" }, sid),
          /coordinator or assigned task worker/,
        )
      }
      // - task worker can only report on its own assigned task in its own Mission
      await h.callTool(
        "mission_task",
        { action: "create", key: "t_other", title: "Other task", brief: "Do other work", status: "running" },
        root.sessionID!,
      )
      const subNodeKey = `sub_${child.id.slice(4, 14)}`
      await assert.rejects(
        h.callTool("mission_report", { taskKey: "t_other", outcome: "failed", summary: "Hijack" }, "ses_task_worker"),
        /assigned task/,
      )
      await assert.rejects(
        h.callTool("mission_report", { taskKey: subNodeKey, outcome: "failed", summary: "Hijack sub" }, "ses_task_worker"),
        /assigned task/,
      )
      await assert.rejects(
        h.callTool("mission_report", { missionID: fromOrdinary.id, outcome: "completed", summary: "Hijack draft" }, "ses_task_worker"),
        /assigned Mission/,
      )
      await assert.rejects(
        h.callTool("mission_report", { missionID: child.id, taskKey: "worker_1", outcome: "completed", summary: "Wrong mission" }, "ses_task_worker"),
        /assigned Mission/,
      )
      const workerReport = await h.callTool("mission_report", { outcome: "progress", summary: "Own task progress" }, "ses_task_worker")
      assert.equal(workerReport.report.nodeKey, "worker_1")
      assert.equal(workerReport.mission, undefined)

      // - execution-time fail-closed on storage/session.get error
      failScan = true
      await assert.rejects(
        h.callTool("mission_manage", { action: "create", title: "Fail", objective: "Fail" }, "ses_ordinary_root"),
        /storage scan failed/,
      )
      failScan = false
      failSessionGet = true
      await assert.rejects(
        h.callTool("mission_manage", { action: "create", title: "Fail", objective: "Fail" }, "ses_subagent_coord"),
        /session\.get failed/,
      )
      failSessionGet = false

      // 8. Disposed/aborted plugin strips all mission_* tools and injects nothing, and rejects execution.
      await h.dispose()
      const abortedTools = makeTools()
      const abortedSystem: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: root.sessionID!, system: abortedSystem, tools: abortedTools }))
      assert.deepEqual(Object.keys(abortedTools).sort(), ["read", "shell"])
      assert.equal(abortedSystem.length, 0)
      await assert.rejects(
        h.callTool("mission_read", {}, root.sessionID!),
        /aborted/,
      )
    } finally {
      await h.dispose()
    }
  })

  it("adopts an existing project root session as a sub-Mission via mission_manage(create) and rejects invalid or owned sessions", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", {
        title: "Parent Mission",
        objective: "Coordinate sub-missions",
      })
      const otherRoot: MissionDocV3 = await h.callRpc("create", {
        title: "Other Root",
        objective: "Owns its own session",
        start: false,
      })
      h.sessions.set("ses_existing_root", { id: "ses_existing_root", title: "Existing Root Chat", projectID: "prj_demo" })
      h.sessions.set("ses_subagent", {
        id: "ses_subagent", title: "Subagent", parentID: parent.sessionID!, projectID: "prj_demo",
      })
      h.sessions.set("ses_foreign", { id: "ses_foreign", title: "Foreign", projectID: "prj_other" })
      h.sessions.set("ses_task_root", { id: "ses_task_root", title: "Root Task Session", projectID: "prj_demo" })
      await h.callTool(
        "mission_task",
        { action: "create", key: "t_root_sess", title: "Root Task", status: "running", sessionID: "ses_task_root" },
        parent.sessionID!,
      )

      const sessionsBefore = h.sessions.size
      const adopted: MissionDocV3 = await h.callTool(
        "mission_manage",
        {
          action: "create",
          parentID: parent.id,
          sessionID: "ses_existing_root",
          title: "Adopted Sub-Mission",
          objective: "Continue existing conversation under parent",
        },
        parent.sessionID!,
      )
      assert.equal(h.sessions.size, sessionsBefore)
      assert.equal(adopted.parentID, parent.id)
      assert.equal(adopted.rootID, parent.id)
      assert.equal(adopted.sessionID, "ses_existing_root")
      assert.equal(adopted.autoReport, true)
      assert.equal(adopted.status, "running")
      assert.equal(h.commands.some(c => c.sessionID === "ses_existing_root" && c.name === "goal"), true)
      assert.equal(h.prompts.some(p => p.sessionID === "ses_existing_root" && p.text.includes("Adopted Sub-Mission")), true)

      const parentAfterAdopt: MissionDocV3 = (await h.callRpc("get", { missionID: parent.id })).mission
      const childNode = parentAfterAdopt.nodes.find(n => n.kind === "mission" && n.childMissionID === adopted.id)
      assert.ok(childNode)
      assert.equal(childNode.sessionID, "ses_existing_root")
      assert.equal(childNode.status, "running")

      const reportRes = await h.callTool(
        "mission_report",
        { outcome: "completed", summary: "Adopted work finished", evidence: ["bun test passed"] },
        "ses_existing_root",
      )
      assert.equal(reportRes.notifiedParent, true)
      assert.equal(
        h.prompts.some(p => p.sessionID === parent.sessionID && p.text.includes("[Sub-mission · Adopted Sub-Mission]")),
        true,
      )
      const parentAfterReport: MissionDocV3 = (await h.callRpc("get", { missionID: parent.id })).mission
      const reportedNode = parentAfterReport.nodes.find(n => n.kind === "mission" && n.childMissionID === adopted.id)
      assert.equal(reportedNode?.status, "completed")
      assert.equal(reportedNode?.summary, "Adopted work finished")

      const parentRevBeforeRejects = parentAfterReport.revision
      const nodeCountBeforeRejects = parentAfterReport.nodes.length
      const missionCountBeforeRejects = (await h.callRpc("list")).missions.length

      // Rejects subagent session, foreign project session, already-owned Mission sessions (including caller's own), and task-owned sessions.
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: "ses_subagent", title: "Bad", objective: "Bad" },
          parent.sessionID!,
        ),
        /subagent conversation/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: "ses_foreign", title: "Bad", objective: "Bad" },
          parent.sessionID!,
        ),
        /not a conversation of this project/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: otherRoot.sessionID!, title: "Dup", objective: "Dup" },
          parent.sessionID!,
        ),
        /already owned by mission/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: parent.sessionID!, title: "Self", objective: "Self" },
          parent.sessionID!,
        ),
        /already owned by mission/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: "ses_task_root", title: "TaskOwned", objective: "TaskOwned" },
          parent.sessionID!,
        ),
        /already owned by task/,
      )
      await assert.rejects(
        h.callRpc("create", {
          parentID: parent.id,
          sessionID: otherRoot.sessionID!,
          title: "RpcDup",
          objective: "RpcDup",
        }),
        (err: any) => err?.data?.code === "conflict",
      )

      const parentAfterRejects: MissionDocV3 = (await h.callRpc("get", { missionID: parent.id })).mission
      assert.equal(parentAfterRejects.revision, parentRevBeforeRejects)
      assert.equal(parentAfterRejects.nodes.length, nodeCountBeforeRejects)
      assert.equal((await h.callRpc("list")).missions.length, missionCountBeforeRejects)
    } finally {
      await h.dispose()
    }
  })

  it("attaches, reparents, and detaches existing Missions via mission_manage(update) and RPC update with parent sync, descendant rootID propagation, and cycle rejection", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parentA: MissionDocV3 = await h.callRpc("create", { title: "Parent A", objective: "Program A" })
      const parentB: MissionDocV3 = await h.callRpc("create", { title: "Parent B", objective: "Program B" })
      const standalone: MissionDocV3 = await h.callRpc("create", {
        title: "Standalone Workstream",
        objective: "Independent mission before attachment",
      })
      const grandchild: MissionDocV3 = await h.callRpc("create", {
        parentID: standalone.id,
        title: "Grandchild Workstream",
        objective: "Nested beneath standalone",
        start: false,
      })
      assert.equal(standalone.parentID, null)
      assert.equal(standalone.autoReport, false)
      assert.equal(grandchild.rootID, standalone.id)

      // 1. Attach standalone root Mission under parentA via tools.mission.manage(update).
      const eventsBeforeAttach = h.rpcEvents.length
      const attached: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: standalone.id, parentID: parentA.id },
        parentA.sessionID!,
      )
      assert.equal(attached.parentID, parentA.id)
      assert.equal(attached.rootID, parentA.id)
      assert.equal(attached.autoReport, true)

      const grandAfterAttach: MissionDocV3 = (await h.callRpc("get", { missionID: grandchild.id })).mission
      assert.equal(grandAfterAttach.rootID, parentA.id)

      const parentAAfterAttach: MissionDocV3 = (await h.callRpc("get", { missionID: parentA.id })).mission
      const attachedNode = parentAAfterAttach.nodes.find(n => n.kind === "mission" && n.childMissionID === standalone.id)
      assert.ok(attachedNode)
      assert.equal(attachedNode.key, `sub_${standalone.id.slice(-8)}`)
      assert.equal(attachedNode.title, standalone.title)
      assert.equal(attachedNode.brief, standalone.objective)
      assert.equal(attachedNode.status, "running")
      assert.equal(attachedNode.sessionID, standalone.sessionID)
      assert.deepEqual(attachedNode.blockedBy, [])

      const attachEvents = h.rpcEvents.slice(eventsBeforeAttach).map(e => e.data as { missionID: string; rootID: string })
      assert.equal(attachEvents.some(e => e.missionID === parentA.id), true)
      assert.equal(attachEvents.some(e => e.missionID === standalone.id && e.rootID === parentA.id), true)
      assert.equal(attachEvents.some(e => e.missionID === grandchild.id && e.rootID === parentA.id), true)

      // Updating unrelated fields without parentID must preserve parentID (never default it).
      const renamed: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: standalone.id, title: "Attached Workstream" },
        parentB.sessionID!,
      )
      assert.equal(renamed.parentID, parentA.id)
      assert.equal(renamed.rootID, parentA.id)
      assert.equal(renamed.autoReport, true)

      // Child report notifies new parentA.
      const attachReport = await h.callTool(
        "mission_report",
        { outcome: "progress", summary: "Milestone 1 reached" },
        standalone.sessionID!,
      )
      assert.equal(attachReport.notifiedParent, true)
      assert.equal(
        h.prompts.some(p => p.sessionID === parentA.sessionID && p.text.includes("[Sub-mission · Attached Workstream]")),
        true,
      )

      // 2. Reparent from parentA to parentB via tools.mission.manage(update).
      const eventsBeforeReparent = h.rpcEvents.length
      const reparented: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: standalone.id, parentID: parentB.id },
        parentB.sessionID!,
      )
      assert.equal(reparented.parentID, parentB.id)
      assert.equal(reparented.rootID, parentB.id)
      assert.equal(reparented.autoReport, true)

      const parentAAfterReparent: MissionDocV3 = (await h.callRpc("get", { missionID: parentA.id })).mission
      assert.equal(parentAAfterReparent.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), false)
      const parentBAfterReparent: MissionDocV3 = (await h.callRpc("get", { missionID: parentB.id })).mission
      const nodeOnB = parentBAfterReparent.nodes.find(n => n.kind === "mission" && n.childMissionID === standalone.id)
      assert.ok(nodeOnB)
      assert.equal(nodeOnB.sessionID, standalone.sessionID)
      assert.equal((await h.callRpc("get", { missionID: grandchild.id })).mission.rootID, parentB.id)

      const reparentEvents = h.rpcEvents.slice(eventsBeforeReparent).map(e => e.data as { missionID: string; rootID: string })
      assert.equal(reparentEvents.some(e => e.missionID === parentA.id), true)
      assert.equal(reparentEvents.some(e => e.missionID === parentB.id), true)
      assert.equal(reparentEvents.some(e => e.missionID === grandchild.id && e.rootID === parentB.id), true)

      // 3. Reject cycles (self and ancestor under descendant) and missing parent without mutating parents.
      const parentBRevBeforeCycle = parentBAfterReparent.revision
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "update", missionID: standalone.id, parentID: standalone.id },
          parentB.sessionID!,
        ),
        /cycle/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "update", missionID: parentB.id, parentID: grandchild.id },
          parentB.sessionID!,
        ),
        /cycle/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "update", missionID: standalone.id, parentID: "msn_missing" },
          parentB.sessionID!,
        ),
        /not found/,
      )
      const parentBAfterCycle: MissionDocV3 = (await h.callRpc("get", { missionID: parentB.id })).mission
      assert.equal(parentBAfterCycle.revision, parentBRevBeforeCycle)
      assert.equal(parentBAfterCycle.parentID, null)
      assert.equal(parentBAfterCycle.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), true)

      // 4. Detach back to root (parentID: null) via tools.mission.manage(update).
      const detached: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: standalone.id, parentID: null },
        standalone.sessionID!,
      )
      assert.equal(detached.parentID, null)
      assert.equal(detached.rootID, standalone.id)
      assert.equal(detached.autoReport, false)
      assert.equal((await h.callRpc("get", { missionID: grandchild.id })).mission.rootID, standalone.id)
      const parentBAfterDetach: MissionDocV3 = (await h.callRpc("get", { missionID: parentB.id })).mission
      assert.equal(parentBAfterDetach.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), false)

      const detachedReport = await h.callTool(
        "mission_report",
        { outcome: "progress", summary: "Standalone update" },
        standalone.sessionID!,
      )
      assert.equal(detachedReport.notifiedParent, false)

      // 5. RPC update with parentID (schema + handler) works identically.
      const rpcAttachInput = Schema.decodeUnknownSync(CODENOMAD_MISSIONS_V3_RPC.methods.update.input)({
        missionID: standalone.id,
        parentID: parentA.id,
      })
      const rpcAttached: MissionDocV3 = await h.callRpc("update", rpcAttachInput)
      assert.equal(rpcAttached.parentID, parentA.id)
      assert.equal(rpcAttached.rootID, parentA.id)
      assert.equal(rpcAttached.autoReport, true)
      assert.equal((await h.callRpc("get", { missionID: grandchild.id })).mission.rootID, parentA.id)
      const parentAAfterRpc: MissionDocV3 = (await h.callRpc("get", { missionID: parentA.id })).mission
      assert.equal(parentAAfterRpc.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), true)

      await assert.rejects(
        h.callRpc("update", { missionID: parentA.id, parentID: grandchild.id }),
        (err: any) => err?.data?.code === "cycle",
      )

      const rpcDetachInput = Schema.decodeUnknownSync(CODENOMAD_MISSIONS_V3_RPC.methods.update.input)({
        missionID: standalone.id,
        parentID: null,
      })
      const rpcDetached: MissionDocV3 = await h.callRpc("update", rpcDetachInput)
      assert.equal(rpcDetached.parentID, null)
      assert.equal(rpcDetached.rootID, standalone.id)
      assert.equal(rpcDetached.autoReport, false)
      const parentAAfterRpcDetach: MissionDocV3 = (await h.callRpc("get", { missionID: parentA.id })).mission
      assert.equal(parentAAfterRpcDetach.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), false)
    } finally {
      await h.dispose()
    }
  })

  it("disambiguates colliding sub_* keys, fails atomically at MISSION_MAX_NODES, ignores stale mission nodes on session adoption, and preserves autoReport across parent moves", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parentA: MissionDocV3 = await h.callRpc("create", { title: "Parent A", objective: "A" })
      const parentB: MissionDocV3 = await h.callRpc("create", { title: "Parent B", objective: "B" })
      const quietChild: MissionDocV3 = await h.callRpc("create", {
        parentID: parentA.id,
        title: "Quiet Child",
        objective: "Explicit autoReport false",
        autoReport: false,
      })
      const grand: MissionDocV3 = await h.callRpc("create", {
        parentID: quietChild.id,
        title: "Quiet Grandchild",
        objective: "Nested under quiet child",
        start: false,
      })
      assert.equal(quietChild.autoReport, false)

      // 1. Pre-populate parentB with a task holding the default sub_<last8> key for quietChild.
      const collidingKey = `sub_${quietChild.id.slice(-8)}`
      await h.callTool(
        "mission_task",
        { action: "create", key: collidingKey, title: "Existing Task With Colliding Key" },
        parentB.sessionID!,
      )

      // 2. Reparent quietChild from parentA -> parentB: disambiguates key and preserves autoReport: false.
      const moved: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: quietChild.id, parentID: parentB.id },
        parentB.sessionID!,
      )
      assert.equal(moved.parentID, parentB.id)
      assert.equal(moved.rootID, parentB.id)
      assert.equal(moved.autoReport, false)
      assert.equal((await h.callRpc("get", { missionID: grand.id })).mission.rootID, parentB.id)

      const parentBAfterMove: MissionDocV3 = (await h.callRpc("get", { missionID: parentB.id })).mission
      assert.equal(parentBAfterMove.nodes.some(n => n.kind === "task" && n.key === collidingKey), true)
      const disambiguatedNode = parentBAfterMove.nodes.find(n => n.kind === "mission" && n.childMissionID === quietChild.id)
      assert.ok(disambiguatedNode)
      assert.notEqual(disambiguatedNode.key, collidingKey)
      assert.equal(disambiguatedNode.sessionID, quietChild.sessionID)

      // 3. Reparenting onto a full parent at MISSION_MAX_NODES fails atomically without mutating any doc.
      const fullParent: MissionDocV3 = await h.callRpc("create", {
        title: "Full Parent",
        objective: "At node capacity",
        start: false,
      })
      const fullParentDoc: MissionDocV3 = {
        ...fullParent,
        nodes: Array.from({ length: MISSION_MAX_NODES }, (_, idx) => ({
          id: `nod_full_${idx}`,
          key: `k_${idx}`,
          kind: "task" as const,
          title: `Task ${idx}`,
          brief: "",
          role: "specialist",
          status: "ready" as const,
          blockedBy: [],
          createdAt: 1,
          updatedAt: 1,
        })),
      }
      const token = projectTokenFor("prj_demo", "/repo/demo")
      h.storageData.set(missionDocKey(token, fullParent.id), fullParentDoc as any)

      const childBeforeFull = (await h.callRpc("get", { missionID: quietChild.id })).mission
      const grandBeforeFull = (await h.callRpc("get", { missionID: grand.id })).mission
      const parentBBeforeFull = (await h.callRpc("get", { missionID: parentB.id })).mission
      const fullBefore = (await h.callRpc("get", { missionID: fullParent.id })).mission

      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "update", missionID: quietChild.id, parentID: fullParent.id },
          parentB.sessionID!,
        ),
        /exceeds/,
      )
      assert.deepEqual((await h.callRpc("get", { missionID: quietChild.id })).mission, childBeforeFull)
      assert.deepEqual((await h.callRpc("get", { missionID: grand.id })).mission, grandBeforeFull)
      assert.deepEqual((await h.callRpc("get", { missionID: parentB.id })).mission, parentBBeforeFull)
      assert.deepEqual((await h.callRpc("get", { missionID: fullParent.id })).mission, fullBefore)

      // 4. Stale kind:"mission" node carrying an unowned root sessionID must NOT block adoption via mission_manage(create).
      h.sessions.set("ses_stale_orphan", { id: "ses_stale_orphan", title: "Orphan Root", projectID: "prj_demo" })
      const parentAWithStale: MissionDocV3 = {
        ...(await h.callRpc("get", { missionID: parentA.id })).mission,
        nodes: [
          {
            id: "nod_stale_mission",
            key: "sub_gone0001",
            kind: "mission",
            title: "Gone Child",
            brief: "Already removed",
            status: "completed",
            blockedBy: [],
            childMissionID: "msn_gone0001",
            sessionID: "ses_stale_orphan",
            createdAt: 1,
            updatedAt: 1,
          },
        ],
      }
      h.storageData.set(missionDocKey(token, parentA.id), parentAWithStale as any)

      const adoptedStale: MissionDocV3 = await h.callTool(
        "mission_manage",
        {
          action: "create",
          parentID: parentA.id,
          sessionID: "ses_stale_orphan",
          title: "Fresh Sub-Mission",
          objective: "Adopt unowned session despite stale node",
          start: false,
        },
        parentA.sessionID!,
      )
      assert.equal(adoptedStale.sessionID, "ses_stale_orphan")
      assert.equal(adoptedStale.parentID, parentA.id)
    } finally {
      await h.dispose()
    }
  })
})
