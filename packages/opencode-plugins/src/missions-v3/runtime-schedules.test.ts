import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { DateTime, Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON, MISSION_TICK_CODE } from "./runtime"
import { type MissionDocV3 } from "./schema"
import { createMockPluginHarness } from "./test-harness"

describe("MissionRuntimeV3 & missionsV3Plugin", () => {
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
})
