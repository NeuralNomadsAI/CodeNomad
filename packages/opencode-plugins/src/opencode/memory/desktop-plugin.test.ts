import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import http from "node:http"
import type { AddressInfo } from "node:net"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { AUTOMATION_BRIDGE_PATH, createAutomationBridgeRegistration, publishAutomationBridge } from "../automation-plugin"
import { desktopPlugin } from "./desktop-plugin"
import { memoryLeaseContent } from "./activation"

type Definition = {
  name: string
  options: { namespace: string; codemode: boolean }
  input: { properties: object; additionalProperties: boolean }
  execute(input: unknown, tool: { sessionID: string; signal: AbortSignal }): Promise<{ content: string }>
}

async function until(predicate: () => boolean, label: string) {
  for (const deadline = Date.now() + 10_000; !predicate();) {
    assert(Date.now() < deadline, label)
    await new Promise(resolve => setTimeout(resolve, 50))
  }
}

async function fixture(t: test.TestContext, { enabled = true, backendCount = 1 } = {}) {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-memory-plugin-"))
  const previous = Object.fromEntries(["LOCALAPPDATA", "XDG_RUNTIME_DIR", "WSL_DISTRO_NAME"].map(key => [key, process.env[key]]))
  process.env.LOCALAPPDATA = root
  process.env.XDG_RUNTIME_DIR = root
  delete process.env.WSL_DISTRO_NAME
  const calls: Array<{ sessionID: string; command: unknown }> = []
  // The registered transform, replayed like the native registry on every read.
  let transform: ((editor: { add(definition: Definition): void }) => void) | undefined
  let reloads = 0
  const definitions = () => {
    const added: Definition[] = []
    transform?.({ add: definition => { added.push(definition) } })
    return added
  }
  let response: { status: number; body: object } | "lost" = { status: 200, body: { result: { entries: [] } } }
  let probes = 0, disposed = 0
  let context: unknown = { supported: true, value: "MEMORY TITLES" }, hook: ((event: { sessionID: string }) => Promise<void>) | undefined
  let retryHook: ((event: {
    sessionID: string
    agent: string
    model: { providerID: string; id: string; variant?: string }
    error: { type: string; message: string; status?: number; retryAfterMs?: number; response?: { body: string } }
    attempt: number
    decision: { retry: false } | { retry: true; delay: number }
  }) => Promise<void>) | undefined
  const instructions: unknown[] = [], contexts: string[] = [], quotaRetries: unknown[] = []
  let hookDisposed = 0, retryHookDisposed = 0
  let quotaRetryResponse: { status: number; body: object } | "lost" = { status: 200, body: { result: { decision: "keep" } } }
  let owned = true
  let instructionStatus = 204
  let beforeProbe = async () => {}, beforeContext = async () => {}
  let beforeInstruction = async (_kind: string) => {}
  const registrations = Array.from({ length: backendCount }, () => createAutomationBridgeRegistration("http://127.0.0.1"))
  const app = http.createServer((request, reply) => {
    if (request.method !== "POST" || request.url !== AUTOMATION_BRIDGE_PATH) {
      reply.writeHead(404)
      reply.end()
      return
    }
    const chunks: Buffer[] = []
    request.on("data", chunk => chunks.push(Buffer.from(chunk)))
    request.on("end", () => {
      void (async () => {
        const send = (status: number, payload: unknown) => {
          reply.writeHead(status, { "Content-Type": "application/json" })
          reply.end(JSON.stringify(payload))
        }
        try {
          assert(registrations.some(registration => registration.token === request.headers["x-codenomad-automation-token"]))
          const body = JSON.parse(Buffer.concat(chunks).toString("utf8")) as { mode: string; sessionID: string; command: unknown }
          if (body.mode === "memory-probe" || body.mode === "quota-probe") {
            probes++
            await beforeProbe()
            return owned ? send(200, { result: { available: true } }) : send(400, { code: "invalid" })
          }
          if (body.mode === "quota-retry") {
            quotaRetries.push(body)
            if (!owned) return send(404, { error: "Session is not owned" })
            if (quotaRetryResponse === "lost") { reply.destroy(); return }
            return send(quotaRetryResponse.status, quotaRetryResponse.body)
          }
          if (body.mode === "memory-context") {
            contexts.push(body.sessionID)
            await beforeContext()
            if (!owned) return send(400, { code: "invalid" })
            return context === "unavailable" ? send(503, { code: "unreadable" }) : send(200, { result: context })
          }
          assert.equal(body.mode, "memory-input")
          calls.push({ sessionID: body.sessionID, command: body.command })
          if (response === "lost") { reply.destroy(); return }
          send(response.status, response.body)
        } catch (error) {
          if (!reply.headersSent && !reply.destroyed) send(500, { error: String(error) })
        }
      })()
    })
  })
  await new Promise<void>(resolve => app.listen(0, "127.0.0.1", resolve))
  const url = `http://127.0.0.1:${(app.address() as AddressInfo).port}`
  const remove = await Promise.all(registrations.map(registration =>
    publishAutomationBridge({ ...registration, url: `${url}${AUTOMATION_BRIDGE_PATH}` })))
  const presence = path.join(root, "presence")
  await mkdir(presence)
  const lease = path.join(presence, `${randomUUID()}.lease`)
  await writeFile(lease, memoryLeaseContent(enabled))
  const plugin = desktopPlugin(presence)
  const cleanup = await plugin.setup!({ session: {
    hook: async (kind: string, callback: unknown) => {
      if (kind === "prompt") {
        hook = callback as typeof hook
        return { dispose() { hookDisposed++ } }
      }
      if (kind === "retry") {
        retryHook = callback as typeof retryHook
        return { dispose() { retryHookDisposed++ } }
      }
      assert.fail(`unexpected hook kind: ${kind}`)
    },
    instructions: { entry: {
      put: async (input: unknown) => { instructions.push(input); await beforeInstruction("put"); if (instructionStatus !== 204) throw new Error("503") },
      remove: async (input: unknown) => { instructions.push(input); await beforeInstruction("remove"); if (instructionStatus !== 204) throw new Error("503") },
    } },
  }, tool: {
    transform: async (callback: typeof transform) => {
      transform = callback
      return { dispose: async () => { disposed++; transform = undefined } }
    },
    reload: async () => { reloads++ },
  } } as never) as () => Promise<void>
  t.after(async () => {
    await cleanup(); await Promise.all(remove.map(dispose => dispose()))
    app.closeAllConnections()
    await new Promise<void>(resolve => app.close(() => resolve()))
    for (const [key, value] of Object.entries(previous)) { if (value === undefined) delete process.env[key]; else process.env[key] = value }
    await rm(root, { recursive: true, force: true })
  })
  assert.equal(plugin.id, "codenomad.memory")
  assert.equal(definitions().length, enabled ? 1 : 0)
  const tool = definitions()[0]!
  if (enabled) {
    assert.equal(tool.name, "memory")
    assert.deepEqual(tool.options, { namespace: "codenomad", codemode: true })
    assert.equal(tool.input.additionalProperties, false)
    assert.equal("sessionId" in tool.input.properties, false)
    assert.equal("sessionID" in tool.input.properties, false)
  }
  return { tool, calls, setResponse(value: typeof response) { response = value }, cleanup,
    definitions, reloads: () => reloads, request: (value: boolean) => writeFile(lease, memoryLeaseContent(value)),
    instructions, contexts, setContext(value: unknown) { context = value }, prompt: (sessionID: string) => hook!({ sessionID }), hookDisposed: () => hookDisposed,
    retryHookDisposed: () => retryHookDisposed, quotaRetries,
    setQuotaRetryResponse(value: typeof quotaRetryResponse) { quotaRetryResponse = value },
    retry: (event: Parameters<NonNullable<typeof retryHook>>[0]) => retryHook!(event),
    setOwned(value: boolean) { owned = value },
    setInstructionStatus(value: number) { instructionStatus = value },
    beforeProbe(value: typeof beforeProbe) { beforeProbe = value },
    beforeContext(value: typeof beforeContext) { beforeContext = value },
    beforeInstruction(value: typeof beforeInstruction) { beforeInstruction = value },
    probes: () => probes, disposed: () => disposed,
    execute: (input: object, signal = new AbortController().signal) => tool.execute({ scope: "global", ...input }, { sessionID: "ses_native", signal }) }
}

test("native memory tools route every action using only the execution session and dispose with presence", async t => {
  const f = await fixture(t)
  await f.execute({ action: "list" })
  for (const query of ["entry_id", "Exact title"]) await f.execute({ action: "read", query })
  const content = { title: "Editor", type: "preference", text: "Use Vim." }
  await f.execute({ action: "save", ...content })
  await f.execute({ action: "save", ...content, id: "entry_id", revision: "a".repeat(64) })
  await f.execute({ action: "delete", id: "entry_id", revision: "b".repeat(64) })
  assert.deepEqual(f.calls, [
    { sessionID: "ses_native", command: { action: "list", scope: "global" } },
    ...["entry_id", "Exact title"].map(query => ({ sessionID: "ses_native", command: { action: "read", scope: "global", query } })),
    { sessionID: "ses_native", command: { action: "save", scope: "global", content } },
    { sessionID: "ses_native", command: { action: "save", scope: "global", id: "entry_id", revision: "a".repeat(64), content } },
    { sessionID: "ses_native", command: { action: "delete", scope: "global", id: "entry_id", revision: "b".repeat(64) } },
  ])
  const before = f.probes()
  for (const input of [{ action: "list", sessionID: "forged" }, { action: "list", sessionId: "forged" },
    { action: "delete", id: "entry_id" }, { action: "save", title: "Missing text" }, { action: "list", projectId: "forged" }]) {
    await assert.rejects(f.execute(input), /Invalid memory input/)
  }
  assert.equal(f.probes(), before, "invalid or forged input never reaches discovery")
  await f.cleanup()
  assert.equal(f.disposed(), 1)
})

test("the native tool follows the backend's memory request while the prompt hook keeps clearing stale instructions", async t => {
  const f = await fixture(t, { enabled: false })
  assert.equal(f.definitions().length, 0, "disabled memory registers no model-visible tool")
  f.setContext({ supported: true, value: null })
  await f.prompt("ses_disabled")
  assert.deepEqual(f.instructions, [{ sessionID: "ses_disabled", key: "codenomad.memory" }], "the prompt hook still removes stale memory instructions")
  await f.request(true)
  await until(() => f.definitions().length === 1, "enabling memory registers the tool")
  assert.equal(f.definitions()[0]!.name, "memory")
  const reloads = f.reloads()
  assert.ok(reloads >= 1, "the change reaches the native registry through a reload")
  await new Promise(resolve => setTimeout(resolve, 2_500))
  assert.equal(f.reloads(), reloads, "an unchanged request never reloads")
  await f.request(false)
  await until(() => f.definitions().length === 0, "disabling memory withdraws the tool")
  await f.cleanup()
  assert.equal(f.disposed(), 1)
})

test("awaited prompt hook resolves each native child's own context, removes only its key and follows presence lifetime", async t => {
  const f = await fixture(t)
  await f.prompt("ses_native_child")
  assert.deepEqual(f.contexts, ["ses_native_child"])
  assert.equal(f.probes(), 0, "a sole backend checks ownership in the child's context request")
  assert.deepEqual(f.instructions, [{ sessionID: "ses_native_child", key: "codenomad.memory", value: "MEMORY TITLES" }])
  f.setContext({ supported: true, value: null })
  await f.prompt("ses_native_child")
  assert.deepEqual(f.instructions[1], { sessionID: "ses_native_child", key: "codenomad.memory" })
  f.setContext({ supported: false })
  await f.prompt("ses_native_child")
  assert.equal(f.instructions.length, 2)
  f.setContext("unavailable")
  await f.prompt("ses_native_child")
  assert.deepEqual(f.instructions[2], { sessionID: "ses_native_child", key: "codenomad.memory" }, "failed preparation clears stale memory and preserves native admission")
  f.setOwned(false)
  await f.prompt("ses_unowned")
  assert.deepEqual(f.instructions[3], { sessionID: "ses_unowned", key: "codenomad.memory" }, "an explicit ownership refusal clears stale memory without blocking unrelated Locations")
  await f.cleanup()
  assert.equal(f.hookDisposed(), 1)
})

for (const stage of ["put", "remove", "cleanup after a failed put"] as const) {
  test(`a retired presence cannot change its successor's memory instructions: ${stage}`, async t => {
    const f = await fixture(t)
    let reached!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { reached = resolve })
    const gate = new Promise<void>(resolve => { release = resolve })
    const hang = async () => { reached(); await gate }
    if (stage === "cleanup after a failed put") {
      f.beforeInstruction(async () => { await hang(); throw new Error("uncertain put") })
    } else {
      if (stage === "remove") f.setContext({ supported: true, value: null })
      f.beforeContext(hang)
    }
    const pending = f.prompt("ses_child")
    try {
      await Promise.race([started, pending.then(() => assert.fail("request never started"))])
      await f.cleanup()
      assert.equal(f.hookDisposed(), 1)
    } finally { release() }
    await pending
    await new Promise<void>(resolve => setImmediate(resolve))
    assert.equal(f.instructions.length, stage === "cleanup after a failed put" ? 1 : 0, "the request outlived its presence")
  })
}

test("native prompt hooks tolerate failed memory puts and removals without replaying a put", async t => {
  const f = await fixture(t)
  const warn = t.mock.method(console, "warn", () => {})
  f.setInstructionStatus(503)
  await f.prompt("ses_native_child")
  assert.deepEqual(f.instructions, [
    { sessionID: "ses_native_child", key: "codenomad.memory", value: "MEMORY TITLES" },
    { sessionID: "ses_native_child", key: "codenomad.memory" },
  ])
  f.setContext({ supported: true, value: null })
  await f.prompt("ses_native_child")
  assert.equal(f.instructions.length, 3, "disabled cleanup is attempted once even when it fails")
  assert.deepEqual(warn.mock.calls.map(call => call.arguments), [
    ["codenomad.memory: instruction publication failed"],
    ["codenomad.memory: instruction cleanup failed"],
    ["codenomad.memory: instruction publication failed"],
  ])
})

test("agent-facing errors preserve capacity titles and never replay uncertain writes", async t => {
  const f = await fixture(t)
  f.setResponse({ status: 403, body: { code: "disabled", error: "private path" } })
  await assert.rejects(f.execute({ action: "save", title: "Editor", type: "fact", text: "Vim" }), /disabled.*Preferences/)
  f.setResponse({ status: 409, body: { code: "full", titles: ["Editor", "Project checks"] } })
  await assert.rejects(f.execute({ action: "save", title: "Editor", type: "fact", text: "Vim" }), /Merge or delete.*Editor.*Project checks/)
  f.setResponse({ status: 409, body: { code: "conflict" } })
  await assert.rejects(f.execute({ action: "delete", id: "entry_id", revision: "a".repeat(64) }), /read the current entry/)
  f.setResponse("lost")
  const before = f.calls.length
  await assert.rejects(f.execute({ action: "save", title: "Editor", type: "fact", text: "Vim" }), /Do not replay.*List\/read/)
  assert.equal(f.calls.length, before + 1, "a lost mutation response produces exactly one dispatch")
  await assert.rejects(f.execute({ action: "list" }), /unavailable/)
})

test("cancelling the tool during ownership discovery sends zero memory-input mutations", async t => {
  const f = await fixture(t), controller = new AbortController()
  let reached!: () => void, release!: () => void
  const started = new Promise<void>(resolve => { reached = resolve })
  const gate = new Promise<void>(resolve => { release = resolve })
  f.beforeProbe(async () => { reached(); await gate })
  const pending = f.execute({ action: "save", title: "Cancelled", type: "fact", text: "Never publish" }, controller.signal)
  const rejected = assert.rejects(pending)
  await started
  controller.abort()
  release()
  await rejected
  assert.deepEqual(f.calls, [])
  const before = f.probes()
  await assert.rejects(f.execute({ action: "delete", id: "entry_id", revision: "a".repeat(64) }, controller.signal))
  assert.equal(f.probes(), before, "already cancelled tools never discover a backend")
})

for (const stage of ["probe", "context", "put", "remove", "cleanup"] as const) {
  test(`native prompt admission bounds a hanging ${stage} with the same memory budget`, async t => {
    const f = await fixture(t, { backendCount: stage === "probe" ? 2 : 1 })
    const warn = t.mock.method(console, "warn", () => {})
    let reached!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { reached = resolve })
    const gate = new Promise<void>(resolve => { release = resolve })
    const hang = async () => { reached(); await gate }
    if (stage === "probe") f.beforeProbe(hang)
    if (stage === "context") f.beforeContext(hang)
    if (stage === "remove") f.setContext({ supported: true, value: null })
    if (stage === "put" || stage === "remove" || stage === "cleanup") f.beforeInstruction(async kind => {
      if (stage === "cleanup" && kind === "put") throw new Error("uncertain put")
      await hang()
    })
    t.mock.timers.enable({ apis: ["setTimeout"] })
    try {
      const pending = f.prompt("ses_child")
      await started
      t.mock.timers.tick(2_000)
      await pending
      const count = f.instructions.length
      release()
      await new Promise<void>(resolve => setImmediate(resolve))
      assert.equal(f.instructions.length, count, "expired hooks never issue a late put/cleanup")
      assert.equal(count, stage === "probe" || stage === "context" ? 0 : stage === "cleanup" ? 2 : 1)
      const message = stage === "probe" || stage === "context"
        ? "codenomad.memory: context retrieval timed out"
        : "codenomad.memory: instruction publication timed out"
      assert.deepEqual(warn.mock.calls.at(-1)?.arguments, [message])
    } finally { release(); t.mock.timers.reset() }
  })
}

test("retry hook delegates quota failures to the owning backend and fails open otherwise", async t => {
  const f = await fixture(t)

  const nonQuota = {
    sessionID: "ses_retry",
    agent: "build",
    model: { providerID: "anthropic", id: "claude-sonnet-5" },
    error: { type: "provider.unavailable", message: "503 upstream", status: 503 },
    attempt: 1,
    decision: { retry: true as const, delay: 1_000 },
  }
  await f.retry(nonQuota)
  assert.equal(f.quotaRetries.length, 0, "non-quota failures never hit the bridge")
  assert.deepEqual(nonQuota.decision, { retry: true, delay: 1_000 })

  f.setQuotaRetryResponse({ status: 200, body: { result: { decision: "retry", delayMs: 250 } } })
  const rotated = {
    sessionID: "ses_retry",
    agent: "build",
    model: { providerID: "google", id: "gemini-4-neon" },
    error: { type: "provider.quota", message: "Quota exhausted", status: 429 },
    attempt: 1,
    decision: { retry: false as const },
  }
  await f.retry(rotated)
  assert.equal(f.quotaRetries.length, 1)
  assert.deepEqual(rotated.decision, { retry: true, delay: 250 })

  f.setQuotaRetryResponse({ status: 200, body: { result: { decision: "stop" } } })
  const paused = {
    sessionID: "ses_retry",
    agent: "build",
    model: { providerID: "google", id: "gemini-4-neon" },
    error: { type: "provider.rate-limit", message: "Usage limit reached", status: 429 },
    attempt: 2,
    decision: { retry: true as const, delay: 5_000 },
  }
  await f.retry(paused)
  assert.deepEqual(paused.decision, { retry: false })

  f.setQuotaRetryResponse({ status: 200, body: { result: { decision: "retry", delayMs: 9_000 } } })
  const goLimit = {
    sessionID: "ses_retry",
    agent: "build",
    model: { providerID: "opencode-go", id: "big-pickle" },
    error: { type: "provider.go-limit", message: "OpenCode Go usage limit reached", retryAfterMs: 7_000 },
    attempt: 1,
    decision: { retry: false as const },
  }
  await f.retry(goLimit)
  assert.deepEqual(goLimit.decision, { retry: true, delay: 9_000 }, "limit types other than provider.quota reach the bridge")
  assert.equal((f.quotaRetries.at(-1) as { error: { retryAfterMs?: number } }).error.retryAfterMs, 7_000)

  f.setQuotaRetryResponse("lost")
  const lost = {
    sessionID: "ses_retry",
    agent: "build",
    model: { providerID: "google", id: "gemini-4-neon" },
    error: { type: "provider.quota", message: "Quota exhausted", status: 429 },
    attempt: 1,
    decision: { retry: true as const, delay: 4_000 },
  }
  await f.retry(lost)
  assert.deepEqual(lost.decision, { retry: true, delay: 4_000 }, "bridge failure preserves OpenCode retry policy")

  await f.cleanup()
  assert.equal(f.retryHookDisposed(), 1)
})
