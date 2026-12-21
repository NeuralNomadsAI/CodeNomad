import { Plugin } from "@opencode/plugin/effect"
import { Goal } from "@opencode/schema/goal"
import { TokenUsage } from "@opencode/schema/token-usage"
import { Effect, Stream } from "effect"
import { MissionBudgetExhausted } from "./autonomy"
import { usageEventKey } from "./budget-attribution"
import { migrateLegacyMissionsV2ToV3, recoverGlobalProjectMissions } from "./migrate"
import { emitMissionChanged, registerMissionsV3Rpc } from "./rpc"
import { MissionRuntimeV3, type MissionChangedEvent, type MissionRuntimeOptions } from "./runtime"
import { MissionStoreV3, type MissionStorageAdapter } from "./store"
import {
  ALL_MISSION_TOOLS,
  DESCENDANT_HIDDEN_MISSION_TOOLS,
  ORDINARY_HIDDEN_MISSION_TOOLS,
  TASK_HIDDEN_MISSION_TOOLS,
  registerMissionsV3Tools,
} from "./tools"

function createStorageAdapter(ctx: Plugin.Context): MissionStorageAdapter {
  return {
    get: key => Effect.runPromise(ctx.storage.get(key)),
    set: (key, value) => Effect.runPromise(ctx.storage.set(key, value)),
    remove: key => Effect.runPromise(ctx.storage.remove(key)),
    scan: options => Effect.runPromise(ctx.storage.scan(options)),
  }
}

export interface MissionsV3PluginOptions extends Omit<MissionRuntimeOptions, "onChanged" | "signal"> {
  readonly onChanged?: (event: MissionChangedEvent) => void
  readonly skipStartupReconcile?: boolean
}

export function missionsV3Plugin(options: MissionsV3PluginOptions = {}) {
  return Plugin.define({
    id: "codenomad.missions",
    effect: ctx =>
      Effect.gen(function* () {
        const controller = new AbortController()
        const abort = Effect.sync(() => { controller.abort() })
        yield* Effect.addFinalizer(() => abort)

        const storage = createStorageAdapter(ctx)
        const store = new MissionStoreV3(
          storage,
          ctx.location.project.id,
          ctx.location.project.canonical,
          options.now,
        )

        // The first migration also reads the native Automations that own calendar rules.
        const { id: projectID, canonical } = ctx.location.project
        const listAutomations = () => Effect.runPromise(
          ctx.experimental.automation.list({ directory: ctx.location.directory }),
          { signal: controller.signal },
        )
        yield* Effect.promise(async () => {
          await migrateLegacyMissionsV2ToV3(storage, projectID, canonical, options.now, listAutomations).catch(() => undefined)
          await recoverGlobalProjectMissions(storage, projectID, canonical, options.now, listAutomations).catch(() => undefined)
        })

        let emitRpc: ((event: MissionChangedEvent) => void) | undefined
        const runtime = new MissionRuntimeV3(ctx, store, {
          ...options,
          signal: controller.signal,
          onChanged: event => {
            if (controller.signal.aborted) return
            emitRpc?.(event)
            options.onChanged?.(event)
          },
        })

        // Register RPC (`codenomad.missions`) and agent/tick tools.
        const rpcRegistration = yield* registerMissionsV3Rpc(ctx, runtime).pipe(Effect.orDie)
        emitRpc = event => emitMissionChanged(rpcRegistration, event)
        yield* registerMissionsV3Tools(ctx, runtime)

        // Inject compact `<mission-context>` (< 2 KB) and filter `mission_*` tools per session role.
        const hideTools = (tools: Record<string, unknown> | undefined, names: readonly string[]) => {
          if (!tools) return
          for (const name of names) delete tools[name]
        }
        yield* ctx.session.hook("context", event =>
          Effect.promise(async () => {
            if (controller.signal.aborted) {
              hideTools(event.tools, ALL_MISSION_TOOLS)
              return
            }
            const resolved = await runtime.resolveSessionContext(event.sessionID, true).catch(async error => {
              // An idle coordinator cannot be interrupted until a background notice wakes it.
              if (error instanceof MissionBudgetExhausted) {
                await Effect.runPromise(ctx.session.interrupt({ sessionID: event.sessionID }).pipe(Effect.ignore))
              }
              return undefined
            })
            if (controller.signal.aborted || !resolved) {
              hideTools(event.tools, ALL_MISSION_TOOLS)
              return
            }
            if (resolved.role === "none") {
              hideTools(event.tools, ORDINARY_HIDDEN_MISSION_TOOLS)
              return
            }
            if (resolved.role === "task") {
              hideTools(event.tools, TASK_HIDDEN_MISSION_TOOLS)
            } else if (resolved.role === "descendant") {
              hideTools(event.tools, DESCENDANT_HIDDEN_MISSION_TOOLS)
            }
            if (resolved.snippet) {
              event.system.push({ type: "text", text: resolved.snippet })
            }
          }),
        )

        let accounting = Promise.resolve()
        // Settle scheduled passes whose coordinator went idle.
        yield* ctx.session.hook("experimental.idle", event =>
          Effect.promise(async () => {
            if (controller.signal.aborted) return
            const owned = event.background.filter(work => work.sessionID === event.sessionID).length
            await runtime.handleSessionIdle(event.sessionID, event.background.length, owned, accounting).catch(() => undefined)
          }),
        )

        // Native delivery events must keep flowing while a budget pause awaits a session.
        const enqueue = (work: () => Promise<void>) => {
          accounting = accounting.then(() => {
            if (!controller.signal.aborted) return work()
          }).catch(error => console.warn("Mission event failed", error))
          return accounting
        }
        if (ctx.event?.subscribe) yield* Effect.forkScoped(
          ctx.event.subscribe({ types: [
            "session.tool.success", "session.tool.failed",
            "session.step.ended", "session.execution.succeeded", "session.execution.failed", "session.execution.interrupted", "session.deleted", "session.moved",
          ] }).pipe(
            Stream.runForEach(event => Effect.sync(() => {
              const sid = event.data.sessionID
              const peer = event.location && event.location.directory !== ctx.location.directory ? event.location.directory : undefined
              // Only the owning Location charges steps. A surviving peer can
              // settle a project wait after verifying the native session.
              if (event.type === "session.tool.success" || event.type === "session.tool.failed") {
                void runtime.recoverChildDelivery(sid, event.location?.directory).catch(() => undefined)
                return
              }
              if (event.type === "session.deleted" || event.type === "session.moved") {
                runtime.forgetSessionAncestry(sid)
                if (event.type === "session.deleted" && !peer) runtime.idlePublication.cancel(sid)
                return
              }
              if (peer) {
                if (event.type === "session.execution.interrupted" && event.data.reason === "user") {
                  void runtime.interruptChildWait(sid, event.created, undefined, peer).catch(() => undefined)
                }
                return
              }
              if (event.type === "session.step.ended") {
                const { tokens, cost } = event.data
                void runtime.autonomy.queueUsage(enqueue, sid, event.created, TokenUsage.total(tokens), cost, usageEventKey(event))
              } else {
                runtime.idlePublication.published(event.data.sessionID, event.type !== "session.execution.succeeded", event.created)
                if (event.type === "session.execution.interrupted") {
                  if (event.data.reason === "user" || event.data.reason === "inactivity") {
                    const reason = event.data.reason === "user" ? "interrupt" : "inactivity"
                    const lookup = event.data.reason === "user" && !runtime.autonomy.hasTrackedOwner(sid)
                      ? store.eventCoordinator({ sessionID: sid })
                      : undefined
                    void lookup?.catch(() => undefined)
                    const handled = runtime.autonomy.queueEvent(enqueue, sid, event.created, reason, undefined, lookup)
                    if (event.data.reason === "user") {
                      void runtime.interruptChildWait(sid, event.created, handled, undefined, lookup).catch(() => undefined)
                    }
                  }
                } else if (event.type === "session.execution.failed") {
                  const error = event.data.error
                  const reason = error?.status === 429 || error?.type === "provider.quota" ? "quota" : "error"
                  void runtime.autonomy.queueEvent(enqueue, sid, event.created, reason, error?.message)
                }
              }
            })),
            Effect.catch(() => Effect.void),
          ),
        )

        // React to `rpc.opencode.goal.changed` events (no 1-minute watchdog polling).
        // Dispatch through a per-session FIFO chain so one Mission never head-of-line blocks others.
        const goalRpc = ctx.rpc(Goal.Definition)
        const goalQueues = new Map<string, Promise<void>>()
        const enqueueGoalChanged = (sessionID: string, goal: Goal.State | null) => {
          const previous = goalQueues.get(sessionID) ?? Promise.resolve()
          const next = previous
            .catch(() => undefined)
            .then(() => {
              if (controller.signal.aborted) return
              return runtime.handleGoalChanged(sessionID, goal)
            })
            .catch(() => undefined)
            .finally(() => {
              if (goalQueues.get(sessionID) === next) goalQueues.delete(sessionID)
            })
          goalQueues.set(sessionID, next)
        }
        yield* Effect.forkScoped(
          goalRpc.events.subscribe("changed").pipe(
            Stream.runForEach(event =>
              Effect.sync(() => {
                if (controller.signal.aborted) return
                const data = event?.data
                if (!data || typeof data.sessionID !== "string") return
                enqueueGoalChanged(data.sessionID, data.goal)
              }),
            ),
            Effect.catch(() => Effect.void),
          ),
        )

        // One-shot startup reconciliation runs in a scoped fiber without being awaited during
        // plugin setup: `/goal` commands wait on `Plugin.awaitActivation`, so awaiting them in
        // setup deadlocks the Location. Disposing the scope aborts `controller.signal` first (LIFO)
        // so any in-flight command waiting on activation is immediately interrupted.
        if (!options.skipStartupReconcile) {
          yield* Effect.forkScoped(
            Effect.promise(() =>
              runtime.reconcileStartup({
                ...(options.reconcileRetryDelayMs !== undefined ? { retryDelayMs: options.reconcileRetryDelayMs } : {}),
              }).catch(() => undefined),
            ),
          )
        }

        // Register abort again last so LIFO finalization cancels in-flight Effects before fiber teardown.
        yield* Effect.addFinalizer(() => abort)
      }),
  })
}

export default missionsV3Plugin
