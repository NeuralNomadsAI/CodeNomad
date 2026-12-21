import type { Plugin as PromisePlugin } from "@opencode/plugin"
import { Plugin } from "@opencode/plugin/effect"
import { fromPromise } from "@opencode/plugin/promise/adapter"
import { Context, Effect, Exit, Predicate, Scope } from "effect"
import { fileURLToPath } from "node:url"
import { CODENOMAD_TOOL_NAMESPACE_INFO } from "../codenomad-namespace"
import { createDeveloperToolTransform } from "../automation-plugin"
import { registerBrowserGuide } from "../automation/desktop-plugin"
import {
  bundleSha256FromModuleUrl,
  followPresence,
  observeAgentsRequest,
  observeAutomationRequest,
  observeMemoryRequest,
  PRESENCE_INTERVAL_MS,
} from "../desktop-plugin-presence"
import { createDirectToolDefinition } from "../direct/desktop-plugin"
import { registerExtensionAgents } from "../extension-agents"
import { createMemoryToolDefinition, registerMemoryPromptHook, registerQuotaRetryHook } from "../memory/desktop-plugin"
import { registerPluginPackageVersions } from "../plugin-package-versions"
import { registerPendingSnapshot } from "../session-pruning/pending-snapshot"
import pruningPlugin from "../session-pruning/plugin"

import { missionsV3Plugin } from "../../missions-v3/plugin"

const BUNDLE_SHA256 = bundleSha256FromModuleUrl(import.meta.url)

export function missionsPlugin(presenceDirectory?: string | readonly string[]) {
  const inner = missionsV3Plugin()
  const primaryDirectory = typeof presenceDirectory === "string"
    ? presenceDirectory
    : presenceDirectory?.find(Boolean)
  if (!primaryDirectory) return inner
  return Plugin.define({
    id: inner.id,
    effect: (ctx) => Effect.gen(function* () {
      const context = yield* Effect.context<Scope.Scope>()
      // Headless autonomy: Missions stays active without CodeNomad leases; entering
      // followPresence before inner.effect joins the shared follower barrier first so
      // concurrent Locations hold `<lease>.ready` until every Location finishes setup.
      yield* Effect.acquireRelease(
        Effect.promise(() => followPresence(
          primaryDirectory,
          async () => {
            const scope = await Effect.runPromise(Scope.make())
            const run = Effect.runPromiseWith(Context.add(context, Scope.Scope, scope))
            const close = () => Effect.runPromise(Scope.close(scope, Exit.void))
            try {
              await run(inner.effect(ctx))
            } catch (error) {
              await close().catch(() => {})
              throw error
            }
            return close
          },
          undefined,
          async () => true,
          undefined,
          () => true,
          BUNDLE_SHA256,
        )),
        (stop) => Effect.promise(stop),
      )
    }),
  })
}

function createUnifiedPromisePlugin(
  presenceDirectory: string | readonly string[],
  addDeveloperTools: ReturnType<typeof createDeveloperToolTransform>,
): PromisePlugin.Plugin {
  return {
    id: pruningPlugin.id,
    async setup(ctx) {
      const pruningCleanup = await pruningPlugin.setup?.(ctx)
      let memoryHook: { dispose(): void | Promise<void> } | undefined
      let quotaRetryHook: { dispose(): void | Promise<void> } | undefined
      const lifetime = new AbortController()
      let tools: { dispose(): Promise<void> } | undefined
      let disposeBrowserGuide: (() => Promise<void>) | undefined
      let timer: ReturnType<typeof setInterval> | undefined
      let pending: Promise<void> | undefined
      let disposed = false
      const memoryRequest = observeMemoryRequest(presenceDirectory)
      const automationRequest = observeAutomationRequest(presenceDirectory)
      const teardown = async () => {
        const guide = disposeBrowserGuide
        disposeBrowserGuide = undefined
        lifetime.abort()
        memoryRequest.release()
        automationRequest.release()
        return Promise.allSettled([
          Promise.resolve().then(() => quotaRetryHook?.dispose()),
          Promise.resolve().then(() => guide?.()),
          Promise.resolve().then(() => memoryHook?.dispose()),
          Promise.resolve().then(() => tools?.dispose()),
          Promise.resolve().then(() => pruningCleanup?.()),
        ])
      }
      try {
        memoryHook = await registerMemoryPromptHook(ctx)
        quotaRetryHook = await registerQuotaRetryHook(ctx, lifetime.signal)
        const follows = typeof ctx.tool.reload === "function"
        let memoryEnabled = !follows || await memoryRequest.read()
        let automationEnabled = await automationRequest.read()
        const memoryTool = createMemoryToolDefinition()
        const directTool = createDirectToolDefinition()
        tools = await ctx.tool.transform(editor => {
          editor.namespace?.(CODENOMAD_TOOL_NAMESPACE_INFO)
          editor.add(directTool)
          if (memoryEnabled) editor.add(memoryTool)
          if (automationEnabled) addDeveloperTools(editor)
        })
        if (automationEnabled) disposeBrowserGuide = await registerBrowserGuide(ctx)
        let stale = false
        // Reconcile both feature requests in one loop; a failed reload retries at the next interval.
        const reconcile = () => pending ??= (async () => {
          if (disposed) return
          const [nextMemory, nextAutomation] = await Promise.all([
            follows ? memoryRequest.read() : Promise.resolve(memoryEnabled),
            automationRequest.read(),
          ])
          if (disposed) return
          if (nextAutomation !== automationEnabled) {
            if (nextAutomation) {
              if (!disposeBrowserGuide) {
                const registeredGuide = await registerBrowserGuide(ctx)
                if (disposed) {
                  await registeredGuide()
                  return
                }
                disposeBrowserGuide = registeredGuide
              }
            } else {
              const guide = disposeBrowserGuide
              disposeBrowserGuide = undefined
              await guide?.()
              if (disposed) return
            }
          }
          if (disposed) return
          const changed = nextMemory !== memoryEnabled || nextAutomation !== automationEnabled
          if (!changed && !stale) return
          memoryEnabled = nextMemory
          automationEnabled = nextAutomation
          if (follows) {
            stale = true
            await ctx.tool.reload()
            stale = false
          }
        })().catch(error => console.error(error)).finally(() => { pending = undefined })
        timer = setInterval(() => void reconcile(), PRESENCE_INTERVAL_MS)
        timer.unref?.()
        return async () => {
          disposed = true
          clearInterval(timer)
          await pending
          const results = await teardown()
          const failed = results.find((result): result is PromiseRejectedResult => result.status === "rejected")
          if (failed) throw failed.reason
        }
      } catch (error) {
        disposed = true
        clearInterval(timer)
        await teardown()
        throw error
      }
    },
  }
}

// Unified desktop plugin: owns history/pruning/media/search RPCs, pending-requests,
// plugin-versions, extension agents/skills, agent memory and desktop/browser automation
// under one presence loop and one JSON lease.
export function desktopPlugin(presenceDirectory: string | readonly string[]) {
  return Plugin.define({
    id: pruningPlugin.id,
    effect: (ctx) => Effect.gen(function* () {
      // Keep inspected host identity across backend restart/presence reconciliation.
      // In-flight native tool snapshots may still finish their reconnect wait.
      const addDeveloperTools = createDeveloperToolTransform()
      // At load, never from presence: a late registration would bypass the user's
      // permissions and override their own agents or skills.
      yield* registerExtensionAgents(ctx, observeAgentsRequest(presenceDirectory),
        fileURLToPath(import.meta.url), PRESENCE_INTERVAL_MS)
      const context = yield* Effect.context<Scope.Scope>()
      const unified = createUnifiedPromisePlugin(presenceDirectory, addDeveloperTools)
      // Only registration runs in this sealed setup context; pending handlers inherit their later HTTP caller.
      yield* Effect.acquireRelease(Effect.promise(() => followPresence(presenceDirectory, async () => {
        const scope = await Effect.runPromise(Scope.make())
        const run = Effect.runPromiseWith(Context.add(context, Scope.Scope, scope))
        const close = () => Effect.runPromise(Scope.close(scope, Exit.void))
        try {
          const adapted = fromPromise(unified)
          if (!Predicate.isFunction(adapted?.effect)) throw new Error("Unsupported native Promise plugin adapter")
          const setup = adapted.effect(ctx)
          if (!Effect.isEffect(setup)) throw new Error("Unsupported native Promise plugin adapter effect")
          await run(setup)
          await run(registerPendingSnapshot(ctx))
          await run(registerPluginPackageVersions(ctx))
        } catch (error) {
          await close().catch(() => {})
          throw error
        }
        return close
      }, undefined, undefined, ctx.location.directory, undefined, BUNDLE_SHA256)), (stop) => Effect.promise(stop))
    }),
  })
}
