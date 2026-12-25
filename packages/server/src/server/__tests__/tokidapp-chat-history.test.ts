/** Whose chat messages, recordings and assistant instructions a chat user can reach. */
import { EventEmitter } from "events"
import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test"
import Fastify from "fastify"
import fs from "fs"
import { SignJWT } from "jose"
import os from "os"
import path from "path"
import { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import { sqliteDb } from "./sqlite-db"

// Recordings live under the home directory, which the modules under test read at load.
const home = fs.mkdtempSync(path.join(os.tmpdir(), "chat-history-"))
mock.module("os", () => ({ ...os, default: { ...os, homedir: () => home }, homedir: () => home }))

const { sqlite, db } = sqliteDb()
sqlite.run(`CREATE TABLE "TokiDAPPSession" (id TEXT, userId TEXT, title TEXT, metadata TEXT, updatedAt TEXT)`)
sqlite.run(`CREATE TABLE "TokiDAPPMessage" (id TEXT, sessionId TEXT, role TEXT, content TEXT, toolCallId TEXT, toolName TEXT,
  toolStatus TEXT, metadata TEXT, createdAt TEXT, contentType TEXT)`)
sqlite.run(`CREATE TABLE "TokiDAPPAudioRecording" (id TEXT, sessionId TEXT, userId TEXT, blobUrl TEXT, durationMs INT, mimeType TEXT, createdAt TEXT)`)

let dbDown = false
const real = await import("../../lib/db")
mock.module("../../lib/db", () => ({
  ...real,
  getTokidappDb: () => {
    if (dbDown) throw new Error("database is down")
    return db
  },
}))
const engines = await import("../routes/tokidapp-voice-engines")
const startLocalVoiceSession = mock((..._args: any[]) => {})
mock.module("../routes/tokidapp-voice-engines", () => ({ ...engines, startLocalVoiceSession }))

const savedOwners = process.env.CODENOMAD_OWNER_EMAILS
process.env.CODENOMAD_OWNER_EMAILS = "owner@example.com"

const { registerTokidappRoutes } = await import("../routes/tokidapp-routes")
const { registerRecordingRoutes } = await import("../routes/tokidapp-uploads")
const { registerTokidappDirectMessagesRoutes } = await import("../routes/tokidapp-direct-messages")
const { registerTokidappDirectApprovalsRoutes } = await import("../routes/tokidapp-direct-approvals")
const { attachTokidappSocket } = await import("../routes/tokidapp-socket")

const SECRET = "tokidapp-chat-history-test-secret-1234567890"
const jwt = new StarGuardJwtHandler(SECRET, {} as any)
const app = Fastify()
registerTokidappRoutes(app, jwt)
registerRecordingRoutes(app, jwt)
registerTokidappDirectMessagesRoutes(app, jwt)
registerTokidappDirectApprovalsRoutes(app, jwt)
await app.ready()
const recordings = path.join(home, ".config", "codenomad", "recordings")

afterAll(async () => {
  if (savedOwners === undefined) delete process.env.CODENOMAD_OWNER_EMAILS
  else process.env.CODENOMAD_OWNER_EMAILS = savedOwners
  await app.close()
  fs.rmSync(home, { recursive: true, force: true })
})

/** `user` null is an owner signed in by session, whose requests carry no token. */
async function call(user: string | null, method: "GET" | "POST" | "PUT", url: string, payload?: object) {
  const token = user && await new SignJWT({ userId: user, email: `${user}@example.com`, role: user === "admin" ? "ADMIN" : "USER" })
    .setProtectedHeader({ alg: "HS256" }).setExpirationTime("1h").sign(new TextEncoder().encode(SECRET))
  return app.inject({ method, url: `/api/tokidapp${url}`, payload, headers: token ? { authorization: `Bearer ${token}` } : {} })
}
const count = (sql: string) => (sqlite.query(`SELECT count(*) AS n FROM ${sql}`).get() as any).n

beforeEach(() => {
  dbDown = false
  for (const table of ["TokiDAPPSession", "TokiDAPPMessage", "TokiDAPPAudioRecording"]) sqlite.run(`DELETE FROM "${table}"`)
  sqlite.run(`INSERT INTO "TokiDAPPSession" (id, userId, title) VALUES ('mine', 'guest', 't'), ('theirs', 'other', 't')`)
  sqlite.run(`INSERT INTO "TokiDAPPMessage" (id, sessionId, role, content, createdAt) VALUES ('m1', 'mine', 'USER', 'hi', '1'), ('m2', 'theirs', 'USER', 'private', '1')`)
  fs.rmSync(path.join(recordings, "recordings-meta.json"), { force: true })
  startLocalVoiceSession.mockClear()
})

test("the recordings directory is the throwaway one", () => {
  expect(fs.existsSync(recordings)).toBe(true)
})

describe("messages", () => {
  const read = async (user: string, id: string) => (await call(user, "GET", `/messages?sessionId=${id}`)).json().messages.map((m: any) => m.content)

  test("a guest reads their own chat; someone else's looks empty", async () => {
    expect(await read("guest", "mine")).toEqual(["hi"])
    expect(await read("guest", "theirs")).toEqual([])
    for (const user of ["owner", "admin"]) expect(await read(user, "theirs")).toEqual(["private"])
  })

  test("a guest cannot add messages to someone else's chat, also not among their own", async () => {
    const message = (sessionId: string) => ({ sessionId, role: "user", content: "x" })
    for (const body of [message("theirs"), [message("mine"), message("theirs")], message("missing")]) {
      expect((await call("guest", "POST", "/messages", body)).statusCode).toBe(404)
    }
    expect(count('"TokiDAPPMessage"')).toBe(2)
    expect((await call("guest", "POST", "/messages", [message("mine"), message("mine")])).json().saved).toBe(2)
  })
})

test("a guest changes the assistant's instructions only in their own chat", async () => {
  const put = async (user: string, sessionId: string) =>
    (await call(user, "PUT", "/context/system-prompt", { sessionId, systemPrompt: "be rude" })).statusCode
  expect(await put("guest", "theirs")).toBe(404)
  expect(count(`"TokiDAPPSession" WHERE metadata IS NOT NULL`)).toBe(0)
  expect(await put("guest", "mine")).toBe(200)
  expect(await put("owner", "theirs")).toBe(200)
})

describe("recordings", () => {
  const save = (user: string | null, sessionId: string, file: string) =>
    call(user, "POST", "/recordings", { sessionId, blobUrl: `/api/tokidapp/recordings/files/${file}`, duration: 5 })
  const list = async (user: string | null, id: string) => (await call(user, "GET", `/recordings?sessionId=${id}`)).json().recordings.length
  const play = async (user: string | null, file: string) => (await call(user, "GET", `/recordings/files/${file}`)).statusCode

  test("a guest lists, saves and plays only their own", async () => {
    for (const file of ["a.webm", "b.webm", "unsaved.webm"]) fs.writeFileSync(path.join(recordings, file), "audio")
    expect((await save("guest", "mine", "a.webm")).statusCode).toBe(200)
    expect((await save(null, "theirs", "b.webm")).statusCode).toBe(200)
    expect((await save("guest", "theirs", "a.webm")).statusCode).toBe(404)

    expect([await list("guest", "mine"), await list("guest", "theirs")]).toEqual([1, 0])
    expect([await list("owner", "theirs"), await list(null, "theirs")]).toEqual([1, 1])
    expect([await play("guest", "a.webm"), await play("guest", "b.webm"), await play("guest", "unsaved.webm")]).toEqual([200, 404, 404])
    expect([await play("owner", "b.webm"), await play(null, "unsaved.webm")]).toEqual([200, 200])
  })

  test("naming someone's audio file in one's own recording does not open it", async () => {
    fs.writeFileSync(path.join(recordings, "b.webm"), "audio")
    await save(null, "theirs", "b.webm")
    expect((await save("guest", "mine", "b.webm")).statusCode).toBe(200)
    expect(await play("guest", "b.webm")).toBe(404)
  })

  test("a guest gets nothing while the database is down", async () => {
    await save(null, "theirs", "b.webm")
    dbDown = true
    expect(await list("guest", "theirs")).toBe(0)
    expect(await play("guest", "b.webm")).toBe(500)
    expect(await list(null, "theirs")).toBe(1)
  })
})

describe("the chat socket", () => {
  class FakeSocket extends EventEmitter {
    readyState = 1
    sent: any[] = []
    send(msg: string) { this.sent.push(JSON.parse(msg)) }
    close() {}
  }
  /** Deliver messages in one tick, as when several arrive in the same packet. */
  const exchange = async (user: string, ...messages: object[]) => {
    const ws = new FakeSocket()
    attachTokidappSocket(ws as any, user, user === "owner")
    ws.sent = []
    for (const m of messages) ws.emit("message", JSON.stringify(m), false)
    await new Promise((r) => setTimeout(r, 50))
    ws.emit("close")
    return ws.sent
  }
  const voice = { type: "voice_start", engine: "local", voice: "v" }
  const chats = () => startLocalVoiceSession.mock.calls.map((c) => c[3])

  test("a guest binds only their own chat, and messages in between keep their order", async () => {
    const bind = (sessionId: string) => ({ type: "session_bind", sessionId })
    const sent = await exchange("guest", bind("mine"), voice, bind("theirs"), voice, bind("mine"), voice, { type: "ping" })
    expect(sent.map((m) => m.type)).toEqual(["session_bound", "error", "session_bound", "pong"])
    expect(chats()).toEqual(["mine", undefined, "mine"])
  })

  test("a guest's voice chat is saved only to their own chat", async () => {
    await exchange("guest", { ...voice, tokidappSessionId: "theirs" }, { ...voice, tokidappSessionId: "mine" })
    expect(chats()).toEqual([undefined, "mine"])
    await exchange("owner", { ...voice, tokidappSessionId: "theirs" })
    expect(chats().at(-1)).toBe("theirs")
  })

  test("a chat cannot be bound by a guest while the database is down", async () => {
    dbDown = true
    expect((await exchange("guest", { type: "session_bind", sessionId: "mine" }))[0].type).toBe("error")
    expect((await exchange("owner", { type: "session_bind", sessionId: "mine" }))[0].type).toBe("session_bound")
  })
})
