import { afterEach, beforeEach, describe, expect, it } from "bun:test"
import { randomBytes, scryptSync } from "node:crypto"
import Fastify from "fastify"
import { AgentSessionDispatcher, AgentSessionRegistry, OpenCodeAgentAdapter, type AgentStartOptions, type OpenCodeAdapter } from "../src/lib/agent-session-dispatch.js"
import { registerAgentSessionRoutes } from "../src/server/routes/agent-sessions.js"

const salt = randomBytes(16)
const key = { id: "k1", label: "test", hashedKey: `scrypt$${salt.toString("base64url")}$${scryptSync("sk_agent_test", salt, 64).toString("base64url")}`, scopes: ["session:create", "session:read"], allowedAgents: ["product_manager"], revokedAt: null as Date | null }
const apps: ReturnType<typeof Fastify>[] = []

function build(adapter: OpenCodeAdapter = { async start() { return { sessionId: "oc-1", status: "done" as const, summary: "ok" } } }) {
  const app = Fastify()
  const events: unknown[] = []
  const lookup = async () => key.revokedAt ? [] : [key]
  const logger = { info(event: unknown) { events.push(event) }, warn(event: unknown) { events.push(event) } } as any
  const dispatcher = new AgentSessionDispatcher(adapter, undefined, logger)
  registerAgentSessionRoutes(app, { dispatcher, logger, lookup })
  apps.push(app)
  return { app, dispatcher, events }
}

afterEach(async () => { await Promise.all(apps.splice(0).map((app) => app.close())) })
beforeEach(() => {
  key.id = "k1"
  key.scopes = ["session:create", "session:read"]
  key.revokedAt = null
})

describe("agent session routes", () => {
  it("rejects missing and malformed credentials", async () => {
    const { app } = build()
    expect((await app.inject({ method: "POST", url: "/api/agent-sessions", payload: {} })).statusCode).toBe(401)
    expect((await app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Basic nope" }, payload: {} })).statusCode).toBe(401)
  })
  it("creates allowed sessions and rejects disallowed agents", async () => {
    const { app, events } = build()
    const allowed = await app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "product_manager", prompt: "brief", metadata: { threadId: "t1" } } })
    expect(allowed.statusCode).toBe(200)
    expect(allowed.json().status).toBe("queued")
    expect(events.at(-1)).toMatchObject({ outcome: "accepted", threadId: "t1" })
    const denied = await app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "developer", prompt: "brief" } })
    expect(denied.statusCode).toBe(403)
  })
  it("enforces scopes and revocation", async () => {
    const { app, events } = build()
    key.scopes = ["session:read"]
    expect((await app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "product_manager", prompt: "brief", metadata: { threadId: "scope-thread", requestedBy: "scope-requester" } } })).statusCode).toBe(403)
    expect(events.at(-1)).toMatchObject({ outcome: "insufficient_scope", threadId: "scope-thread", requestedBy: "scope-requester" })
    key.scopes = ["session:create", "session:read"]
    key.revokedAt = new Date()
    expect((await app.inject({ method: "GET", url: "/api/agent-sessions/nope", headers: { authorization: "Bearer sk_agent_test" } })).statusCode).toBe(401)
    key.revokedAt = null
  })
  it("polls queued, running, and done in order without waiting for adapter", async () => {
    let release!: () => void
    const pending = new Promise<void>((resolve) => { release = resolve })
    const { app, dispatcher } = build({ async start() { await pending; return { sessionId: "oc-1", status: "done" as const, summary: "finished" } } })
    const record = dispatcher.create("product_manager", "brief", {})
    expect(dispatcher.get(record.sessionId)?.status).toBe("queued")
    dispatcher.enqueue(record, "product_manager", "brief")
    await new Promise((resolve) => setImmediate(resolve))
    expect(dispatcher.get(record.sessionId)?.status).toBe("running")
    release()
    for (let i = 0; i < 20; i++) {
      if (dispatcher.get(record.sessionId)?.status === "done") return
      await new Promise((resolve) => setTimeout(resolve, 1))
    }
    throw new Error("session did not reach done")
  })

  it("returns queued promptly while the adapter remains blocked", async () => {
    const pending = new Promise<never>(() => {})
    const { app } = build({ async start() { return pending } })
    const started = performance.now()
    const response = await app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "product_manager", prompt: "brief" } })
    expect(performance.now() - started).toBeLessThan(100)
    expect(response.json().status).toBe("queued")
  })
  it("returns 404 for unknown sessions", async () => {
    const { app } = build()
    expect((await app.inject({ method: "GET", url: "/api/agent-sessions/unknown", headers: { authorization: "Bearer sk_agent_test" } })).statusCode).toBe(404)
  })
  it("exposes adapter errors without leaking prompt material", async () => {
    const failing = build({ async start() { throw new Error("provider unavailable") } })
    const created = await failing.app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "product_manager", prompt: "SECRET_PROMPT" } })
    expect(created.statusCode).toBe(200)
    await new Promise((resolve) => setTimeout(resolve, 1))
    const result = await failing.app.inject({ method: "GET", url: `/api/agent-sessions/${created.json().sessionId}`, headers: { authorization: "Bearer sk_agent_test" } })
    expect(result.json().status).toBe("error")
    expect(JSON.stringify(failing.events)).not.toContain("SECRET_PROMPT")
    expect(JSON.stringify(failing.events)).not.toContain("sk_agent_test")
  })

  it("audits rejected requests and does not accept a human cookie alone", async () => {
    const { app, events } = build()
    const response = await app.inject({ method: "POST", url: "/api/agent-sessions", headers: { cookie: "codenomad_session=human" }, payload: { metadata: { threadId: "unauth-thread", requestedBy: "unauth-requester", secret: "never-log" } } })
    expect(response.statusCode).toBe(401)
    expect(events).toHaveLength(1)
    expect(events.at(-1)).toMatchObject({ action: "create", outcome: "unauthorized", keyId: null, keyLabel: null, threadId: "unauth-thread", requestedBy: "unauth-requester" })
    expect(JSON.stringify(events)).not.toContain("never-log")
  })

  it("emits one audit event for body, allowlist, queue, and read outcomes", async () => {
    const malformed = build()
    await malformed.app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { metadata: { threadId: "body-thread", requestedBy: "body-requester" } } })
    expect(malformed.events).toHaveLength(1)
    expect(malformed.events[0]).toMatchObject({ outcome: "invalid_body", keyLabel: "test", threadId: "body-thread", requestedBy: "body-requester" })

    const disallowed = build()
    await disallowed.app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "developer", prompt: "brief", metadata: { threadId: "deny-thread", requestedBy: "deny-requester" } } })
    expect(disallowed.events).toHaveLength(1)
    expect(disallowed.events[0]).toMatchObject({ outcome: "agent_not_allowed", threadId: "deny-thread", requestedBy: "deny-requester" })

    const queueFailure = build()
    await queueFailure.app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "product_manager", prompt: "x".repeat(20_001) } })
    expect(queueFailure.events).toHaveLength(1)
    expect(queueFailure.events[0]).toMatchObject({ outcome: "queue_failure" })

    const found = build()
    const created = await found.app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "product_manager", prompt: "brief", metadata: { threadId: "thread-1", requestedBy: "requester-1" } } })
    await found.app.inject({ method: "GET", url: `/api/agent-sessions/${created.json().sessionId}`, headers: { authorization: "Bearer sk_agent_test" } })
    expect(found.events).toHaveLength(2)
    expect(found.events[1]).toMatchObject({ outcome: "found", keyLabel: "test", threadId: "thread-1", requestedBy: "requester-1" })
  })

  it("represents approval and terminal adapter states", async () => {
    const waiting = build({ async start() { return { sessionId: "oc-2", status: "waiting_for_approval" as const, summary: "approval" } } })
    const waitingResponse = await waiting.app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "product_manager", prompt: "brief" } })
    await new Promise((resolve) => setTimeout(resolve, 1))
    const waitingPoll = await waiting.app.inject({ method: "GET", url: `/api/agent-sessions/${waitingResponse.json().sessionId}`, headers: { authorization: "Bearer sk_agent_test" } })
    expect(waitingPoll.json().status).toBe("waiting_for_approval")
  })

  it("lets only the key that created a session read it", async () => {
    const { app } = build({ async start() { return { sessionId: "oc-1", status: "done" as const, summary: "private answer" } } })
    const headers = { authorization: "Bearer sk_agent_test" }
    const created = await app.inject({ method: "POST", url: "/api/agent-sessions", headers, payload: { agent: "product_manager", prompt: "brief" } })
    const url = `/api/agent-sessions/${created.json().sessionId}`
    await new Promise((resolve) => setTimeout(resolve, 1))
    expect((await app.inject({ method: "GET", url, headers })).json().summary).toBe("private answer")
    key.id = "k2"
    expect((await app.inject({ method: "GET", url, headers })).statusCode).toBe(404)
  })

  it("passes the requested project on and shows a wait for approval while it lasts", async () => {
    let options: AgentStartOptions | undefined
    let finish!: () => void
    const { app, dispatcher } = build({ async start(_agent, _prompt, given) {
      options = given
      await new Promise<void>((resolve) => { finish = resolve })
      return { sessionId: "oc-1", status: "done" as const, summary: "ok" }
    } })
    const created = await app.inject({ method: "POST", url: "/api/agent-sessions", headers: { authorization: "Bearer sk_agent_test" }, payload: { agent: "product_manager", prompt: "brief", workspace: "/projects/one" } })
    const id = created.json().sessionId
    await new Promise((resolve) => setTimeout(resolve, 1))
    expect(options?.workspace).toBe("/projects/one")
    options!.onProgress!("waiting_for_approval", "Waiting for permission in CodeNomad: bash")
    expect(dispatcher.get(id)).toMatchObject({ status: "waiting_for_approval", summary: "Waiting for permission in CodeNomad: bash" })
    options!.onProgress!("running", null)
    expect(dispatcher.get(id)).toMatchObject({ status: "running", summary: null })
    finish()
    await new Promise((resolve) => setTimeout(resolve, 1))
    expect(dispatcher.get(id)?.status).toBe("done")
  })

  /** A fake OpenCode 1.18: each status poll moves to the next step; finished sessions vanish from the status map. */
  function openCode(steps: { busy?: boolean; permission?: unknown[]; question?: unknown[]; messages?: unknown[] }[], workspaces = [{ id: "w1", status: "ready", port: 9999, path: "/projects/one" }]) {
    let step = -1
    const ports: string[] = []
    const fetchImpl = (async (input: string) => {
      const url = new URL(input)
      ports.push(url.port)
      const now = steps[Math.min(Math.max(step, 0), steps.length - 1)]!
      if (url.pathname === "/session") return Response.json({ id: "oc-real" })
      if (url.pathname.endsWith("/prompt_async")) return new Response(null, { status: 204 })
      if (url.pathname === "/session/status") {
        step += 1
        return Response.json(steps[Math.min(step, steps.length - 1)]!.busy ? { "oc-real": { type: "busy" } } : {})
      }
      if (url.pathname === "/permission") return Response.json(now.permission ?? [])
      if (url.pathname === "/question") return Response.json(now.question ?? [])
      if (url.pathname.endsWith("/message")) return Response.json(now.messages ?? [])
      if (url.pathname === "/session/oc-child") return Response.json({ id: "oc-child", parentID: "oc-real" })
      if (url.pathname === "/session/oc-other") return Response.json({ id: "oc-other" })
      return new Response(null, { status: 404 })
    }) as unknown as typeof fetch
    const manager = { list: () => workspaces, getInstanceAuthorizationHeader: () => undefined } as any
    const adapter = (timeoutMs?: number) => new OpenCodeAgentAdapter(manager, { fetchImpl, pollIntervalMs: 0, sleep: async () => {}, ...(timeoutMs === undefined ? {} : { timeoutMs }) })
    return { adapter, ports }
  }
  const user = { info: { role: "user" }, parts: [{ type: "text", text: "brief" }] }
  const answer = { info: { role: "assistant", finish: "stop", time: { completed: 2 } }, parts: [{ type: "reasoning", text: "hidden" }, { type: "text", text: "All done." }] }

  it("reports done with the agent's answer once OpenCode drops the finished session", async () => {
    const { adapter } = openCode([{ messages: [user] }, { busy: true }, { messages: [user, answer] }])
    expect(await adapter().start("product_manager", "brief")).toEqual({ sessionId: "oc-real", status: "done", summary: "All done." })
  })

  it("notices a run that finished between two polls", async () => {
    const { adapter } = openCode([{ messages: [user, answer] }])
    expect((await adapter().start("product_manager", "brief")).status).toBe("done")
  })

  it("does not take a step that ended in a tool call for the answer", async () => {
    const step = { info: { role: "assistant", finish: "tool-calls", time: { completed: 1 } }, parts: [{ type: "text", text: "Looking." }] }
    const { adapter } = openCode([{ busy: true }, { messages: [user, step] }, { busy: true }, { messages: [user, step, answer] }])
    expect((await adapter().start("product_manager", "brief")).summary).toBe("All done.")
  })

  it("reports waits of the session and of agents it started, and ignores other sessions", async () => {
    const seen: unknown[] = []
    const { adapter } = openCode([
      { busy: true, permission: [{ sessionID: "oc-other", permission: "edit" }] },
      { busy: true, permission: [{ sessionID: "oc-child", permission: "bash" }] },
      { busy: true },
      { busy: true, question: [{ sessionID: "oc-real" }] },
      { messages: [user, answer] },
    ])
    await adapter().start("product_manager", "brief", { onProgress: (status, summary) => { seen.push([status, summary]) } })
    expect(seen).toEqual([
      ["waiting_for_approval", "Waiting for permission in CodeNomad: bash"],
      ["running", null],
      ["waiting_for_approval", "Waiting for an answer to a question in CodeNomad"],
      ["running", null],
    ])
  })

  it("explains stopped runs, model errors and runs without an answer", async () => {
    const failed = (name: string) => ({ info: { role: "assistant", error: { name } }, parts: [] })
    for (const [message, text] of [[failed("MessageAbortedError"), "The run was stopped in CodeNomad"], [failed("APIError"), "The agent's model reported an error"], [user, "The run stopped without an answer"]] as const) {
      const { adapter } = openCode([{ busy: true }, { messages: [message] }])
      await expect(adapter().start("product_manager", "brief")).rejects.toThrow(text)
    }
  })

  it("runs in the requested project and never falls back to another one", async () => {
    const { adapter, ports } = openCode([{ messages: [user, answer] }], [
      { id: "w1", status: "ready", port: 9999, path: "/projects/one" },
      { id: "w2", status: "ready", port: 9998, path: "/projects/two" },
    ])
    await adapter().start("product_manager", "brief", { workspace: "/projects/two/" })
    expect(new Set(ports)).toEqual(new Set(["9998"]))
    const { dispatcher } = build(adapter())
    const record = dispatcher.create("product_manager", "brief", {})
    dispatcher.enqueue(record, "product_manager", "brief", "/projects/three")
    await new Promise((resolve) => setTimeout(resolve, 5))
    expect(dispatcher.get(record.sessionId)).toMatchObject({ status: "error", summary: "The requested project is not open in CodeNomad" })
    expect(ports).not.toContain("9999")
  })

  it("returns running rather than falsely claiming done on reconciliation timeout", async () => {
    const { adapter } = openCode([{ busy: true }])
    expect((await adapter(0).start("product_manager", "brief")).status).toBe("running")
  })
  it("bounds registry size and evicts terminal records", () => {
    let now = 0
    const registry = new AgentSessionRegistry(() => now)
    for (let i = 0; i < 105; i++) registry.create({ threadId: String(i) })
    expect(registry.size()).toBe(100)
    const old = registry.create({})
    registry.update(old.sessionId, "done")
    now += 60 * 60 * 1000 + 1
    expect(registry.get(old.sessionId)).toBeNull()
  })
})
