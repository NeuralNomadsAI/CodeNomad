/** What the TokiDAPP chat socket answers to each kind of client message. */
import { EventEmitter } from "events"
import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import fs from "fs"
import os from "os"
import path from "path"

// Read at load by the modules under test: an empty workspace, so nothing touches the repository.
const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "tokidapp-socket-"))
process.env.CLI_WORKSPACE_ROOT = workspace
afterAll(() => fs.rmSync(workspace, { recursive: true, force: true }))

const engines = await import("../routes/tokidapp-voice-engines")
const startLocalVoiceSession = mock((..._args: any[]) => {})
mock.module("../routes/tokidapp-voice-engines", () => ({ ...engines, startLocalVoiceSession }))

const { attachTokidappSocket } = await import("../routes/tokidapp-socket")

class FakeSocket extends EventEmitter {
  readyState = 1
  sent: any[] = []
  send(msg: string) { this.sent.push(JSON.parse(msg)) }
  close() {}
}

let ws: FakeSocket

beforeEach(() => {
  startLocalVoiceSession.mockClear()
  ws = new FakeSocket()
  attachTokidappSocket(ws as any, "user-messages", true)
  ws.sent = []
})

afterEach(() => { ws.emit("close") })

/** Deliver messages in one tick, as when several arrive in the same packet, and collect the replies. */
async function exchange(...messages: Array<object | string>) {
  for (const m of messages) ws.emit("message", typeof m === "string" ? m : JSON.stringify(m), false)
  await new Promise((r) => setTimeout(r, 50))
  return ws.sent
}

describe("tokidapp socket messages", () => {
  test("ping, cancel, voice_reset and unknown or malformed input", async () => {
    const sent = await exchange({ type: "ping" }, { type: "cancel" }, { type: "voice_reset" }, { type: "nonsense" }, "{not json")
    expect(sent.map((m) => m.type)).toEqual(["pong", "message"])
  })

  test("session_bind rejects transport keys and accepts database ids", async () => {
    const sent = await exchange({ type: "session_bind", sessionId: "voice_x" }, { type: "session_bind", sessionId: " db1 " })
    expect(sent[0].type).toBe("error")
    expect(sent[1]).toEqual({ type: "session_bound", sessionId: "db1" })
  })

  test("a session bound in the same tick is used by voice_start", async () => {
    await exchange({ type: "session_bind", sessionId: "db1" }, { type: "voice_start", engine: "local", voice: "v" })
    expect(startLocalVoiceSession).toHaveBeenCalledTimes(1)
    expect(startLocalVoiceSession.mock.calls[0][1]).toBe("v")
    expect(startLocalVoiceSession.mock.calls[0][3]).toBe("db1")
  })

  test("nomadworks messages", async () => {
    const sent = await exchange({ type: "nomadworks_invoke", intent: "x" })
    expect(sent[0].content).toContain("session not bound")
    ws.sent = []
    const more = await exchange({ type: "nomadworks_status", taskId: "TASK-none" }, { type: "nomadworks_list" })
    expect(more).toContainEqual({ type: "error", content: "Task TASK-none not found" })
    expect(more).toContainEqual({ type: "nomadworks_list", tasks: [] })
  })

  test("nomadworks_invoke creates the task and reports it", async () => {
    const sent = await exchange({ type: "session_bind", sessionId: "db1" }, { type: "nomadworks_invoke", intent: "Do it" })
    const created = sent.find((m) => m.type === "nomadworks_task_status")
    expect(created.status).toBe("created")
    expect(created.taskId).toStartWith("TASK-")
  })

  test("interactive_response", async () => {
    const sent = await exchange({ type: "interactive_response" }, { type: "interactive_response", promptId: "p1" })
    expect(sent).toEqual([
      { type: "error", content: "interactive_response requires promptId" },
      { type: "interactive_response_ack", promptId: "p1", status: "not_found" },
    ])
  })

  test("clickflow_prompt and start_execution validate their input", async () => {
    const sent = await exchange(
      { type: "clickflow_prompt" },
      { type: "clickflow_prompt", promptType: "bogus", question: "?" },
      { type: "start_execution" },
    )
    expect(sent.map((m) => m.content).sort()).toEqual([
      "Unknown clickflow prompt type: bogus",
      "clickflow_prompt requires promptType and question",
      "executionId is required",
    ])
  })

  test("tool_invoke without a configured MCP server", async () => {
    const sent = await exchange({ type: "tool_invoke", tool: "search" })
    expect(sent.map((m) => [m.type, m.status])).toEqual([["tool_call", "running"], ["tool_result", "complete"]])
    expect(sent[1].id).toBe(sent[0].id)
    expect(sent[1].summary).toContain("no MCP proxy configured")
  })
})
