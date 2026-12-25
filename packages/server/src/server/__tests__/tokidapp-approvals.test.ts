/** Who can see a workflow and answer its approvals, over HTTP and on the chat socket. */
import { EventEmitter } from "events"
import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test"
import Fastify from "fastify"
import { SignJWT } from "jose"
import { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import { sqliteDb } from "./sqlite-db"

const { sqlite, db } = sqliteDb()
sqlite.run(`CREATE TABLE "TokiDAPPSession" (id TEXT, userId TEXT)`)
sqlite.run(`CREATE TABLE "TokiDAPPOrchestratorSession" (id TEXT, sessionId TEXT, createdAt TEXT)`)
sqlite.run(`CREATE TABLE "TokiDAPPOrchestratorNode" (id TEXT, orchestratorId TEXT, toolOutput TEXT)`)
sqlite.run(`INSERT INTO "TokiDAPPOrchestratorNode" VALUES ('n1', 'o-owner', 'secret output'), ('n2', 'o-guest', 'guest output')`)
sqlite.run(`CREATE TABLE "TokiDAPPPublishment" (id TEXT, orchestratorId TEXT)`)
sqlite.run(`CREATE TABLE "CausalNodeRecord" (id TEXT, sessionId TEXT, orchestratorId TEXT, createdAt TEXT)`)
sqlite.run(`INSERT INTO "CausalNodeRecord" VALUES ('c1', 's-owner', 'o-owner', '1'), ('c2', 's-guest', 'o-guest', '1')`)
sqlite.run(`CREATE TABLE "CausalEdgeRecord" (sourceNodeId TEXT, targetNodeId TEXT)`)
sqlite.run(`CREATE TABLE "TokiDAPPApprovalRequest" (id TEXT, orchestratorId TEXT, status TEXT, assignedToUserId TEXT, decision TEXT,
  comment TEXT, decidedByUserId TEXT, decidedAt TEXT, updatedAt TEXT, createdAt TEXT)`)
sqlite.run(`CREATE TABLE "TokiDAPPEventLog" (id TEXT, orchestratorId TEXT, nodeId TEXT, eventType TEXT, severity TEXT, title TEXT,
  description TEXT, metadata TEXT, correlationId TEXT, source TEXT, createdAt TEXT)`)
sqlite.run(`INSERT INTO "TokiDAPPSession" VALUES ('s-guest', 'guest'), ('s-owner', 'owner')`)
sqlite.run(`INSERT INTO "TokiDAPPOrchestratorSession" VALUES ('o-guest', 's-guest', '1'), ('o-owner', 's-owner', '1'), ('o-lost', 's-missing', '1')`)

let dbDown = false
const real = await import("../../lib/db")
mock.module("../../lib/db", () => ({
  ...real,
  getTokidappDb: () => {
    if (dbDown) throw new Error("database is down")
    return db
  },
}))

const savedOwners = process.env.CODENOMAD_OWNER_EMAILS
process.env.CODENOMAD_OWNER_EMAILS = "owner@example.com"
const realFetch = globalThis.fetch
let submitted: string[] = []
globalThis.fetch = (async (url: any, init?: any) => {
  submitted.push(`${init?.method} ${new URL(String(url)).pathname}`)
  return new Response("{}")
}) as any

const { registerTokidappRoutes } = await import("../routes/tokidapp-routes")
const { registerTokidappDirectApprovalsRoutes } = await import("../routes/tokidapp-direct-approvals")
const { attachTokidappSocket } = await import("../routes/tokidapp-socket")

const SECRET = "tokidapp-approvals-test-secret-1234567890"
const jwt = new StarGuardJwtHandler(SECRET, {} as any)
const app = Fastify()
registerTokidappRoutes(app, jwt)
registerTokidappDirectApprovalsRoutes(app, jwt)
afterAll(async () => {
  globalThis.fetch = realFetch
  if (savedOwners === undefined) delete process.env.CODENOMAD_OWNER_EMAILS
  else process.env.CODENOMAD_OWNER_EMAILS = savedOwners
  await app.close()
})

const tokenFor = (user: string) => new SignJWT({ userId: user, email: `${user}@example.com`, role: "USER" })
  .setProtectedHeader({ alg: "HS256" }).setExpirationTime("1h").sign(new TextEncoder().encode(SECRET))

beforeEach(() => {
  dbDown = false
  submitted = []
  sqlite.run('DELETE FROM "TokiDAPPApprovalRequest"')
  const add = sqlite.prepare('INSERT INTO "TokiDAPPApprovalRequest" (id, orchestratorId, status, assignedToUserId) VALUES (?, ?, ?, ?)')
  add.run("own-workflow", "o-guest", "PENDING", null)
  add.run("asked-guest", "o-owner", "PENDING", "guest")
  add.run("owners", "o-owner", "PENDING", null)
  add.run("asked-other", "o-guest", "PENDING", "other")
  add.run("lost", "o-lost", "PENDING", null)
})

const allowed = ["own-workflow", "asked-guest"]
const refused = ["owners", "asked-other", "lost", "no-such-id"]

describe("approvals over HTTP", () => {
  const post = async (user: string | null, id: string, action = "approve", inQuery = false) => {
    const token = user ? await tokenFor(user) : ""
    return app.inject({
      method: "POST",
      url: `/api/tokidapp/approvals/${id}/${action}${inQuery ? `?token=${token}` : ""}`,
      payload: {},
      headers: user && !inQuery ? { authorization: `Bearer ${token}` } : {},
    })
  }

  test("a guest answers only approvals meant for them", async () => {
    for (const action of ["approve", "reject"]) {
      for (const id of refused) {
        expect((await post("guest", id, action)).statusCode).toBe(403)
        expect((await post("guest", id, action, true)).statusCode).toBe(403)
      }
      expect(submitted).toEqual([])
      for (const id of allowed) expect((await post("guest", id, action)).statusCode).toBe(200)
      expect(submitted).toEqual(allowed.map((id) => `PUT /api/tokidapp/approvals/${id}`))
      submitted = []
    }
  })

  test("an owner's token or session answers any", async () => {
    for (const user of ["owner", null]) for (const id of ["owners", "asked-other"]) expect((await post(user, id)).statusCode).toBe(200)
  })

  test("nothing is approved for a guest while the database is down", async () => {
    dbDown = true
    expect((await post("guest", "own-workflow")).statusCode).toBe(500)
    expect(submitted).toEqual([])
  })

  test("the direct route follows the same rule", async () => {
    const put = async (user: string, id: string) => (await app.inject({
      method: "PUT", url: `/api/tokidapp/approvals/${id}`, payload: { status: "APPROVED" }, headers: { authorization: `Bearer ${await tokenFor(user)}` },
    })).statusCode
    const status = (id: string) => (sqlite.query('SELECT status FROM "TokiDAPPApprovalRequest" WHERE id = ?').get(id) as any).status
    expect(await put("guest", "owners")).toBe(403)
    expect(status("owners")).toBe("PENDING")
    expect(await put("guest", "own-workflow")).toBe(200)
    expect(await put("owner", "owners")).toBe(200)
    expect(status("owners")).toBe("APPROVED")
  })
})

describe("viewing workflows over HTTP", () => {
  const get = async (user: string | null, url: string) => app.inject({
    method: "GET", url: `/api/tokidapp${url}`, headers: user ? { authorization: `Bearer ${await tokenFor(user)}` } : {},
  })

  test("a guest opens only their own workflow; an owner's token or session any", async () => {
    for (const id of ["o-owner", "o-lost", "no-such-id"]) {
      const res = await get("guest", `/orchestrator/${id}`)
      expect([res.statusCode, res.json()]).toEqual([404, { error: "Not found" }])
    }
    expect((await get("guest", "/orchestrator/o-guest")).json().nodes[0].toolOutput).toBe("guest output")
    for (const user of ["owner", null]) {
      expect((await get(user, "/orchestrator/o-owner")).json().nodes[0].toolOutput).toBe("secret output")
      expect((await get(user, "/orchestrator/o-guest")).statusCode).toBe(200)
    }
  })

  test("approvals are listed and opened by the person asked and the workflow's user", async () => {
    const ids = async (user: string | null, workflow: string) =>
      (await get(user, `/approvals?orchestratorId=${workflow}`)).json().map((a: any) => a.id).sort()
    expect(await ids("guest", "o-owner")).toEqual(["asked-guest"])
    expect(await ids("guest", "o-guest")).toEqual(["asked-other", "own-workflow"])
    expect(await ids("stranger", "o-owner")).toEqual([])
    expect(await ids(null, "o-owner")).toEqual(["asked-guest", "owners"])

    const status = async (user: string, id: string) => (await get(user, `/approvals/${id}`)).statusCode
    for (const id of ["asked-guest", "own-workflow", "asked-other"]) expect(await status("guest", id)).toBe(200)
    for (const id of ["owners", "lost", "no-such-id"]) expect(await status("guest", id)).toBe(404)
    expect(await status("owner", "asked-other")).toBe(200)
  })

  test("the causal graph needs every named session and workflow to be the guest's", async () => {
    const nodes = async (user: string, query: string) => (await get(user, `/causal-graph?${query}`)).json().nodes.map((n: any) => n.id)
    for (const query of ["sessionId=s-owner", "orchestratorId=o-owner", "sessionId=s-guest&orchestratorId=o-owner"]) {
      expect(await nodes("guest", query)).toEqual([])
    }
    expect(await nodes("guest", "sessionId=s-guest")).toEqual(["c2"])
    expect(await nodes("guest", "orchestratorId=o-guest")).toEqual(["c2"])
    expect(await nodes("owner", "orchestratorId=o-guest")).toEqual(["c2"])
  })
})

describe("workflows on the chat socket", () => {
  class FakeSocket extends EventEmitter {
    readyState = 1
    sent: any[] = []
    send(msg: string) { this.sent.push(JSON.parse(msg)) }
    close() {}
  }

  test("dag_query on someone else's session tells a guest nothing", async () => {
    const query = async (user: string, session: string) => {
      const ws = new FakeSocket()
      attachTokidappSocket(ws as any, user, user === "owner")
      ws.emit("message", JSON.stringify({ type: "session_bind", sessionId: session }), false)
      ws.sent = []
      ws.emit("message", JSON.stringify({ type: "dag_query" }), false)
      await new Promise((r) => setTimeout(r, 50))
      ws.emit("close")
      return ws.sent.filter((m) => m.type === "orchestrator_state").map((m) => m.id)
    }
    expect(await query("guest", "s-owner")).toEqual([])
    expect(await query("guest", "s-guest")).toEqual(["o-guest"])
    expect(await query("owner", "s-guest")).toEqual(["o-guest"])
  })

  const answer = async (user: string, id: string) => {
    const ws = new FakeSocket()
    attachTokidappSocket(ws as any, user, user === "owner")
    ws.sent = []
    ws.emit("message", JSON.stringify({ type: "approval_decision", approvalId: id, decision: "approve" }), false)
    for (let i = 0; i < 100 && ws.sent.length === 0; i++) await new Promise((r) => setTimeout(r, 5))
    ws.emit("close")
    return ws.sent[0]
  }

  test("a guest answers only approvals meant for them; an owner any", async () => {
    for (const id of refused) expect((await answer("guest", id)).content).toContain("Only the person asked")
    dbDown = true
    expect((await answer("guest", "own-workflow")).content).toContain("Only the person asked")
    dbDown = false
    expect(submitted).toEqual([])
    for (const id of allowed) expect(await answer("guest", id)).toMatchObject({ type: "approval_update", status: "APPROVED" })
    expect(await answer("owner", "owners")).toMatchObject({ type: "approval_update", status: "APPROVED" })
    expect(submitted).toHaveLength(3)
  })
})
