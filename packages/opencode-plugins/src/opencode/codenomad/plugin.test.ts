import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { Effect, Exit, Scope } from "effect"
import { desktopPlugin, missionsPlugin } from "./plugin"
import { observeAutomationRequest, observeMemoryRequest } from "../desktop-plugin-presence"
import { PRUNING_PLUGIN_ID } from "../session-pruning/claim-fence"

async function until(predicate: () => boolean, label: string) {
  for (const deadline = Date.now() + 10_000; !predicate();) {
    assert(Date.now() < deadline, label)
    await new Promise(resolve => setTimeout(resolve, 50))
  }
}

function createFakeEffectContext(directory: string) {
  const rpcs = new Map<string, unknown>()
  const toolTransforms = new Set<(editor: { add(def: { name: string }): void }) => void>()
  const tools = new Set<string>()
  const hooks = new Map<string, Set<unknown>>()
  const designTransforms: string[] = []
  let reloads = 0

  const rebuildTools = () => {
    tools.clear()
    for (const transform of toolTransforms) {
      transform({ add: (def: { name: string }) => { tools.add(def.name) } })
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
    transform: (cb: (editor: { add(def: { name: string }): void }) => void) => Effect.gen(function* () {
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
      const set = hooks.get(kind) ?? new Set()
      set.add(cb)
      hooks.set(kind, set)
      const dispose = Effect.sync(() => { hooks.get(kind)?.delete(cb) })
      yield* Effect.addFinalizer(() => dispose)
      return { dispose }
    }),
    instructions: {
      entry: {
        put: () => Effect.void,
        remove: () => Effect.void,
      },
    },
  }, { get: (target, property) => Reflect.get(target, property) ?? unused })
  const event = new Proxy({
    subscribe: () => ({
      [Symbol.asyncIterator]: () => ({
        next: () => new Promise(() => {}),
      }),
    }),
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

  return { ctx, rpcs, tools, hooks, designTransforms, reloads: () => reloads }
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

test("unified desktopPlugin gates memory and automation dynamically under one presence loop", async t => {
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
  assert(!spy.tools.has("memory"))
  assert(!spy.tools.has("inspect"))
  assert.equal(spy.hooks.get("prompt")?.size, 1)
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
  assert(spy.reloads() >= 1)

  // Disable automation while keeping memory enabled.
  await writeFile(lease, JSON.stringify({ version: 1, memory: true }))
  await until(() => !spy.tools.has("inspect") && (spy.hooks.get("context")?.size ?? 0) === 0,
    "automation tools and browser context hook dispose when automation flag drops")
  assert(spy.tools.has("memory"))
  assert(spy.tools.has("session_search"))

  // Remove lease: everything presence-owned disposes cleanly.
  await rm(lease)
  await until(() => !spy.rpcs.has("codenomad.session-pruning") && spy.tools.size === 0,
    "presence disposal tears down all unified registrations")
  assert.equal(spy.hooks.get("prompt")?.size ?? 0, 0)
  assert.equal(spy.hooks.get("context")?.size ?? 0, 0)
})
