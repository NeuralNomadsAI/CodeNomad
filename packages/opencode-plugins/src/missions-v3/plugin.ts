import { Plugin } from "@opencode/plugin/effect"
import { Goal } from "@opencode/schema/goal"
import { Effect, Fiber, Stream } from "effect"
import { migrateLegacyMissionsV2ToV3 } from "./migrate"
import { emitMissionChanged, registerMissionsV3Rpc } from "./rpc"
import { MissionRuntimeV3, type MissionChangedEvent, type MissionRuntimeOptions } from "./runtime"
import { MissionStoreV3, type MissionStorageAdapter } from "./store"
import { registerMissionsV3Tools } from "./tools"

function createStorageAdapter(ctx: Plugin.Context): MissionStorageAdapter {
  return {
    get: key => Effect.runPromise(ctx.storage.get(key)),
    set: (key, value) => Effect.runPromise(ctx.storage.set(key, value)),
    remove: key => Effect.runPromise(ctx.storage.remove(key)),
    scan: options => Effect.runPromise(ctx.storage.scan(options)),
  }
}

export interface MissionsV3PluginOptions extends Omit<MissionRuntimeOptions, "onChanged"> {
  readonly onChanged?: (event: MissionChangedEvent) => void
  readonly skipStartupReconcile?: boolean
}

export function missionsV3Plugin(options: MissionsV3PluginOptions = {}) {
  return Plugin.define({
    id: "codenomad.missions",
    effect: ctx =>
      Effect.gen(function* () {
        let active = true
        yield* Effect.addFinalizer(() => Effect.sync(() => { active = false }))

        const storage = createStorageAdapter(ctx)
        const store = new MissionStoreV3(
          storage,
          ctx.location.project.id,
          ctx.location.project.canonical,
          options.now,
        )

        // One-shot lossless migration from legacy v2 keys (short-circuits via _migrated).
        yield* Effect.promise(() =>
          migrateLegacyMissionsV2ToV3(
            storage,
            ctx.location.project.id,
            ctx.location.project.canonical,
            options.now,
          ).catch(() => undefined),
        )

        let emitRpc: ((event: MissionChangedEvent) => void) | undefined
        const runtime = new MissionRuntimeV3(ctx, store, {
          ...options,
          onChanged: event => {
            emitRpc?.(event)
            options.onChanged?.(event)
          },
        })

        // Register RPC (`codenomad.missions`) and agent/tick tools.
        const rpcRegistration = yield* registerMissionsV3Rpc(ctx, runtime).pipe(Effect.orDie)
        emitRpc = event => emitMissionChanged(rpcRegistration, event)
        yield* registerMissionsV3Tools(ctx, runtime)

        // Inject compact `<mission-context>` (< 2 KB) for Mission & Task sessions only.
        yield* ctx.session.hook("context", event =>
          Effect.promise(async () => {
            if (!active) return
            const snippet = await runtime.buildContextInjection(event.sessionID).catch(() => undefined)
            if (!snippet) return
            event.system.push({ type: "text", text: snippet })
          }),
        )

        // Auto-finalize idle scheduled Missions and detect silently idle worker tasks.
        yield* ctx.session.hook("experimental.idle", event =>
          Effect.promise(async () => {
            if (!active) return
            await runtime.handleSessionIdle(event.sessionID, event.background.length).catch(() => undefined)
          }),
        )

        // React to `rpc.opencode.goal.changed` events (no 1-minute watchdog polling).
        const goalRpc = ctx.rpc(Goal.Definition)
        const goalFiber = yield* Effect.forkScoped(
          goalRpc.events.subscribe("changed").pipe(
            Stream.runForEach(event =>
              Effect.promise(async () => {
                if (!active) return
                const data = event?.data
                if (!data || typeof data.sessionID !== "string") return
                await runtime.handleGoalChanged(data.sessionID, data.goal).catch(() => undefined)
              }),
            ),
            Effect.catch(() => Effect.void),
          ),
        )
        yield* Effect.addFinalizer(() => Fiber.interrupt(goalFiber).pipe(Effect.ignore))

        // One-shot startup reconciliation for goals and enabled schedules of the Missions stored at
        // startup. It runs in the plugin scope without being awaited: the `/goal` commands it sends
        // wait for every plugin of this Location to finish activating, this one included, so
        // awaiting it here deadlocks the Location whenever a stored Mission needs its goal armed,
        // resumed or cleared. It stops once this plugin instance is disposed.
        if (!options.skipStartupReconcile) {
          const startupMissionIDs = yield* Effect.promise(() =>
            store.list().then(docs => docs.map(doc => doc.id), () => []),
          )
          yield* Effect.forkScoped(
            Effect.promise(() => runtime.reconcileStartup(startupMissionIDs, () => active).catch(() => undefined)),
          )
        }
      }),
  })
}

export default missionsV3Plugin
