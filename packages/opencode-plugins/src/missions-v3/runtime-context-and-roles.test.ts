import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Effect } from "effect"
import { MISSION_CONTEXT_MAX_BYTES, MISSION_GOAL_RESTART_REASON } from "./runtime"
import { type MissionDocV3 } from "./schema"
import { createMockPluginHarness } from "./test-harness"

describe("MissionRuntimeV3 & missionsV3Plugin", () => {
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
        id: root.goal!.goalID!,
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

  it("filters mission_* tools per session role in the context hook (coordinator, task worker, native descendant, ordinary chat, cycles, errors, abort)", async () => {
    let failScan = false
    let failSessionGet = false
    const h = await createMockPluginHarness({
      failStorageGet: () => failScan,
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
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: "ses_subagent_uncached", system: getErrSystem, tools: getErrTools }))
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
        /storage (get|scan) failed/,
      )
      failScan = false
      failSessionGet = true
      await assert.rejects(
        h.callTool("mission_manage", { action: "create", title: "Fail", objective: "Fail" }, "ses_subagent_uncached"),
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
})
