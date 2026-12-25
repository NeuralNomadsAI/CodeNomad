/** What a Deepgram voice session remembers of its chat, saved to and read from a real database. */
import { EventEmitter } from "events"
import { afterAll, beforeEach, expect, mock, test } from "bun:test"
import { sqliteDb } from "../../../../server/__tests__/sqlite-db"

const { sqlite, db } = sqliteDb()
sqlite.run(`CREATE TABLE "TokiDAPPMessage" (id TEXT, sessionId TEXT, role TEXT, content TEXT, contentType TEXT, createdAt TEXT)`)
const real = await import("../../../../lib/db")
mock.module("../../../../lib/db", () => ({ ...real, getTokidappDb: () => db }))

class FakeWebSocket extends EventEmitter {
  static OPEN = 1
  readyState = 0
  addEventListener() {}
  send() {}
  close() {}
}
mock.module("ws", () => ({ default: FakeWebSocket, WebSocket: FakeWebSocket }))

process.env.DEEPGRAM_API_KEY = "test"
process.env.DEEPGRAM_ENABLED = "true"
const { createDeepgramSession, endDeepgramSession } = await import("../deepgram-realtime")

const realFetch = globalThis.fetch
let prompts: Array<Array<{ role: string; content: string }>> = []
let replies: object[] = []
globalThis.fetch = (async (_url: any, init?: any) => {
  const body = JSON.parse(init?.body ?? "{}")
  if (!body.messages) return new Response("{}")
  prompts.push(body.messages)
  return new Response(JSON.stringify({ choices: [{ message: replies.shift() ?? { content: "ok" } }] }))
}) as any
afterAll(() => { globalThis.fetch = realFetch })

beforeEach(() => {
  prompts = []
  replies = []
  sqlite.run('DELETE FROM "TokiDAPPMessage"')
})

const saved = () => sqlite.query('SELECT role, content FROM "TokiDAPPMessage" ORDER BY rowid').all() as Array<{ role: string; content: string }>
const add = (sessionId: string, role: string, content: string, at: number) =>
  sqlite.run('INSERT INTO "TokiDAPPMessage" (id, sessionId, role, content, createdAt) VALUES (?, ?, ?, ?, ?)', [`${at}`, sessionId, role, content, String(1000 + at)])

/** Type `text` into a new voice session on `chat`, wait for the reply and hang up. */
async function talk(chat: string | undefined, text: string) {
  const sessionId = "voice_user"
  let done = () => {}
  const finished = new Promise<void>((resolve) => { done = resolve })
  const session: any = await createDeepgramSession({
    sessionId, chatSessionId: chat, onAudioDelta: () => {}, onTextDelta: () => {}, onError: () => {}, onResponseDone: () => done(),
  })
  session.sendMessage(text)
  await finished
  endDeepgramSession(sessionId)
}

test("a new session continues the chat it belongs to, and no other", async () => {
  add("chat-1", "USER", "My name is Ada", 1)
  add("chat-1", "ASSISTANT", "Hello Ada", 2)
  add("chat-1", "TOOL_RESULT", "tool chatter", 3)
  add("chat-1", "user", "written in lower case", 4)
  add("chat-2", "USER", "someone else's", 5)
  add("voice_user", "USER", "not a chat", 6)

  await talk("chat-1", "What is my name?")
  const [system, ...rest] = prompts[0]
  expect(system.role).toBe("system")
  expect(rest.slice(0, 3).map((m) => `${m.role}: ${m.content}`)).toEqual(["user: My name is Ada", "assistant: Hello Ada", "user: written in lower case"])
  expect(rest.at(-1)).toMatchObject({ role: "user", content: "What is my name?" })
  expect(JSON.stringify(prompts[0])).not.toMatch(/tool chatter|someone else|not a chat/)

  await talk(undefined, "Hi")
  expect(JSON.stringify(prompts[1])).not.toContain("Ada")
})

test("replies are saved as the rest of the app reads them, also the one after a tool, and remembered", async () => {
  replies = [
    { content: "Let me check.", tool_calls: [{ id: "c1", type: "function", function: { name: "no_such_tool", arguments: "{}" } }] },
    { content: "All clean." },
  ]
  await talk("chat-1", "Check it")
  for (let i = 0; i < 100 && saved().length < 3; i++) await new Promise((r) => setTimeout(r, 5)) // saved in the background
  expect(saved().map((m) => m.role)).toEqual(["ASSISTANT", "TOOL_RESULT", "ASSISTANT"])
  expect(saved().at(-1)?.content).toBe("All clean.")

  prompts = []
  await talk("chat-1", "And?")
  expect(prompts[0]).toContainEqual({ role: "assistant", content: "All clean." })
})

test("a long chat keeps its latest messages without losing the instructions", async () => {
  for (let i = 0; i < 80; i++) add("chat-1", i % 2 ? "ASSISTANT" : "USER", `line ${i}`, i)
  await talk("chat-1", "Go on")
  expect(prompts[0]).toHaveLength(30)
  expect(prompts[0].filter((m) => m.role === "system")).toHaveLength(1)
  expect(prompts[0][0].role).toBe("system")
  expect(prompts[0].map((m) => m.content)).toContain("line 79")
  expect(prompts[0].at(-1)?.content).toBe("Go on")
})
