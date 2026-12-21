import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import { existsSync } from "node:fs"
import fs, { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { syncBuiltinESMExports } from "node:module"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { Effect, Exit, Queue, Scope, Stream } from "effect"
import { desktopPlugin, missionsPlugin } from "./plugin"
import {
  observeAutomationRequest,
  observeMemoryRequest,
  PRESENCE_INTERVAL_MS,
  PRESENCE_READY_SUFFIX,
} from "../desktop-plugin-presence"
import { PRUNING_PLUGIN_ID } from "../session-pruning/claim-fence"

async function until(predicate: () => boolean, label: string) {
  for (const deadline = Date.now() + 10_000; !predicate();) {
    assert(Date.now() < deadline, label)
    await new Promise(resolve => setTimeout(resolve, 50))
  }
}

interface FakeContextOptions {
  onContextHook?: () => Promise<void> | void
  onToolTransform?: () => Promise<void> | void
  onPromptHookDispose?: () => void
}

function createFakeEffectContext(directory: string, options: FakeContextOptions = {}) {
  const rpcs = new Map<string, unknown>()
  type ToolRegistration = { name: string; options?: { namespace?: string; codemode?: boolean } }
  type FakeEditor = {
    add(def: ToolRegistration): void
    namespace?(info: { name: string; description: string }): void
  }
  const toolTransforms = new Set<(editor: FakeEditor) => void>()
  const tools = new Map<string, ToolRegistration>()
  const namespaces = new Map<string, string>()
  const hooks = new Map<string, Set<unknown>>()
  const instructionPuts: Array<{ sessionID: string; key: string; value: string }> = []
  const eventListeners = new Set<(event: unknown) => void>()
  const designTransforms: string[] = []
  let reloads = 0

  const rebuildTools = () => {
    tools.clear()
    namespaces.clear()
    for (const transform of toolTransforms) {
      transform({
        add: def => { tools.set(def.name, def) },
        namespace: info => { namespaces.set(info.name, info.description) },
      })
    }
  }

  const unused: any = new Proxy(() => { throw new Error("Unexpected native API or hook") }, { get: () => unused })
  const designDomain = (name: string) => ({
    reload: () => Effect.void,
    transform: () => Effect.sync(() => {
      designTransforms.push(name)
      return { dispose: Effect.void }
    }),
  })
  const rpc = Object.assign(() => {}, {
    register: (definition: { id: string }, handlers: unknown) => Effect.gen(function* () {
      rpcs.set(definition.id, handlers)
      const dispose = Effect.sync(() => { rpcs.delete(definition.id) })
      yield* Effect.addFinalizer(() => dispose)
      return { events: { emit: () => Effect.void }, dispose }
    }),
  })
  const tool = {
    transform: (cb: (editor: FakeEditor) => void) => Effect.gen(function* () {
      if (options.onToolTransform) {
        yield* Effect.tryPromise({ try: () => Promise.resolve(options.onToolTransform!()), catch: cause => cause })
      }
      toolTransforms.add(cb)
      rebuildTools()
      const dispose = Effect.sync(() => {
        toolTransforms.delete(cb)
        rebuildTools()
      })
      yield* Effect.addFinalizer(() => dispose)
      return { dispose }
    }),
    reload: () => Effect.sync(() => {
      reloads++
      rebuildTools()
    }),
  }
  const session = new Proxy({
    hook: (kind: string, cb: unknown) => Effect.gen(function* () {
      if (kind === "context" && options.onContextHook) {
        yield* Effect.tryPromise({ try: () => Promise.resolve(options.onContextHook!()), catch: cause => cause })
      }
      const set = hooks.get(kind) ?? new Set()
      set.add(cb)
      hooks.set(kind, set)
      const dispose = Effect.sync(() => {
        hooks.get(kind)?.delete(cb)
        if (kind === "prompt") options.onPromptHookDispose?.()
      })
      yield* Effect.addFinalizer(() => dispose)
      return { dispose }
    }),
    instructions: {
      entry: {
        put: (entry: { sessionID: string; key: string; value: string }) => Effect.sync(() => {
          instructionPuts.push(entry)
        }),
        remove: () => Effect.void,
      },
    },
  }, { get: (target, property) => Reflect.get(target, property) ?? unused })
  const event = new Proxy({
    subscribe: () => Stream.callback<unknown>(queue => Effect.acquireRelease(
      Effect.sync(() => {
        const listener = (item: unknown) => { Queue.offerUnsafe(queue, item) }
        eventListeners.add(listener)
        return listener
      }),
      listener => Effect.sync(() => { eventListeners.delete(listener) }),
    )),
  }, { get: (target, property) => Reflect.get(target, property) ?? unused })
  const ctx = new Proxy({
    location: { directory, project: { id: "prj_unified" }, workspaceID: undefined },
    app: { version: "2.4.6", channel: "test" },
    options: { databasePath: path.join(directory, "opencode.db") },
    agent: designDomain("agent"),
    skill: designDomain("skill"),
    rpc,
    tool,
    session,
    event,
  }, { get: (target, property) => Reflect.get(target, property) ?? unused })

  return {
    ctx,
    rpcs,
    tools,
    namespaces,
    hooks,
    instructionPuts,
    eventListeners,
    emitEvent: (item: unknown) => {
      for (const listener of eventListeners) listener(item)
    },
    designTransforms,
    reloads: () => reloads,
  }
}

test("unified bundle exports desktopPlugin (codenomad) and missionsPlugin (codenomad.missions)", () => {
  assert.equal(PRUNING_PLUGIN_ID, "codenomad")
  assert.equal(desktopPlugin("/tmp/presence").id, "codenomad")
  assert.equal(missionsPlugin("/tmp/presence").id, "codenomad.missions")
})

test("unified lease >256 bytes carrying opencode agents also activates memory and automation requests", async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-unified-lease-"))
  t.after(() => rm(root, { recursive: true, force: true }))
  const lease = path.join(root, `${randomUUID()}.lease`)
  const bigMarkdown = `---\ndescription: Large extension agent\nmode: primary\n---\n${"x".repeat(4096)}`
  const payload = JSON.stringify({
    version: 1,
    memory: true,
    automation: true,
    opencode: { "agents/large.md": bigMarkdown },
  })
  assert(Buffer.byteLength(payload) > 4096)
  await writeFile(lease, payload)

  const mem = observeMemoryRequest(root)
  const auto = observeAutomationRequest(root)
  t.after(() => { mem.release(); auto.release() })
  assert.equal(await mem.read(), true)
  assert.equal(await auto.read(), true)
})

test("unified desktopPlugin gates memory and automation dynamically under one presence loop", { timeout: 15_000 }, async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-unified-plugin-"))
  t.after(() => rm(root, { recursive: true, force: true }))
  const presence = path.join(root, "presence")
  await mkdir(presence, { recursive: true })
  const lease = path.join(presence, `${randomUUID()}.lease`)
  // Start with a lease requesting neither memory nor automation (standalone server).
  await writeFile(lease, "")

  const spy = createFakeEffectContext(root)
  const scope = await Effect.runPromise(Scope.make())
  t.after(() => Effect.runPromise(Scope.close(scope, Exit.void)))

  await Effect.runPromise(
    desktopPlugin(presence).effect(spy.ctx as never).pipe(Effect.provideService(Scope.Scope, scope)),
  )

  // Core RPCs + session_search + memory prompt hook active; memory/automation tools & browser context hook off.
  assert(spy.rpcs.has("codenomad.session-pruning"))
  assert(spy.rpcs.has("codenomad.pending-requests"))
  assert(spy.rpcs.has("codenomad.plugin-versions"))
  assert(spy.tools.has("session_search"))
  assert(spy.tools.has("direct"))
  assert(!spy.tools.has("memory"))
  assert(!spy.tools.has("inspect"))
  assert.equal(spy.hooks.get("prompt")?.size, 1)
  assert.equal(spy.hooks.get("retry")?.size, 1)
  assert.equal(spy.hooks.get("context")?.size ?? 0, 0)

  // Enable memory + automation + extension agent in one combined lease (>256 bytes).
  await writeFile(lease, JSON.stringify({
    version: 1,
    memory: true,
    automation: true,
    opencode: { "agents/helper.md": `---\ndescription: Helper\nmode: primary\n---\n${"body ".repeat(100)}` },
  }))
  await until(() => spy.tools.has("memory") && spy.tools.has("inspect") && spy.hooks.get("context")?.size === 1,
    "memory, automation tools and browser context hook activate together")
  assert(spy.tools.has("act"))
  assert(spy.tools.has("screenshot"))
  for (const name of ["session_search", "direct", "memory", "inspect", "act", "screenshot"]) {
    assert.deepEqual(spy.tools.get(name)?.options, { namespace: "codenomad", codemode: true }, `${name} is registered in Code Mode`)
  }
  assert.match(spy.namespaces.get("codenomad") ?? "", /CodeNomad/)
  assert(spy.reloads() >= 1)

  // Real Effect Stream subscription delivers `session.created` to `registerBrowserGuide`.
  await until(() => spy.eventListeners.size === 1, "browser guide subscribes to session.created stream")
  spy.emitEvent({
    id: "evt_browser_guide",
    created: Date.now(),
    type: "session.created",
    durable: { aggregateID: "ses_browser_guide", seq: 1, version: 1 },
    data: {
      sessionID: "ses_browser_guide",
      projectID: "prj_unified",
      location: { directory: root },
      slug: "browser-guide",
      version: "2.4.6",
    },
  })
  await until(() => spy.instructionPuts.some(entry => entry.sessionID === "ses_browser_guide" && entry.key === "codenomad.browser"),
    "session.created publishes browser guide instructions")

  // Disable automation while keeping memory enabled.
  await writeFile(lease, JSON.stringify({ version: 1, memory: true }))
  await until(() => !spy.tools.has("inspect") && (spy.hooks.get("context")?.size ?? 0) === 0,
    "automation tools and browser context hook dispose when automation flag drops")
  await until(() => spy.eventListeners.size === 0, "browser guide closes event stream on disposal")
  assert(spy.tools.has("memory"))
  assert(spy.tools.has("session_search"))

  // Remove lease: everything presence-owned disposes cleanly.
  await rm(lease)
  await until(() => !spy.rpcs.has("codenomad.session-pruning") && spy.tools.size === 0,
    "presence disposal tears down all unified registrations")
  assert.equal(spy.hooks.get("prompt")?.size ?? 0, 0)
  assert.equal(spy.hooks.get("retry")?.size ?? 0, 0)
  assert.equal(spy.hooks.get("context")?.size ?? 0, 0)
})

test("teardown during in-flight browser guide registration disposes the guide and skips tool reload", async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-unified-teardown-"))
  t.after(() => rm(root, { recursive: true, force: true }))
  const presence = path.join(root, "presence")
  await mkdir(presence, { recursive: true })
  const lease = path.join(presence, `${randomUUID()}.lease`)
  await writeFile(lease, "")

  let contextHookEntered!: () => void
  const entered = new Promise<void>(resolve => { contextHookEntered = resolve })
  let releaseContextHook!: () => void
  const gate = new Promise<void>(resolve => { releaseContextHook = resolve })
  t.after(() => releaseContextHook())

  const spy = createFakeEffectContext(root, {
    onContextHook: async () => {
      contextHookEntered()
      await gate
    },
  })
  const scope = await Effect.runPromise(Scope.make())
  t.after(() => Effect.runPromise(Scope.close(scope, Exit.void)))

  await Effect.runPromise(
    desktopPlugin(presence).effect(spy.ctx as never).pipe(Effect.provideService(Scope.Scope, scope)),
  )

  await writeFile(lease, JSON.stringify({ version: 1, automation: true }))
  await entered

  const reloadsBefore = spy.reloads()
  const closing = Effect.runPromise(Scope.close(scope, Exit.void))
  // Let teardown set `disposed = true` and start awaiting `pending` before unblocking guide registration.
  await new Promise(resolve => setTimeout(resolve, 25))
  releaseContextHook()
  await closing

  assert.equal(spy.reloads(), reloadsBefore, "ctx.tool.reload must never fire during teardown")
  assert.equal(spy.hooks.get("context")?.size ?? 0, 0, "mid-flight browser guide must be disposed immediately")
  assert.equal(spy.eventListeners.size, 0, "mid-flight browser guide event stream must be closed")
})

test("partial setup failure runs all disposers without masking the original setup error", async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-unified-partial-"))
  t.after(() => rm(root, { recursive: true, force: true }))
  const presence = path.join(root, "presence")
  await mkdir(presence, { recursive: true })
  const lease = path.join(presence, `${randomUUID()}.lease`)
  await writeFile(lease, "")

  let transformCalls = 0
  let promptDisposed = false
  const spy = createFakeEffectContext(root, {
    onToolTransform: () => {
      if (++transformCalls === 2) throw new Error("boom transform")
    },
    onPromptHookDispose: () => {
      promptDisposed = true
      throw new Error("secondary dispose failure")
    },
  })
  const scope = await Effect.runPromise(Scope.make())
  t.after(() => Effect.runPromise(Scope.close(scope, Exit.void)))

  await assert.rejects(
    Effect.runPromise(
      desktopPlugin(presence).effect(spy.ctx as never).pipe(Effect.provideService(Scope.Scope, scope)),
    ),
    /boom transform/,
  )
  assert.equal(promptDisposed, true, "memory prompt hook disposer ran")
  assert.equal(spy.rpcs.size, 0, "pruning cleanup ran even though memory prompt hook disposal threw")
  assert.equal(spy.tools.size, 0, "pruning tool transform disposed cleanly")
})

function createFakeMissionsContext(
  directory: string,
  options: { failToolTransform?: boolean; onToolTransform?: () => Promise<void> | void } = {},
) {
  const storageData = new Map<string, unknown>()
  const rpcs = new Map<string, unknown>()
  const tools = new Map<string, unknown>()
  const hooks = new Map<string, Set<unknown>>()

  const ctx = {
    location: {
      directory,
      project: { id: "prj_missions", canonical: directory },
    },
    storage: {
      get: (key: string) => Effect.sync(() => storageData.get(key)),
      set: (key: string, value: unknown) => Effect.sync(() => { storageData.set(key, value) }),
      remove: (key: string) => Effect.sync(() => { storageData.delete(key) }),
      scan: ({ prefix, after, limit = 100 }: { prefix: string; after?: string; limit?: number }) =>
        Effect.sync(() => {
          const keys = [...storageData.keys()].filter(k => k.startsWith(prefix) && (!after || k > after)).sort()
          const slice = keys.slice(0, limit)
          return {
            entries: slice.map(key => ({ key, value: storageData.get(key) })),
            ...(keys.length > limit ? { next: slice.at(-1) } : {}),
          }
        }),
    },
    experimental: {
      automation: {
        list: () => Effect.sync(() => []),
      },
    },
    session: {
      hook: (kind: string, cb: unknown) => Effect.gen(function* () {
        const set = hooks.get(kind) ?? new Set()
        set.add(cb)
        hooks.set(kind, set)
        const dispose = Effect.sync(() => { hooks.get(kind)?.delete(cb) })
        yield* Effect.addFinalizer(() => dispose)
        return { dispose }
      }),
    },
    tool: {
      transform: (cb: (editor: { add(def: { name: string }): void; namespace?(info: unknown): void }) => void) =>
        Effect.gen(function* () {
          if (options.onToolTransform) {
            yield* Effect.tryPromise({ try: () => Promise.resolve(options.onToolTransform!()), catch: cause => cause })
          }
          if (options.failToolTransform) {
            return yield* Effect.fail(new Error("missions tool transform failed"))
          }
          const added: string[] = []
          cb({
            add: def => {
              added.push(def.name)
              tools.set(def.name, def)
            },
            namespace: () => {},
          })
          const dispose = Effect.sync(() => {
            for (const name of added) tools.delete(name)
          })
          yield* Effect.addFinalizer(() => dispose)
          return { dispose }
        }),
    },
    rpc: Object.assign(
      () => ({
        events: {
          subscribe: () => Stream.never,
        },
      }),
      {
        register: (definition: { id: string }, handlers: unknown) => Effect.gen(function* () {
          rpcs.set(definition.id, handlers)
          const dispose = Effect.sync(() => { rpcs.delete(definition.id) })
          yield* Effect.addFinalizer(() => dispose)
          return { events: { emit: () => Effect.void }, dispose }
        }),
      },
    ),
    event: {
      subscribe: () => Stream.never,
    },
  }

  return { ctx, rpcs, tools, hooks }
}

test("missionsPlugin stays active without any lease and survives lease removal", { timeout: 15_000 }, async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-missions-headless-"))
  const presence = path.join(root, "presence")
  await mkdir(presence, { recursive: true })

  let emptyScans = 0
  const originalReaddir = fs.readdir
  t.mock.method(fs, "readdir", async (...args: Parameters<typeof fs.readdir>) => {
    const result = await originalReaddir(...args)
    if (args[0] === presence && result.length === 0) emptyScans++
    return result
  })
  syncBuiltinESMExports()
  t.after(async () => {
    t.mock.restoreAll()
    syncBuiltinESMExports()
    await rm(root, { recursive: true, force: true })
  })

  const spy = createFakeMissionsContext(root)
  const scope = await Effect.runPromise(Scope.make())
  t.after(() => Effect.runPromise(Scope.close(scope, Exit.void)))

  await Effect.runPromise(
    missionsPlugin(presence).effect(spy.ctx as never).pipe(Effect.provideService(Scope.Scope, scope)),
  )

  assert(spy.rpcs.has("codenomad.missions"), "Missions RPC registers with no presence lease")
  assert(spy.tools.size > 0, "Missions tools register with no presence lease")
  assert.equal(spy.hooks.get("context")?.size, 1)
  assert.equal(spy.hooks.get("experimental.idle")?.size, 1)

  const lease = path.join(presence, `${randomUUID()}.lease`)
  await writeFile(lease, "")
  await until(() => existsSync(`${lease}${PRESENCE_READY_SUFFIX}`), "late lease receives .ready marker")

  const emptyScansBefore = emptyScans
  await rm(lease)
  await rm(`${lease}${PRESENCE_READY_SUFFIX}`)
  await until(() => emptyScans > emptyScansBefore, "presence loop confirms empty directory rescan after lease removal")
  await new Promise(resolve => setTimeout(resolve, 100))

  assert(spy.rpcs.has("codenomad.missions"), "Missions RPC stays active after lease expires/disappears")
  assert(spy.tools.size > 0, "Missions tools stay active after lease disappears")
  assert.equal(spy.hooks.get("context")?.size, 1)
  assert.equal(spy.hooks.get("experimental.idle")?.size, 1)
})

test("missionsPlugin writes .ready for existing and restarted leases in the primary presence directory", { timeout: 15_000 }, async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-missions-ready-"))
  t.after(() => rm(root, { recursive: true, force: true }))
  const primary = path.join(root, "primary")
  const older = path.join(root, "older")
  await mkdir(primary, { recursive: true })
  await mkdir(older, { recursive: true })

  const initialLease = path.join(primary, `${randomUUID()}.lease`)
  const olderLease = path.join(older, `${randomUUID()}.lease`)
  await writeFile(initialLease, "")
  await writeFile(olderLease, "")

  const spy = createFakeMissionsContext(root)
  const scope = await Effect.runPromise(Scope.make())
  t.after(() => Effect.runPromise(Scope.close(scope, Exit.void)))

  await Effect.runPromise(
    missionsPlugin([primary, older]).effect(spy.ctx as never).pipe(Effect.provideService(Scope.Scope, scope)),
  )

  await until(() => existsSync(`${initialLease}${PRESENCE_READY_SUFFIX}`), "existing lease receives .ready marker")
  assert.equal(existsSync(`${olderLease}${PRESENCE_READY_SUFFIX}`), false, "read-only older presence directory is never written")

  await rm(initialLease)
  await rm(`${initialLease}${PRESENCE_READY_SUFFIX}`)
  const restartedLease = path.join(primary, `${randomUUID()}.lease`)
  await writeFile(restartedLease, "")

  await until(() => existsSync(`${restartedLease}${PRESENCE_READY_SUFFIX}`), "new lease after restart receives .ready marker")
})

test("missionsPlugin holds .ready across concurrent locations until all finish registration", { timeout: 15_000 }, async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-missions-concurrent-"))
  t.after(() => rm(root, { recursive: true, force: true }))

  // 1. Resolve case: Location A finishes immediately while Location B blocks; .ready waits for B.
  const presenceResolve = path.join(root, "presence-resolve")
  await mkdir(presenceResolve, { recursive: true })
  const leaseResolve = path.join(presenceResolve, `${randomUUID()}.lease`)
  await writeFile(leaseResolve, "")

  let bEnteredResolve!: () => void
  const bEntered = new Promise<void>(resolve => { bEnteredResolve = resolve })
  let finishB!: () => void
  const bGate = new Promise<void>(resolve => { finishB = resolve })

  const spyA1 = createFakeMissionsContext(path.join(root, "a1"))
  const spyB1 = createFakeMissionsContext(path.join(root, "b1"), {
    onToolTransform: async () => {
      bEnteredResolve()
      await bGate
    },
  })
  const scopeA1 = await Effect.runPromise(Scope.make())
  const scopeB1 = await Effect.runPromise(Scope.make())
  const pluginResolve = missionsPlugin(presenceResolve)
  const startA1 = Effect.runPromise(pluginResolve.effect(spyA1.ctx as never).pipe(Effect.provideService(Scope.Scope, scopeA1)))
  const startB1 = Effect.runPromise(pluginResolve.effect(spyB1.ctx as never).pipe(Effect.provideService(Scope.Scope, scopeB1)))
  t.after(async () => {
    finishB()
    await Promise.allSettled([startA1, startB1])
    await Effect.runPromise(Scope.close(scopeA1, Exit.void))
    await Effect.runPromise(Scope.close(scopeB1, Exit.void))
  })

  await Promise.all([startA1, bEntered])
  await new Promise(resolve => setTimeout(resolve, 100))
  assert.equal(existsSync(`${leaseResolve}${PRESENCE_READY_SUFFIX}`), false, "Location A must not write .ready while Location B is still registering")

  finishB()
  await startB1
  await until(() => existsSync(`${leaseResolve}${PRESENCE_READY_SUFFIX}`), ".ready is written once every concurrent location finishes")

  // 2. Reject case: Location A finishes while Location B blocks and then rejects; .ready stays withheld while B is in flight, B rolls back cleanly, and A stays active.
  const presenceReject = path.join(root, "presence-reject")
  await mkdir(presenceReject, { recursive: true })
  const leaseReject = path.join(presenceReject, `${randomUUID()}.lease`)
  await writeFile(leaseReject, "")

  let bRejectEntered!: () => void
  const b2Entered = new Promise<void>(resolve => { bRejectEntered = resolve })
  let rejectB!: (error: Error) => void
  const b2Gate = new Promise<void>((_resolve, reject) => { rejectB = reject })

  const spyA2 = createFakeMissionsContext(path.join(root, "a2"))
  const spyB2 = createFakeMissionsContext(path.join(root, "b2"), {
    onToolTransform: async () => {
      bRejectEntered()
      await b2Gate
    },
  })
  const scopeA2 = await Effect.runPromise(Scope.make())
  const scopeB2 = await Effect.runPromise(Scope.make())
  const pluginReject = missionsPlugin(presenceReject)
  const startA2 = Effect.runPromise(pluginReject.effect(spyA2.ctx as never).pipe(Effect.provideService(Scope.Scope, scopeA2)))
  const startB2 = Effect.runPromise(pluginReject.effect(spyB2.ctx as never).pipe(Effect.provideService(Scope.Scope, scopeB2)))
  void startB2.catch(() => {})
  t.after(async () => {
    rejectB(new Error("cleanup"))
    await Promise.allSettled([startA2, startB2])
    await Effect.runPromise(Scope.close(scopeA2, Exit.void))
    await Effect.runPromise(Scope.close(scopeB2, Exit.void))
  })

  await Promise.all([startA2, b2Entered])
  await new Promise(resolve => setTimeout(resolve, 100))
  assert.equal(existsSync(`${leaseReject}${PRESENCE_READY_SUFFIX}`), false, "Location A must not write .ready while Location B is still registering")

  rejectB(new Error("location B setup failed"))
  await assert.rejects(startB2, /location B setup failed/)
  assert.equal(spyB2.rpcs.size, 0, "failed Location B rolls back its partial Missions RPC registration")
  assert(spyA2.rpcs.has("codenomad.missions"), "healthy Location A remains active after Location B fails")
  assert(spyA2.tools.size > 0, "healthy Location A tools remain active after Location B fails")
})

test("missionsPlugin withholds .ready when Missions registration fails", async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-missions-fail-"))
  t.after(() => rm(root, { recursive: true, force: true }))
  const presence = path.join(root, "presence")
  await mkdir(presence, { recursive: true })
  const lease = path.join(presence, `${randomUUID()}.lease`)
  await writeFile(lease, "")

  const spy = createFakeMissionsContext(root, { failToolTransform: true })
  const scope = await Effect.runPromise(Scope.make())
  t.after(() => Effect.runPromise(Scope.close(scope, Exit.void)))

  await assert.rejects(
    Effect.runPromise(
      missionsPlugin(presence).effect(spy.ctx as never).pipe(Effect.provideService(Scope.Scope, scope)),
    ),
    /missions tool transform failed/,
  )
  assert.equal(spy.rpcs.size, 0, "failed setup rolls back partial Missions RPC registration")
  await new Promise(resolve => setTimeout(resolve, 100))
  assert.equal(existsSync(`${lease}${PRESENCE_READY_SUFFIX}`), false, ".ready must not be written when setup fails")
})

test("missionsPlugin stops cleanly on scope disposal without affecting sibling locations", { timeout: 15_000 }, async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-missions-dispose-"))
  t.after(() => rm(root, { recursive: true, force: true }))
  const presence = path.join(root, "presence")
  await mkdir(presence, { recursive: true })

  const spyA = createFakeMissionsContext(path.join(root, "a"))
  const spyB = createFakeMissionsContext(path.join(root, "b"))
  const scopeA = await Effect.runPromise(Scope.make())
  const scopeB = await Effect.runPromise(Scope.make())
  t.after(async () => {
    await Effect.runPromise(Scope.close(scopeA, Exit.void))
    await Effect.runPromise(Scope.close(scopeB, Exit.void))
  })

  const plugin = missionsPlugin(presence)
  await Effect.runPromise(plugin.effect(spyA.ctx as never).pipe(Effect.provideService(Scope.Scope, scopeA)))
  await Effect.runPromise(plugin.effect(spyB.ctx as never).pipe(Effect.provideService(Scope.Scope, scopeB)))

  await Effect.runPromise(Scope.close(scopeA, Exit.void))
  assert.equal(spyA.rpcs.size, 0, "disposed location releases its own RPC")
  assert(spyB.rpcs.has("codenomad.missions"), "sibling location remains active")
  assert(spyB.tools.size > 0, "sibling location tools remain active")

  const leaseWhileBActive = path.join(presence, `${randomUUID()}.lease`)
  await writeFile(leaseWhileBActive, "")
  await until(() => existsSync(`${leaseWhileBActive}${PRESENCE_READY_SUFFIX}`), "remaining location still acknowledges leases")

  await Effect.runPromise(Scope.close(scopeB, Exit.void))
  assert.equal(spyB.rpcs.size, 0, "final location releases its RPC")

  const leaseAfterStop = path.join(presence, `${randomUUID()}.lease`)
  await writeFile(leaseAfterStop, "")
  await new Promise(resolve => setTimeout(resolve, PRESENCE_INTERVAL_MS + 400))
  assert.equal(existsSync(`${leaseAfterStop}${PRESENCE_READY_SUFFIX}`), false, "stopped followers leave no polling timers")
})

test("missionsPlugin works unchanged without a presenceDirectory", async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-missions-nopresence-"))
  t.after(() => rm(root, { recursive: true, force: true }))

  const spy = createFakeMissionsContext(root)
  const scope = await Effect.runPromise(Scope.make())
  t.after(() => Effect.runPromise(Scope.close(scope, Exit.void)))

  await Effect.runPromise(
    missionsPlugin().effect(spy.ctx as never).pipe(Effect.provideService(Scope.Scope, scope)),
  )
  assert(spy.rpcs.has("codenomad.missions"))
  assert(spy.tools.size > 0)
  assert.equal(spy.hooks.get("context")?.size, 1)

  await Effect.runPromise(Scope.close(scope, Exit.void))
  assert.equal(spy.rpcs.size, 0)
  assert.equal(spy.tools.size, 0)
})
