import assert from "node:assert/strict"
import test from "node:test"
import { createDirectToolDefinition } from "./desktop-plugin"

test("codenomad.direct publishes with canonical sessionID and reads threads", async () => {
  const calls: Array<{ kind: string; sessionID: string; payload: unknown }> = []
  const tool = createDirectToolDefinition({
    publish: async (sessionID, command) => {
      calls.push({ kind: "publish", sessionID, payload: command })
      return { thread: { id: "dth_0123456789abcdef" }, message: { id: "dmsg_1" }, deduplicated: false }
    },
    read: async (sessionID, command) => {
      calls.push({ kind: "read", sessionID, payload: command })
      return { threads: [{ id: "dth_0123456789abcdef" }] }
    },
  })

  assert.equal(tool.name, "direct")
  assert.deepEqual(tool.options, { namespace: "codenomad", codemode: true })

  const signal = new AbortController().signal
  const pub = await tool.execute(
    {
      action: "publish",
      kind: "decision",
      title: "Plan ORI_010_020",
      label: "Orion",
      text: "Valider v3 ?",
      choices: [{ id: "ok", label: "Valider" }],
      sourceRef: { kind: "workflow_visa", id: "ORI_010_020", version: "v3" },
      clientMessageId: "pub-1",
    },
    { sessionID: "ses_1", signal },
  )
  assert.match(pub.content, /dth_0123456789abcdef/)
  assert.equal(calls[0].kind, "publish")
  assert.equal(calls[0].sessionID, "ses_1")

  const read = await tool.execute({ action: "read", threadId: "dth_0123456789abcdef" }, { sessionID: "ses_1", signal })
  assert.match(read.content, /dth_0123456789abcdef/)
  assert.equal(calls[1].kind, "read")
  assert.equal(calls[1].sessionID, "ses_1")
})

test("codenomad.direct rejects invalid inputs and reports unavailable backend cleanly", async () => {
  const tool = createDirectToolDefinition({
    publish: async () => { throw new Error("No owning CodeNomad backend is reachable for this session") },
    read: async () => { throw new Error("No owning CodeNomad backend is reachable for this session") },
  })
  const signal = new AbortController().signal

  await assert.rejects(
    tool.execute({ action: "publish", text: "" }, { sessionID: "ses_1", signal }),
    /Invalid direct message input/,
  )
  await assert.rejects(
    tool.execute({ action: "publish", text: "hi", threadId: "bad-id" }, { sessionID: "ses_1", signal }),
    /Invalid direct message input/,
  )
  await assert.rejects(
    tool.execute({ action: "publish", text: "hi" }, { sessionID: "ses_1", signal }),
    /Direct channel unavailable.*does not block session or Mission execution/,
  )
})
