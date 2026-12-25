/** Who can list, open and change StarGuard tasks over HTTP. */
import { Database } from "bun:sqlite"
import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test"
import Fastify from "fastify"
import { SignJWT } from "jose"
import { Kysely, SqliteDialect } from "kysely"
import { StarGuardJwtHandler } from "../../auth/starguard-jwt"

const sqlite = new Database(":memory:")
sqlite.run(`CREATE TABLE "TokiDAPPTask" (id TEXT, sessionId TEXT, userId TEXT, title TEXT, status TEXT, assignedToUserId TEXT,
  createdAt TEXT, updatedAt TEXT, completedAt TEXT)`)
const bind = (params: readonly unknown[]) => params.map((p) => (p instanceof Date ? p.toISOString() : p)) as any[]
const db = new Kysely<any>({
  dialect: new SqliteDialect({
    database: {
      close: () => {},
      prepare: (sql: string) => {
        const statement = sqlite.prepare(sql)
        return {
          reader: /^select/i.test(sql),
          all: (params: readonly unknown[]) => statement.all(...bind(params)),
          run: (params: readonly unknown[]) => statement.run(...bind(params)),
        }
      },
    } as any,
  }),
})
const real = await import("../../lib/db")
mock.module("../../lib/db", () => ({ ...real, getTokidappDb: () => db }))
const { registerTokidappDirectTasksRoutes } = await import("../routes/tokidapp-direct-tasks")

const SECRET = "tokidapp-direct-tasks-test-secret-1234567890"
const savedOwners = process.env.CODENOMAD_OWNER_EMAILS
process.env.CODENOMAD_OWNER_EMAILS = "owner@example.com"
const app = Fastify()
registerTokidappDirectTasksRoutes(app, new StarGuardJwtHandler(SECRET, {} as any))
afterAll(async () => {
  if (savedOwners === undefined) delete process.env.CODENOMAD_OWNER_EMAILS
  else process.env.CODENOMAD_OWNER_EMAILS = savedOwners
  await app.close()
})

async function as(user: string, method: "GET" | "PUT" | "POST", url: string, payload?: object) {
  const token = await new SignJWT({ userId: user, email: `${user}@example.com`, role: "USER" })
    .setProtectedHeader({ alg: "HS256" }).setExpirationTime("1h").sign(new TextEncoder().encode(SECRET))
  return app.inject({ method, url: `/api/tokidapp/tasks${url}`, payload, headers: { authorization: `Bearer ${token}` } })
}
const row = (id: string) => sqlite.query('SELECT * FROM "TokiDAPPTask" WHERE id = ?').get(id) as any

beforeEach(() => {
  sqlite.run('DELETE FROM "TokiDAPPTask"')
  const add = sqlite.prepare('INSERT INTO "TokiDAPPTask" (id, sessionId, userId, title, status, assignedToUserId, createdAt) VALUES (?, ?, ?, ?, ?, ?, ?)')
  add.run("mine", "s1", "guest", "mine", "PENDING", null, "3")
  add.run("given", "s2", "owner", "given", "ASSIGNED", "guest", "2")
  add.run("theirs", "s2", "other", "theirs", "PENDING", null, "1")
})

describe("tokidapp tasks over HTTP", () => {
  const ids = async (user: string, query = "") => (await as(user, "GET", query)).json().tasks.map((t: any) => t.id)

  test("guests list the tasks they created or were assigned; owners list all", async () => {
    expect(await ids("guest")).toEqual(["mine", "given"])
    expect(await ids("guest", "?sessionId=s2")).toEqual(["given"])
    expect(await ids("guest", "?status=PENDING")).toEqual(["mine"])
    expect(await ids("owner")).toEqual(["mine", "given", "theirs"])
  })

  test("someone else's task cannot be opened, changed or assigned by a guest", async () => {
    expect((await as("guest", "GET", "/theirs")).statusCode).toBe(404)
    expect((await as("guest", "PUT", "/theirs", { title: "x" })).statusCode).toBe(404)
    expect((await as("guest", "POST", "/theirs/assign", { assignedToUserId: "guest" })).statusCode).toBe(404)
    expect(row("theirs")).toMatchObject({ title: "theirs", assignedToUserId: null })
  })

  test("guests can use their own tasks, and owners everyone's", async () => {
    expect((await as("guest", "GET", "/given")).json().title).toBe("given")
    expect((await as("guest", "PUT", "/mine", { status: "COMPLETED" })).statusCode).toBe(200)
    expect(row("mine").status).toBe("COMPLETED")
    expect((await as("owner", "POST", "/theirs/assign", { assignedToUserId: "guest" })).statusCode).toBe(200)
    expect(row("theirs").assignedToUserId).toBe("guest")
  })
})
