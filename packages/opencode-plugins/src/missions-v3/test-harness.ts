import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import type { Plugin, Tool } from "@opencode/plugin/effect"
import type { Goal } from "@opencode/schema/goal"
import { type DateTime, Deferred, Effect, Exit, Queue, Schema, Scope, Stream } from "effect"
import { missionsV3Plugin } from "./plugin"
import { CODENOMAD_MISSIONS_V3_RPC_ID } from "./rpc"
import { MissionRuntimeV3 } from "./runtime"
import { MissionStoreV3 } from "./store"

export interface MockToolEntry {
  readonly id: string
  readonly tool: Tool.Info<any, any, any, any>
}

/** The `Session.Info` fields the runtime reads; `time.busy`/`time.idle` are `DateTime.Utc` as in OpenCode. */
export interface MockSession {
  id: string; title: string; parentID?: string; projectID?: string
  location?: { directory: string }
  outcome?: "succeeded" | "failed" | "interrupted"
  metadata?: Record<string, unknown>
  agent?: string; model?: { providerID: string; id: string; variant?: string }
  time?: { busy?: DateTime.Utc; idle?: DateTime.Utc }
}

export interface MockHarness {
  readonly ctx: Plugin.Context
  readonly storageData: Map<string, Schema.Json>
  readonly prompts: Array<{ sessionID: string; text: string; delivery?: string }>
  readonly commands: Array<{ sessionID: string; name: string; text: string; delivery?: string }>
  readonly interruptedSessions: string[]
  readonly removedSessions: string[]
  readonly automations: Map<string, { id: string; sessionID?: string; name: string; trigger: unknown; action: unknown; status?: "active" | "paused" | "done" }>
  readonly deletedAutomations: string[]
  readonly goals: Map<string, Goal.State | null>
  readonly rpcEvents: Array<{ name: string; data: unknown }>
  readonly rpcHandlers: Record<string, (input: any, call: any) => Effect.Effect<any, any>>
  readonly tools: Map<string, MockToolEntry>
  readonly sessions: Map<string, MockSession>
  readonly contextHooks: Array<(event: { sessionID: string; system: Array<{ type: "text"; text: string }>; tools?: Record<string, unknown> }) => Effect.Effect<void, unknown>>
  readonly idleHooks: Array<(event: { sessionID: string; background: ReadonlyArray<unknown> }) => Effect.Effect<void, unknown>>
  emitGoalChanged(sessionID: string, goal: Goal.State | null): Promise<void>
  emitSessionEvent(type: string, data: { sessionID: string; [key: string]: unknown }, directory?: string, meta?: { id?: string; created?: number; durable?: { aggregateID: string; seq: number; version?: number } }): Promise<void>
  emitSessionIdle(sessionID: string, outcome?: NonNullable<MockSession["outcome"]>): Promise<void>
  emitUserInterrupt(sessionID: string): Promise<void>
  emitToolSuccess(sessionID: string): Promise<void>
  emitSessionDeleted(sessionID: string): Promise<void>
  callTool(name: string, input: Record<string, unknown>, sessionID: string, automationID?: string): Promise<any>
  callRpc(method: string, input?: Record<string, unknown>): Promise<any>
  dispose(): Promise<void>
}

export interface MockHarnessOptions {
  readonly autonomous?: boolean
  readonly runShell?: (command: string, cwd: string) => Promise<{ exitCode: number; output: string }>
  readonly runGit?: (dir: string, args: string[]) => Promise<string>
  readonly now?: () => number
  readonly deferGoalCommand?: boolean
  readonly failGoalCommand?: () => boolean
  readonly failPrompt?: () => boolean | "hang"
  readonly failSynthetic?: () => boolean | "hang"
  readonly failAutomation?: boolean
  readonly sessions?: Map<string, MockSession>
  readonly deliveredMessageID?: string
  readonly failGoalRead?: (sessionID: string) => boolean | "hang"
  readonly beforeGoalRead?: (sessionID: string) => Promise<void>
  readonly beforeGoalEvent?: (goal: Goal.State | null) => Promise<void>
  readonly failStorageGet?: (key: string) => boolean
  readonly failStorageSet?: (key: string) => boolean
  readonly failStorageScan?: () => boolean
  readonly failSessionGet?: (sessionID: string) => boolean
  readonly storageData?: Map<string, Schema.Json>
  /** Mirrors OpenCode's `Plugin.awaitActivation`: interruptibly blocks session commands/prompts until opened. */
  readonly activation?: Deferred.Deferred<void>
  readonly onSessionCallWaiting?: (name: "command" | "prompt", input: unknown) => void
  readonly goals?: Map<string, Goal.State | null>
  readonly skipStartupReconcile?: boolean
  readonly reconcileRetryDelayMs?: number
}

function epochKeyForDoc(key: string): string | undefined {
  if (!key.startsWith("missions-v3/")) return undefined
  const rest = key.slice("missions-v3/".length)
  const slash = rest.indexOf("/")
  if (slash <= 0) return undefined
  const suffix = rest.slice(slash + 1)
  if (!suffix || suffix.startsWith("_") || suffix.includes("/")) return undefined
  return `missions-v3/${rest.slice(0, slash)}/_epoch`
}

const TRACKED_STORAGE = Symbol("codenomad.missions.tracked-storage")

function trackStorageMap(map: Map<string, Schema.Json>): Map<string, Schema.Json> {
  if (TRACKED_STORAGE in map) return map
  Object.defineProperties(map, {
    [TRACKED_STORAGE]: { value: true, enumerable: false },
    set: {
      value(this: Map<string, Schema.Json>, key: string, value: Schema.Json) {
        const epochKey = epochKeyForDoc(key)
        if (epochKey && Map.prototype.has.call(this, epochKey)) {
          Map.prototype.set.call(this, epochKey, randomUUID())
        }
        return Map.prototype.set.call(this, key, value)
      },
      writable: true,
      configurable: true,
      enumerable: false,
    },
    delete: {
      value(this: Map<string, Schema.Json>, key: string) {
        const epochKey = epochKeyForDoc(key)
        if (epochKey && Map.prototype.has.call(this, epochKey)) {
          Map.prototype.set.call(this, epochKey, randomUUID())
        }
        return Map.prototype.delete.call(this, key)
      },
      writable: true,
      configurable: true,
      enumerable: false,
    },
  })
  return map
}

export async function createMockPluginHarness(options: MockHarnessOptions = {}): Promise<MockHarness> {
  let clock = 1_760_000_000_000
  const getNow = options.now ?? (() => ++clock)
  let seq = 0
  const storageData = trackStorageMap(options.storageData ?? new Map<string, Schema.Json>())
  const prompts: MockHarness["prompts"] = []
  const commands: MockHarness["commands"] = []
  const interruptedSessions: string[] = []
  const removedSessions: string[] = []
  const automations = new Map<string, { id: string; sessionID?: string; name: string; trigger: unknown; action: unknown; status?: "active" | "paused" | "done" }>()
  const deletedAutomations: string[] = []
  const goals = options.goals ?? new Map<string, Goal.State | null>()
  const rpcEvents: MockHarness["rpcEvents"] = []
  let rpcHandlers: MockHarness["rpcHandlers"] = {}
  const tools = new Map<string, MockToolEntry>()
  const sessions = options.sessions ?? new Map<string, MockSession>()
  const contextHooks: MockHarness["contextHooks"] = []
  const idleHooks: MockHarness["idleHooks"] = []
  const goalEventQueue = await Effect.runPromise(Queue.unbounded<{ data: { sessionID: string; goal: Goal.State | null } }>())
  const idleEvents = await Effect.runPromise(Queue.unbounded<{ type: string; created: number; data: { sessionID: string; reason?: string }; location?: { directory: string } }>())

  const ctx = {
    event: {
      subscribe: ({ types }: { types?: string[] } = {}) =>
        Stream.fromQueue(idleEvents).pipe(Stream.filter(event => !types || types.includes(event.type))),
    },
    location: {
      directory: "/repo/demo",
      project: { id: "prj_demo", canonical: "/repo/demo" },
    },
    storage: {
      get: (key: string) =>
        Effect.suspend(() =>
          options.failStorageGet?.(key)
            ? Effect.fail(new Error(`storage get failed for ${key}`))
            : Effect.sync(() => storageData.get(key)),
        ),
      set: (key: string, value: Schema.Json) =>
        Effect.sync(() => {
          if (options.failStorageSet?.(key)) throw new Error("storage write failed")
          Map.prototype.set.call(storageData, key, JSON.parse(JSON.stringify(value)) as Schema.Json)
        }),
      remove: (key: string) =>
        Effect.sync(() => {
          Map.prototype.delete.call(storageData, key)
        }),
      scan: ({ prefix, after, limit = 100 }: { prefix: string; after?: string; limit?: number }) =>
        Effect.suspend(() => {
          if (options.failStorageScan?.()) {
            return Effect.fail(new Error("storage scan failed"))
          }
          return Effect.sync(() => {
            const keys = [...storageData.keys()].filter(k => k.startsWith(prefix) && (!after || k > after)).sort()
            const slice = keys.slice(0, limit)
            return {
              entries: slice.map(key => ({ key, value: storageData.get(key)! })),
              ...(keys.length > limit ? { next: slice.at(-1) } : {}),
            }
          })
        }),
    },
    session: {
      context: () => Effect.succeed(options.deliveredMessageID ? [{ type: "user", id: options.deliveredMessageID }] : []),
      synthetic: (input: {sessionID: string; text: string}) =>
        Effect.suspend(() => {
          const mode = options.failSynthetic?.()
          if (mode === "hang") return Effect.never
          return mode ? Effect.fail(new Error("synthetic refused")) : Effect.sync(() => { prompts.push(input) })
        }),
      create: (input?: Partial<MockSession>) =>
        Effect.sync(() => {
          const id = `ses_mock_${++seq}`
          const info: MockSession = {
            id, title: input?.title ?? id, parentID: input?.parentID, projectID: "prj_demo", time: {},
            ...(input?.location ? { location: input.location } : {}),
            ...(input?.metadata ? { metadata: input.metadata } : {}),
            ...(input?.agent ? { agent: input.agent } : {}), ...(input?.model ? { model: input.model } : {}),
          }
          sessions.set(id, info)
          return info
        }),
      switchAgent: (input: { sessionID: string; agent: string }) =>
        Effect.sync(() => { const s = sessions.get(input.sessionID); if (s) s.agent = input.agent }),
      switchModel: (input: { sessionID: string; model: NonNullable<MockSession["model"]> }) =>
        Effect.sync(() => { const s = sessions.get(input.sessionID); if (s) s.model = input.model }),
      get: (input: { sessionID: string }) =>
        Effect.suspend(() => {
          if (options.failSessionGet?.(input.sessionID)) {
            return Effect.fail(new Error(`session.get failed for ${input.sessionID}`))
          }
          const found = sessions.get(input.sessionID)
          return found
            ? Effect.succeed({ time: {}, ...found })
            : Effect.fail(Object.assign(new Error(`Session ${input.sessionID} not found`), {
                _tag: "Session.NotFoundError",
                sessionID: input.sessionID,
              }))
        }),
      prompt: (input: { sessionID: string; text: string; delivery?: string }) =>
        Effect.suspend(() => {
          const mode = options.failPrompt?.()
          if (mode === "hang") return Effect.never
          return mode ? Effect.fail(new Error("prompt refused")) : Effect.sync(() => {
            prompts.push({ sessionID: input.sessionID, text: input.text, delivery: input.delivery })
            return { id: `msg_${++seq}` }
          })
        }),
      command: (input: { sessionID: string; name: string; text: string; delivery?: string }) =>
        Effect.suspend(() =>
          options.failGoalCommand?.()
            ? Effect.fail(new Error("goal command failed"))
            : Effect.sync(() => {
                commands.push({ sessionID: input.sessionID, name: input.name, text: input.text, delivery: input.delivery })
                if (input.name === "goal" && !options.deferGoalCommand) {
                  const existing = goals.get(input.sessionID)
                  if (input.text === "pause" && existing) {
                    goals.set(input.sessionID, { ...existing, status: "paused", reason: "Paused by the user", updatedAt: getNow() })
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
        ),
      interrupt: (input: { sessionID: string }) =>
        Effect.sync(() => {
          interruptedSessions.push(input.sessionID)
          return { interrupted: true }
        }),
      remove: (input: { sessionID: string }) =>
        Effect.sync(() => {
          removedSessions.push(input.sessionID)
          sessions.delete(input.sessionID)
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
          options.failAutomation ? Effect.fail(new Error("automation refused")) : Effect.sync(() => {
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
            get: ({ sessionID }: { sessionID: string }) => {
              const read = Effect.suspend(() => {
                const mode = options.failGoalRead?.(sessionID)
                if (mode === "hang") return Effect.never
                return mode ? Effect.fail(new Error("rpc.unavailable")) : Effect.sync(() => goals.get(sessionID) ?? null)
              })
              return options.beforeGoalRead ? Effect.promise(() => options.beforeGoalRead!(sessionID)).pipe(Effect.andThen(read)) : read
            },
            events: {
              subscribe: () => {
                const events = Stream.fromQueue(goalEventQueue)
                const before = options.beforeGoalEvent
                return before ? events.pipe(Stream.tap(event => Effect.promise(() => before(event.data.goal)))) : events
              },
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
    const activation = options.activation
    const session = ctx.session as unknown as Record<"command" | "prompt", (input: unknown) => Effect.Effect<unknown, unknown>>
    for (const name of ["command", "prompt"] as const) {
      const call = session[name]
      session[name] = input =>
        Effect.sync(() => { options.onSessionCallWaiting?.(name, input) }).pipe(
          Effect.andThen(Deferred.await(activation)),
          Effect.andThen(Effect.suspend(() => call(input))),
        )
    }
  }

  const scope = await Effect.runPromise(Scope.make())
  const plugin = missionsV3Plugin({
    driver: options.autonomous ? "mission" : "native",
    now: getNow,
    runShell: options.runShell,
    eventDeps: options.runGit ? { runGit: options.runGit, now: getNow } : undefined,
    skipStartupReconcile: options.skipStartupReconcile,
    reconcileRetryDelayMs: options.reconcileRetryDelayMs,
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
    sessions,
    contextHooks,
    idleHooks,
    async emitSessionEvent(type, data, directory, meta) {
      await Effect.runPromise(Queue.offer(idleEvents, {
        ...(meta?.id !== undefined ? { id: meta.id } : {}),
        ...(meta?.durable !== undefined ? { durable: meta.durable } : {}),
        type, data, created: meta?.created ?? getNow(), location: directory ? { directory } : undefined,
      }))
    },
    async emitSessionIdle(sessionID, outcome = "succeeded") {
      await Effect.runPromise(Queue.offer(idleEvents, { type: `session.execution.${outcome}`, created: getNow(), data: { sessionID } }))
    },
    async emitUserInterrupt(sessionID) {
      await Effect.runPromise(Queue.offer(idleEvents, {
        type: "session.execution.interrupted", created: getNow(), data: { sessionID, reason: "user" },
      }))
    },
    async emitToolSuccess(sessionID) {
      await Effect.runPromise(Queue.offer(idleEvents, { type: "session.tool.success", created: getNow(), data: { sessionID } }))
    },
    async emitSessionDeleted(sessionID) {
      await Effect.runPromise(Queue.offer(idleEvents, { type: "session.deleted", created: getNow(), data: { sessionID } }))
    },
    async emitGoalChanged(sessionID, goal) {
      goals.set(sessionID, goal)
      await Effect.runPromise(Queue.offer(goalEventQueue, { data: { sessionID, goal } }))
      await new Promise(resolve => setTimeout(resolve, 25))
    },
    async callTool(name, input, sessionID, automationID) {
      const entry = tools.get(name)
      if (!entry) throw new Error(`Tool not registered: ${name}`)
      const decoded = Schema.decodeUnknownSync(entry.tool.input)(input)
      const res = await Effect.runPromise(
        entry.tool.execute(decoded, {
          sessionID,
          ...(automationID && { codemode: true, automation: { id: automationID } }),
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

export function harnessStore(h: MockHarness, mission: { projectID: string; projectCanonical: string }) {
  const kv = h.ctx.storage
  return new MissionStoreV3({
    get: key => Effect.runPromise(kv.get(key)), set: (key, value) => Effect.runPromise(kv.set(key, value)),
    remove: key => Effect.runPromise(kv.remove(key)), scan: input => Effect.runPromise(kv.scan(input)),
  }, mission.projectID, mission.projectCanonical)
}

/** Lose the native registration, then fail its recovery. The calendar is
 * suspended independently of its children, unlike a user tree pause. */
export async function suspendCalendar(h: MockHarness, missionID: string) {
  const { mission } = await h.callRpc("document", { missionID })
  const api = h.ctx.experimental.automation
  const { create } = api
  const store = harnessStore(h, mission)
  for (const rule of mission.schedules) h.automations.delete(rule.automationID)
  Object.assign(api, { create: () => Effect.fail(new Error("registration refused")) })
  try {
    await new MissionRuntimeV3(h.ctx, store).reconcileStartup({ missionIDs: [missionID] })
    assert.equal((await store.get(missionID))?.status, "paused")
  } finally { Object.assign(api, { create }) }
}

/** Capture the arguments before a one-shot is removed or its coordinator moves. */
export function tickArgs(h: MockHarness, automationID: string) {
  const action = h.automations.get(automationID)?.action as { args: Record<string, unknown> }
  return action.args
}

export async function waitUntil(predicate: () => boolean, timeoutMs = 2000): Promise<void> {
  const deadline = Date.now() + timeoutMs
  while (!predicate()) {
    if (Date.now() >= deadline) throw new Error("Timed out waiting for condition")
    await new Promise(resolve => setTimeout(resolve, 5))
  }
}
