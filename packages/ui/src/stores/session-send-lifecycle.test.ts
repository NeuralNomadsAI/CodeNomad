import assert from "node:assert/strict"
import { describe, it } from "node:test"

import { sdkManager } from "../lib/sdk-manager.ts"
import type { Session } from "../types/session.ts"
import { addInstance, removeInstance } from "./instances.ts"
import { messageStoreBus } from "./message-v2/bus.ts"
import { isConversationModeEnabled, toggleConversationMode } from "./conversation-speech.ts"
import { sendMessage } from "./session-actions.ts"
import { HeldSendCancelled, cancelHeldSend, chooseHeldSendDelivery, heldSendDelivery } from "./held-sends.ts"
import { handleNativeSessionEvent, handleSessionError } from "./session-events.ts"
import { clearInstanceDeletedSessionAuthority, sessions, setSessions } from "./session-state.ts"
import { partHasRenderableText } from "../types/message.ts"

function setConversationModeEnabled(instanceId: string, enabled: boolean) {
  if (isConversationModeEnabled(instanceId) !== enabled) toggleConversationMode(instanceId)
}

function session(instanceId: string, id: string): Session {
  return {
    id,
    instanceId,
    parentId: null,
    title: id,
    agent: "build",
    model: { providerId: "provider", modelId: "model" },
    status: "idle",
    retry: null,
    idleSince: null,
    generationRecovery: null,
    runtimeStatusKnown: true,
    version: "1",
    projectID: "project",
    location: { directory: "/work" },
    cost: 0,
    tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
    time: { created: 1, updated: 1 },
  }
}

function setup(
  instanceId: string,
  sessionId: string,
  prompt: (input: any) => Promise<any>,
  entry = { put: async (_input: any) => undefined, remove: async (_input: any) => undefined },
  list = async () => ({ data: [] }),
) {
  const client = {
    session: {
      prompt,
      switchAgent: async () => undefined,
      switchModel: async () => undefined,
      instructions: { entry },
    },
    message: { list },
  } as any
  ;(sdkManager as any).clients.set(`${instanceId}:/workspaces/${instanceId}/instance`, client)
  addInstance({ id: instanceId, folder: "/work", port: 0, pid: 0, proxyPath: "", status: "ready", client })
  setSessions((prev) => new Map(prev).set(instanceId, new Map([[sessionId, session(instanceId, sessionId)]])))

  return () => {
    messageStoreBus.unregisterInstance(instanceId)
    setSessions((prev) => {
      const next = new Map(prev)
      next.delete(instanceId)
      return next
    })
    clearInstanceDeletedSessionAuthority(instanceId)
    removeInstance(instanceId, { authoritative: false })
    sdkManager.destroyClientsForInstance(instanceId)
    setConversationModeEnabled(instanceId, false)
  }
}

describe("optimistic send lifecycle", () => {
  it("renders the optimistic prompt before any native request resolves", async () => {
    const instanceId = "send-immediate"
    const sessionId = "session"
    let releaseInstruction!: () => void
    const instruction = new Promise<undefined>((resolve) => { releaseInstruction = () => resolve(undefined) })
    const cleanup = setup(
      instanceId,
      sessionId,
      async () => undefined,
      { put: async () => instruction, remove: async () => instruction },
    )

    try {
      const sending = sendMessage(instanceId, sessionId, "hello")
      const store = messageStoreBus.getOrCreate(instanceId)
      const [messageId] = store.getSessionMessageIds(sessionId)
      const record = messageId ? store.getMessage(messageId) : undefined
      const textPart = record?.partIds.map((id) => record.parts[id]?.data).find((part) => part?.type === "text")

      assert.equal(record?.status, "sending")
      assert.equal(textPart?.text, "hello")
      assert.equal(textPart ? partHasRenderableText(textPart) : false, true)

      releaseInstruction()
      await sending
    } finally {
      cleanup()
    }
  })

  it("writes the native session voice instruction before prompting", async () => {
    const instanceId = "send-voice-mode"
    const sessionId = "session"
    const calls: string[] = []
    const cleanup = setup(
      instanceId,
      sessionId,
      async () => { calls.push("prompt") },
      {
        put: async (input) => { calls.push(`put:${input.key}`) },
        remove: async () => { calls.push("remove") },
      },
    )

    try {
      setConversationModeEnabled(instanceId, true)
      await sendMessage(instanceId, sessionId, "hello")
      assert.deepEqual(calls, ["put:codenomad.voice-mode", "put:codenomad.session-placement", "prompt"])
    } finally {
      cleanup()
    }
  })

  for (const delivery of ["steer", "queue"] as const) {
    it(`reconciles an immediate typed echo when admitted as ${delivery}`, async () => {
      const instanceId = `send-pending-${delivery}`
      const sessionId = "session"
      let release!: () => void
      const instructions = new Promise<undefined>(resolve => { release = () => resolve(undefined) })
      const requests: { delivery: string; resume?: boolean }[] = []
      const cleanup = setup(instanceId, sessionId, async input => {
        requests.push(input)
        return { id: input.id }
      }, { put: async () => instructions, remove: async () => instructions })
      try {
        const store = messageStoreBus.getOrCreate(instanceId)
        let resolved = false
        const sending = sendMessage(instanceId, sessionId, "typed", [], {
          pendingDelivery: "steer",
          delivery: () => { resolved = true; return delivery },
        })
        const [projectedId] = store.getSessionMessageIds(sessionId)
        assert.equal(store.getMessage(projectedId)?.status, "sending")
        assert.equal(resolved, false)
        assert.equal(requests.length, 0)
        release()
        assert.equal(await sending, projectedId)
        assert.equal(requests.length, 1)
        assert.equal(requests[0]?.delivery, delivery)
        assert.equal(requests[0]?.resume, delivery === "queue" ? false : undefined)
        assert.deepEqual(store.getSessionMessageIds(sessionId), delivery === "queue" ? [] : [projectedId])
        assert.equal(store.getMessage(projectedId)?.status, delivery === "queue" ? undefined : "sent")
      } finally {
        release()
        cleanup()
      }
    })
  }

  it("cancels or queues a send while CodeNomad still holds it", async () => {
    const instanceId = "send-held"
    const sessionId = "session"
    let release!: () => void
    const instructions = new Promise<undefined>(resolve => { release = () => resolve(undefined) })
    const requests: { id: string; delivery?: string; resume?: boolean }[] = []
    const cleanup = setup(instanceId, sessionId, async input => {
      requests.push(input)
      return { id: input.id }
    }, { put: async () => instructions, remove: async () => instructions })
    try {
      const store = messageStoreBus.getOrCreate(instanceId)
      const first = sendMessage(instanceId, sessionId, "first")
      const second = sendMessage(instanceId, sessionId, "second")
      const [firstId, secondId] = store.getSessionMessageIds(sessionId)
      assert.equal(heldSendDelivery(instanceId, secondId), "steer")
      store.trimSessionMessages(sessionId, 1)
      assert.deepEqual(store.getSessionMessageIds(sessionId), [firstId, secondId], "held rows take no loaded row's place")

      // The second send waits behind the first: cancelling it settles at once.
      cancelHeldSend(instanceId, secondId)
      await assert.rejects(second, HeldSendCancelled)
      assert.equal(store.getMessage(secondId), undefined)

      // The end of an earlier turn does not fail a prompt that has not reached it.
      store.failPendingSends(sessionId)
      assert.equal(store.getMessage(firstId)?.status, "sending")

      // The first is held in its context writes: queueing it changes what OpenCode receives.
      chooseHeldSendDelivery(instanceId, firstId, "queue")
      release()
      await first
      assert.deepEqual(requests.map(({ id, delivery, resume }) => ({ id, delivery, resume })),
        [{ id: firstId, delivery: "queue", resume: false }])
      assert.equal(store.getMessage(firstId), undefined, "OpenCode's inbox item replaces the optimistic row")
      assert.equal(heldSendDelivery(instanceId, firstId), undefined)
    } finally {
      release()
      cleanup()
    }
  })

  it("keeps a cancelled send's in-flight context write ahead of the next send", async () => {
    const instanceId = "send-held-order"
    const sessionId = "session"
    let release!: () => void
    const instructions = new Promise<undefined>(resolve => { release = () => resolve(undefined) })
    const calls: string[] = []
    let blocked = true
    const write = async (name: string): Promise<undefined> => {
      calls.push(name)
      if (blocked) await instructions
      return undefined
    }
    const cleanup = setup(instanceId, sessionId, async input => {
      calls.push(`prompt:${input.text}`)
      return { id: input.id }
    }, { put: async input => write(`put:${input.key}`), remove: async input => write(`remove:${input.key}`) })
    try {
      const store = messageStoreBus.getOrCreate(instanceId)
      const first = sendMessage(instanceId, sessionId, "first")
      const [firstId] = store.getSessionMessageIds(sessionId)
      while (!calls.length) await new Promise<void>(resolve => setImmediate(resolve))
      // Cancelled while its first context write is in flight.
      cancelHeldSend(instanceId, firstId)
      await assert.rejects(first, HeldSendCancelled)
      const second = sendMessage(instanceId, sessionId, "second")
      await new Promise<void>(resolve => setImmediate(resolve))
      assert.equal(calls.length, 1, "the next send waits for the cancelled send's write")
      blocked = false
      release()
      await second
      assert.equal(calls.filter(call => call === "put:codenomad.session-placement").length, 1, "the cancelled send starts no further write")
      assert.deepEqual(calls.filter(call => call.startsWith("prompt:")), ["prompt:second"])
    } finally {
      release()
      cleanup()
    }
  })

  it("shows a held queued send and lets a steer chosen on its row win over admission", async () => {
    const instanceId = "send-held-choice"
    const sessionId = "session"
    let release!: () => void
    const instructions = new Promise<undefined>(resolve => { release = () => resolve(undefined) })
    const requests: { delivery?: string }[] = []
    const cleanup = setup(instanceId, sessionId, async input => {
      requests.push(input)
      return { id: input.id }
    }, { put: async () => instructions, remove: async () => instructions })
    try {
      const store = messageStoreBus.getOrCreate(instanceId)
      const sending = sendMessage(instanceId, sessionId, "queued", [], { pendingDelivery: "queue", delivery: () => "queue" })
      const [messageId] = store.getSessionMessageIds(sessionId)
      assert.equal(heldSendDelivery(instanceId, messageId), "queue")
      chooseHeldSendDelivery(instanceId, messageId, "steer")
      release()
      await sending
      assert.equal(requests[0]?.delivery, "steer")
      assert.equal(store.getMessage(messageId)?.status, "sent")
    } finally {
      release()
      cleanup()
    }
  })

  it("sends the message when voice instruction sync fails", async () => {
    const instanceId = "send-voice-failure"
    const sessionId = "session"
    const calls: string[] = []
    const cleanup = setup(
      instanceId,
      sessionId,
      async () => { calls.push("prompt"); return { id: "accepted", sessionID: sessionId } },
      {
        put: async (input) => { calls.push(`put:${input.key}`) },
        remove: async () => { throw new Error("Unexpected status 500") },
      },
    )

    try {
      setConversationModeEnabled(instanceId, false)
      await sendMessage(instanceId, sessionId, "hello")
      assert.deepEqual(calls, ["put:codenomad.session-placement", "prompt"])
    } finally {
      cleanup()
    }
  })

  it("marks the optimistic message sent when prompt accepts it", async () => {
    const instanceId = "send-accepted"
    const sessionId = "session"
    let request: any
    const cleanup = setup(instanceId, sessionId, async (input) => {
      request = input
      return { id: "pending", sessionID: sessionId }
    })

    try {
      await sendMessage(instanceId, sessionId, "hello")
      const store = messageStoreBus.getOrCreate(instanceId)
      assert.equal(typeof request.id, "string")
      assert.deepEqual(store.getSessionMessageIds(sessionId), ["pending"])
      assert.equal(store.getMessage(request.id), undefined)
      assert.equal(store.getMessage("pending")?.status, "sent")
      assert.equal(store.getMessage("pending")?.isEphemeral, false)
    } finally {
      cleanup()
    }
  })

  it("repairs placement context on an existing session without pinning its initial directory or replacing other entries", async () => {
    const instanceId = "send-placement-repair"
    const sessionId = "session"
    const entries = new Map<string, unknown>([["user.context", "keep me"], ["codenomad.session-placement", "outdated"]])
    let writes = 0
    let instruction: unknown
    const cleanup = setup(instanceId, sessionId, async () => {
      instruction = entries.get("codenomad.session-placement")
      assert.equal(typeof instruction, "string")
      assert.notEqual(instruction, "outdated")
      assert.equal(entries.get("user.context"), "keep me")
    }, {
      put: async (input) => {
        assert.equal(input.sessionID, sessionId)
        entries.set(input.key, input.value)
        if (input.key === "codenomad.session-placement") writes++
      },
      remove: async (input) => { entries.delete(input.key) },
    })

    try {
      await sendMessage(instanceId, sessionId, "work in another directory")
      const originalInstruction = instruction
      assert.deepEqual(sessions().get(instanceId)?.get(sessionId)?.location, { directory: "/work" })
      // A real move is reflected by native session reconciliation; the next send
      // must preserve that choice, rather than reattaching to the original folder.
      setSessions((prev) => new Map(prev).set(instanceId, new Map([
        [sessionId, { ...session(instanceId, sessionId), location: { directory: "/worktree" } }],
      ])))
      entries.delete("codenomad.session-placement")
      setConversationModeEnabled(instanceId, true)
      await sendMessage(instanceId, sessionId, "continue here")
      assert.equal(writes, 2)
      assert.equal(instruction, originalInstruction)
      assert.deepEqual(sessions().get(instanceId)?.get(sessionId)?.location, { directory: "/worktree" })
      assert.equal(entries.has("codenomad.voice-mode"), true)
    } finally {
      cleanup()
    }
  })

  it("marks a rejected prompt failed so authoritative hydration can remove it", async () => {
    const instanceId = "send-rejected"
    const sessionId = "session"
    let request: any
    const cleanup = setup(instanceId, sessionId, async (input) => {
      request = input
      throw new Error("rejected")
    })

    try {
      await assert.rejects(() => sendMessage(instanceId, sessionId, "hello"))
      const store = messageStoreBus.getOrCreate(instanceId)
      assert.equal(store.getMessage(request.id)?.status, "error")

      store.reconcileEmptyAuthoritativeSnapshot(sessionId)
      assert.equal(store.getMessage(request.id), undefined)
      assert.deepEqual(store.getSessionMessageIds(sessionId), [])
    } finally {
      cleanup()
    }
  })

  it("retires an accepted send after an asynchronous session error", async () => {
    const instanceId = "send-session-error"
    const sessionId = "session"
    const cleanup = setup(instanceId, sessionId, async () => {
      return { id: "pending", sessionID: sessionId }
    })

    try {
      await sendMessage(instanceId, sessionId, "hello")
      const store = messageStoreBus.getOrCreate(instanceId)
      handleSessionError(instanceId, {
        id: "failure",
        created: 1,
        type: "session.execution.failed",
        durable: { aggregateID: sessionId, seq: 1, version: 1 },
        data: { sessionID: sessionId, error: { type: "generation", message: "generation failed" } },
      } as any)
      assert.equal(store.getMessage("pending")?.status, "error")

      store.reconcileEmptyAuthoritativeSnapshot(sessionId)
      assert.equal(store.getMessage("pending"), undefined)
    } finally {
      cleanup()
    }
  })

  it("does not reload an accepted send on native success", async () => {
    const instanceId = "send-session-success"
    const sessionId = "session"
    let refreshCalls = 0
    const cleanup = setup(
      instanceId,
      sessionId,
      async () => ({ id: "pending", sessionID: sessionId }),
      undefined,
      async () => { refreshCalls += 1; return { data: [] } },
    )

    try {
      await sendMessage(instanceId, sessionId, "hello")
      const store = messageStoreBus.getOrCreate(instanceId)
      handleNativeSessionEvent(instanceId, {
        id: "success",
        created: 1,
        type: "session.execution.succeeded",
        durable: { aggregateID: sessionId, seq: 1, version: 1 },
        data: { sessionID: sessionId },
      } as any)

      assert.equal(store.getMessage("pending")?.status, "sent")
      await new Promise<void>((resolve) => setImmediate(resolve))
      assert.equal(refreshCalls, 0)
      assert.notEqual(store.getMessage("pending")?.status, "error")
    } finally {
      cleanup()
    }
  })

  it("marks accepted sends failed when native execution is interrupted", async () => {
    const instanceId = "send-session-interrupted"
    const sessionId = "session"
    const cleanup = setup(instanceId, sessionId, async () => {
      return { id: "pending", sessionID: sessionId }
    })

    try {
      await sendMessage(instanceId, sessionId, "hello")
      const store = messageStoreBus.getOrCreate(instanceId)
      handleNativeSessionEvent(instanceId, {
        id: "interrupted",
        created: 1,
        type: "session.execution.interrupted",
        durable: { aggregateID: sessionId, seq: 1, version: 1 },
        data: { sessionID: sessionId, reason: "cancelled" },
      } as any)

      assert.equal(store.getMessage("pending")?.status, "error")
    } finally {
      cleanup()
    }
  })
})
