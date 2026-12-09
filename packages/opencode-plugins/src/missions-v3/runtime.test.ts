import assert from "node:assert/strict"
import { describe, it } from "node:test"
import type { Plugin, Tool } from "@opencode/plugin/effect"
import type { Goal } from "@opencode/schema/goal"
import { Effect, Exit, Queue, Schema, Scope, Stream } from "effect"
import { missionsV3Plugin } from "./plugin"
import { CODENOMAD_MISSIONS_V3_RPC_ID } from "./rpc"
import {
  MISSION_CONTEXT_MAX_BYTES,
  MISSION_GOAL_RESTART_REASON,
  MISSION_TICK_CODE,
} from "./runtime"
import type { MissionDocV3 } from "./schema"

interface MockToolEntry {
  readonly id: string
  readonly tool: Tool.Info<any, any, any, any>
}

interface MockHarness {
  readonly ctx: Plugin.Context
  readonly storageData: Map<string, Schema.Json>
  readonly prompts: Array<{ sessionID: string; text: string; delivery?: string }>
  readonly commands: Array<{ sessionID: string; name: string; text: string; delivery?: string }>
  readonly interruptedSessions: string[]
  readonly removedSessions: string[]
  readonly automations: Map<string, { id: string; sessionID?: string; name: string; trigger: unknown; action: unknown }>
  readonly deletedAutomations: string[]
  readonly goals: Map<string, Goal.State | null>
  readonly rpcEvents: Array<{ name: string; data: unknown }>
  readonly rpcHandlers: Record<string, (input: any, call: any) => Effect.Effect<any, any>>
  readonly tools: Map<string, MockToolEntry>
  readonly contextHooks: Array<(event: { sessionID: string; system: Array<{ type: "text"; text: string }> }) => Effect.Effect<void, unknown>>
  readonly idleHooks: Array<(event: { sessionID: string; background: ReadonlyArray<unknown> }) => Effect.Effect<void, unknown>>
  emitGoalChanged(sessionID: string, goal: Goal.State | null): Promise<void>
  callTool(name: string, input: Record<string, unknown>, sessionID: string): Promise<any>
  callRpc(method: string, input?: Record<string, unknown>): Promise<any>
  dispose(): Promise<void>
}

async function createMockPluginHarness(options: {
  runShell?: (command: string, cwd: string) => Promise<{ exitCode: number; output: string }>
  runGit?: (dir: string, args: string[]) => Promise<string>
  now?: () => number
  deferGoalCommand?: boolean
  failGoalCommand?: () => boolean
  storageData?: Map<string, Schema.Json>
  /** Mirrors OpenCode's `Plugin.awaitActivation`: session commands and prompts wait for it. */
  activation?: Promise<void>
  goals?: Map<string, Goal.State | null>
} = {}): Promise<MockHarness> {
  let clock = 1_760_000_000_000
  const getNow = options.now ?? (() => ++clock)
  let seq = 0
  const storageData = options.storageData ?? new Map<string, Schema.Json>()
  const prompts: MockHarness["prompts"] = []
  const commands: MockHarness["commands"] = []
  const interruptedSessions: string[] = []
  const removedSessions: string[] = []
  const automations = new Map<string, { id: string; sessionID?: string; name: string; trigger: unknown; action: unknown }>()
  const deletedAutomations: string[] = []
  const goals = options.goals ?? new Map<string, Goal.State | null>()
  const rpcEvents: MockHarness["rpcEvents"] = []
  let rpcHandlers: MockHarness["rpcHandlers"] = {}
  const tools = new Map<string, MockToolEntry>()
  const contextHooks: MockHarness["contextHooks"] = []
  const idleHooks: MockHarness["idleHooks"] = []
  const goalEventQueue = await Effect.runPromise(Queue.unbounded<{ data: { sessionID: string; goal: Goal.State | null } }>())

  const ctx = {
    location: {
      directory: "/repo/demo",
      project: { id: "prj_demo", canonical: "/repo/demo" },
    },
    storage: {
      get: (key: string) => Effect.sync(() => storageData.get(key)),
      set: (key: string, value: Schema.Json) =>
        Effect.sync(() => {
          storageData.set(key, JSON.parse(JSON.stringify(value)) as Schema.Json)
        }),
      remove: (key: string) =>
        Effect.sync(() => {
          storageData.delete(key)
        }),
      scan: ({ prefix, after, limit = 100 }: { prefix: string; after?: string; limit?: number }) =>
        Effect.sync(() => {
          const keys = [...storageData.keys()].filter(k => k.startsWith(prefix) && (!after || k > after)).sort()
          const slice = keys.slice(0, limit)
          return {
            entries: slice.map(key => ({ key, value: storageData.get(key)! })),
            ...(keys.length > limit ? { next: slice.at(-1) } : {}),
          }
        }),
    },
    session: {
      create: (input?: { title?: string; parentID?: string }) =>
        Effect.sync(() => {
          const id = `ses_mock_${++seq}`
          return { id, title: input?.title ?? id, parentID: input?.parentID }
        }),
      prompt: (input: { sessionID: string; text: string; delivery?: string }) =>
        Effect.sync(() => {
          prompts.push({ sessionID: input.sessionID, text: input.text, delivery: input.delivery })
          return { id: `msg_${++seq}` }
        }),
      command: (input: { sessionID: string; name: string; text: string; delivery?: string }) =>
        options.failGoalCommand?.()
          ? Effect.fail(new Error("goal command failed"))
          : Effect.sync(() => {
              commands.push({ sessionID: input.sessionID, name: input.name, text: input.text, delivery: input.delivery })
              if (input.name === "goal" && !options.deferGoalCommand) {
                const existing = goals.get(input.sessionID)
                if (input.text === "pause" && existing) {
                  goals.set(input.sessionID, { ...existing, status: "paused", updatedAt: getNow() })
                } else if (input.text === "resume" && existing) {
                  goals.set(input.sessionID, { ...existing, status: "active", reason: undefined, updatedAt: getNow() })
                } else if (input.text === "clear") {
                  goals.set(input.sessionID, null)
                } else {
                  goals.set(input.sessionID, {
                    id: `goal_${++seq}`,
                    objective: input.text,
                    status: "active",
                    rounds: 0,
                    maxRounds: 20,
                    boot: "boot_1",
                    updatedAt: getNow(),
                  })
                }
              }
            }),
      interrupt: (input: { sessionID: string }) =>
        Effect.sync(() => {
          interruptedSessions.push(input.sessionID)
          return { interrupted: true }
        }),
      remove: (input: { sessionID: string }) =>
        Effect.sync(() => {
          removedSessions.push(input.sessionID)
        }),
      hook: (name: string, callback: any) =>
        Effect.sync(() => {
          if (name === "context") contextHooks.push(callback)
          if (name === "experimental.idle") idleHooks.push(callback)
          return { dispose: Effect.void }
        }),
    },
    experimental: {
      automation: {
        create: (input: { sessionID?: string; name: string; trigger: unknown; action: unknown }) =>
          Effect.sync(() => {
            const id = `aut_${++seq}`
            const entry = { id, sessionID: input.sessionID, name: input.name, trigger: input.trigger, action: input.action }
            automations.set(id, entry)
            return entry
          }),
        list: () => Effect.sync(() => [...automations.values()]),
        delete: (input: { automationID: string }) =>
          Effect.sync(() => {
            automations.delete(input.automationID)
            deletedAutomations.push(input.automationID)
          }),
      },
    },
    tool: {
      transform: (callback: (editor: any) => void) =>
        Effect.sync(() => {
          callback({
            list: () => [...tools.values()].map(e => ({ ...e.tool, id: e.id })),
            get: (id: string) => tools.get(id)?.tool,
            namespace: () => {},
            add: (tool: Tool.Info<any, any, any, any>) => {
              const ns = tool.options?.namespace
              const effectiveId = ns ? `${ns}_${tool.name}` : tool.name
              tools.set(effectiveId, { id: effectiveId, tool })
            },
            update: () => {},
            remove: (id: string) => { tools.delete(id) },
          })
          return { dispose: Effect.void }
        }),
      reload: () => Effect.void,
      list: () => Effect.sync(() => [...tools.values()].map(e => ({ ...e.tool, id: e.id }))),
      hook: () => Effect.sync(() => ({ dispose: Effect.void })),
    },
    rpc: Object.assign(
      (definition: { id: string }) => {
        if (definition.id === "opencode.goal") {
          return {
            get: ({ sessionID }: { sessionID: string }) => Effect.sync(() => goals.get(sessionID) ?? null),
            events: {
              subscribe: () => Stream.fromQueue(goalEventQueue),
            },
          }
        }
        throw new Error(`Unexpected RPC client request: ${definition.id}`)
      },
      {
        register: (definition: { id: string }, handlers: any) =>
          Effect.sync(() => {
            assert.equal(definition.id, CODENOMAD_MISSIONS_V3_RPC_ID)
            rpcHandlers = handlers
            return {
              dispose: Effect.void,
              events: {
                emit: (name: string, data: unknown) =>
                  Effect.sync(() => {
                    rpcEvents.push({ name, data })
                  }),
              },
            }
          }),
      },
    ),
  } as unknown as Plugin.Context

  if (options.activation) {
    const session = ctx.session as unknown as Record<"command" | "prompt", (input: unknown) => Effect.Effect<unknown, unknown>>
    for (const name of ["command", "prompt"] as const) {
      const call = session[name]
      session[name] = input =>
        Effect.promise(() => options.activation!).pipe(Effect.andThen(Effect.suspend(() => call(input))))
    }
  }

  const scope = await Effect.runPromise(Scope.make())
  const plugin = missionsV3Plugin({
    now: getNow,
    runShell: options.runShell,
    eventDeps: options.runGit ? { runGit: options.runGit, now: getNow } : undefined,
  })
  await Effect.runPromise(Scope.provide(plugin.effect(ctx), scope))

  return {
    ctx,
    storageData,
    prompts,
    commands,
    interruptedSessions,
    removedSessions,
    automations,
    deletedAutomations,
    goals,
    rpcEvents,
    rpcHandlers,
    tools,
    contextHooks,
    idleHooks,
    async emitGoalChanged(sessionID, goal) {
      goals.set(sessionID, goal)
      await Effect.runPromise(Queue.offer(goalEventQueue, { data: { sessionID, goal } }))
      await new Promise(resolve => setTimeout(resolve, 25))
    },
    async callTool(name, input, sessionID) {
      const entry = tools.get(name)
      if (!entry) throw new Error(`Tool not registered: ${name}`)
      const decoded = Schema.decodeUnknownSync(entry.tool.input)(input)
      const res = await Effect.runPromise(
        entry.tool.execute(decoded, {
          sessionID,
          agent: "build",
          messageID: `msg_${++seq}`,
          id: `call_${++seq}`,
          progress: () => Effect.void,
        } as any),
      )
      return typeof res.content === "string" ? JSON.parse(res.content) : res
    },
    async callRpc(method, input = {}) {
      const handler = rpcHandlers[method]
      if (!handler) throw new Error(`RPC method not registered: ${method}`)
      return Effect.runPromise(
        handler(input, {
          error: (type: string, message: string, data: unknown) => Object.assign(new Error(message), { type, data }),
        }),
      )
    },
    async dispose() {
      await Effect.runPromise(Scope.close(scope, Exit.void))
    },
  }
}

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
      assert.equal(workerReport.notifiedParent, true)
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

      await Effect.runPromise(h.idleHooks[0]!({ sessionID: "ses_bg_worker", background: [] }))
      assert.equal((await h.callRpc("get", { missionID: root.id })).mission.nodes[0].status, "blocked")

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
      assert.equal(reportRes.mission.status, "running")
      const t2 = reportRes.mission.nodes.find((n: any) => n.key === "t2")
      assert.equal(t2.status, "blocked")
      assert.equal(reportRes.notifiedParent, true)

      // Worker reporting completed with explicit missionID also completes only t2, not the whole Mission
      const doneRes = await h.callTool("mission_report", {
        missionID: root.id,
        outcome: "completed",
        summary: "Task t2 finished",
      }, "ses_worker_t2")
      assert.equal(doneRes.mission.status, "running")
      assert.equal(doneRes.mission.nodes.find((n: any) => n.key === "t2").status, "completed")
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
        objective: "Arming Grace",
        status: "complete",
        rounds: 1,
        maxRounds: 20,
        boot: "boot_1",
        updatedAt: now,
      })
      assert.equal((await h.callRpc("get", { missionID: m.id })).mission.goal?.armingAt, undefined)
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

      // Shared sessionID is NOT removed if another surviving Mission uses it
      const sharedA: MissionDocV3 = await h.callRpc("create", {
        title: "Shared A",
        objective: "A",
        sessionID: "ses_shared",
        start: false,
      })
      const sharedB: MissionDocV3 = await h.callRpc("create", {
        title: "Shared B",
        objective: "B",
        sessionID: "ses_shared",
        start: false,
      })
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

  describe("startup reconciliation after a service restart", () => {
    const settle = () => new Promise(resolve => setTimeout(resolve, 25))

    // Stores running Missions with sessions, then starts the plugin again over that storage while
    // session commands wait for plugin activation, as OpenCode's `Plugin.awaitActivation` does.
    async function restartOverRunningMissions(
      titles: readonly string[],
      restoredGoal?: (sessionID: string) => Goal.State,
    ) {
      const storageData = new Map<string, Schema.Json>()
      const first = await createMockPluginHarness({ storageData })
      const missions: MissionDocV3[] = []
      try {
        for (const title of titles) missions.push(await first.callRpc("create", { title, objective: title }))
      } finally {
        await first.dispose()
      }
      const goals = new Map<string, Goal.State | null>()
      for (const mission of missions) {
        assert.equal(mission.status, "running")
        if (restoredGoal) goals.set(mission.sessionID!, restoredGoal(mission.sessionID!))
      }
      let activate!: () => void
      const activation = new Promise<void>(resolve => { activate = resolve })
      const started = createMockPluginHarness({ storageData, activation, goals })
      const setup = await Promise.race([
        started.then(() => "finished" as const),
        new Promise<"blocked">(resolve => setTimeout(() => resolve("blocked"), 500)),
      ])
      return { missions, setup, activate, harness: await (setup === "finished" ? started : (activate(), started)) }
    }

    const goalCommands = (h: MockHarness, sessionID: string | undefined) =>
      h.commands.filter(c => c.sessionID === sessionID && c.name === "goal").length

    it("finishes plugin setup before arming the goals of running Missions", async () => {
      const { missions: [mission], setup, activate, harness } = await restartOverRunningMissions(["Restarted"])
      try {
        assert.equal(setup, "finished")
        activate()
        for (let i = 0; i < 40 && goalCommands(harness, mission!.sessionID) === 0; i++) await settle()
        assert.equal(goalCommands(harness, mission!.sessionID), 1)
      } finally {
        await harness.dispose()
      }
    })

    it("stops reconciling once the plugin instance is disposed", async () => {
      const { missions: [, second], setup, activate, harness } = await restartOverRunningMissions(["First", "Second"])
      assert.equal(setup, "finished")
      await settle()
      await harness.dispose()
      activate()
      for (let i = 0; i < 10; i++) await settle()
      assert.equal(goalCommands(harness, second!.sessionID), 0)
    })

    it("resumes a goal paused by the restart once when its change event races the reconciliation", async () => {
      // OpenCode's goal plugin pauses goals left active by the earlier process and publishes `changed`.
      const paused = (sessionID: string): Goal.State => ({
        id: `goal_${sessionID}`, objective: "Restarted", status: "paused", reason: MISSION_GOAL_RESTART_REASON,
        rounds: 1, maxRounds: 20, boot: "boot_before_restart", updatedAt: 1,
      })
      const { missions: [mission], setup, activate, harness } = await restartOverRunningMissions(["Restarted"], paused)
      try {
        assert.equal(setup, "finished")
        await harness.emitGoalChanged(mission!.sessionID!, paused(mission!.sessionID!))
        activate()
        for (let i = 0; i < 10; i++) await settle()
        const resumes = harness.commands.filter(c => c.sessionID === mission!.sessionID && c.text === "resume")
        assert.equal(resumes.length, 1)
        const stored = (await harness.callRpc("get", { missionID: mission!.id })).mission as MissionDocV3
        assert.equal(stored.goal?.restartResumes, 1)
        assert.equal(stored.goal?.lastResumedBoot, "boot_before_restart")
      } finally {
        await harness.dispose()
      }
    })
  })
})
