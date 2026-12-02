import { createSignal, Show } from "solid-js"
import { render } from "solid-js/web"
import SessionView from "../../../src/components/session/session-view"
import { ConfigProvider } from "../../../src/stores/preferences"
import { I18nProvider } from "../../../src/lib/i18n"
import { ThemeProvider } from "../../../src/lib/theme"
import { sdkManager } from "../../../src/lib/sdk-manager"
import { addInstance } from "../../../src/stores/instances"
import { sessions, setSessions, setActiveSession, setProviders } from "../../../src/stores/session-state"
import { messageStoreBus } from "../../../src/stores/message-v2/bus"
import { sseManager } from "../../../src/lib/sse-manager"
import { serverApi } from "../../../src/lib/api-client"
import { loadMessages } from "../../../src/stores/session-api"
import { applyUiSettings } from "./ui-settings"
import "../../../src/index.css"

// Real SessionView, prompt action and native SSE dispatcher; only HTTP is fake.
const instanceId = "browser-instance", sessionId = "browser-session"
const assistantId = "msg_assistant"
let time = Date.now(), calls = 0
let delayPrompt = false, admittedPrompt: any
let releasePrompt: (() => void) | undefined
let holdModelSwitch = false, releaseModelSwitch: (() => void) | undefined
const nativeMessages: any[] = []
/** Prompts parked in the native inbox, as an authoritative resync lists them. */
const nativeInbox: any[] = []
const model = { providerID: "fixture", id: "fixture" }
const emit = (type: string, data: any) => (sseManager as any).handleEvent(instanceId, {
  id: `evt_${++time}`, type, created: time, location: { directory: "/fixture" },
  data: { sessionID: sessionId, ...data },
})
const client: any = {
  session: {
    active: async () => ({}), inbox: { list: async () => nativeInbox.map(item => ({ ...item })) },
    form: { list: async () => [] },
    get: async () => ({ id: sessionId, title: "fixture", location: { directory: "/fixture" }, time: { created: 1, updated: 1 } }),
    instructions: { entry: { remove: async () => {}, put: async () => {} } },
    switchAgent: async (data: any) => emit("session.agent.selected", data),
    switchModel: async (data: any) => {
      if (holdModelSwitch) await new Promise<void>(resolve => { releaseModelSwitch = resolve })
      emit("session.model.selected", data)
    },
    message: async ({ messageID }: any) => ({ id: messageID, type: "model-switched", model, time: { created: time } }),
    prompt: async (input: any) => {
      if (delayPrompt) {
        admittedPrompt = input
        await new Promise<void>(resolve => { releasePrompt = resolve })
        return { id: input.id }
      }
      nativeMessages.push({ type: "user", text: input.text, id: input.id, time: { created: ++time } })
      emit("session.inbox.enqueued", { inboxID: input.id, item: { type: "user", payload: { text: input.text }, delivery: "steer" } })
      emit("session.inbox.delivered", { inboxID: input.id })
      return { id: input.id }
    },
  },
  model: { default: async () => ({ data: model }) },
  permission: { list: async () => [] },
  message: { list: async ({ cursor, limit = 200, order }: { cursor?: string; limit?: number; order?: "asc" | "desc" } = {}) => {
    calls++
    // The oldest window reads forward from the first record, like the native
    // ascending page, whose boundary cursor promises no older page.
    if (order === "asc" || cursor?.startsWith("asc:")) {
      const offset = Number(cursor?.slice(4) ?? 0)
      return { data: nativeMessages.slice(offset, offset + limit), cursor: {
        previous: "asc-boundary",
        ...(offset + limit < nativeMessages.length ? { next: `asc:${offset + limit}` } : {}),
      } }
    }
    const offset = Number(cursor ?? 0), messages = nativeMessages.slice().reverse()
    return { data: messages.slice(offset, offset + limit), cursor: offset + limit < messages.length ? { next: String(offset + limit) } : {} }
  } },
}
;(sdkManager as any).clients.set(`${instanceId}:/workspaces/${instanceId}/instance`, client)
addInstance({ id: instanceId, folder: "/fixture", port: 0, pid: 0, proxyPath: "", status: "ready", client })
setSessions(previous => new Map(previous).set(instanceId, new Map([[sessionId, {
  id: sessionId, instanceId, parentId: null, title: "New session", agent: "build",
  model: { providerId: "fixture", modelId: "fixture" }, status: "idle", retry: null, idleSince: null,
  generationRecovery: null, runtimeStatusKnown: true, version: "1", projectID: "fixture", location: { directory: "/fixture" },
  cost: 0, tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, time: { created: 1, updated: 1 },
}]])))
setProviders(prev => new Map(prev).set(instanceId, [{ id: "fixture", name: "Fixture", models: [{ id: "fixture", name: "Fixture", providerId: "fixture", limit: { context: 10000, output: 1000 }, cost: { input: 0, output: 0 } }] }]))
setActiveSession(instanceId, sessionId)
const [visible, setVisible] = createSignal(true)
const [active, setActive] = createSignal(true)
const store = messageStoreBus.getOrCreate(instanceId)

// The receipts cache cancels its own in-flight reads (a joining read aborts
// the one it replaces; the last subscriber releasing aborts its read). Tag
// each read's fetch and record whether its own AbortSignal fired, so tests
// can tell an owned cancellation from a foreign failure.
const receiptsOutcomes = new Map<string, Promise<boolean>>()
{
  const original = serverApi.fetchPermissionReceipts.bind(serverApi)
  let readSequence = 0
  serverApi.fetchPermissionReceipts = ((instanceId: string, sessionId: string, scope: { messageId: string } | { unanchored: true }, cursor?: string, signal?: AbortSignal) => {
    const id = String(++readSequence)
    const originalFetch = window.fetch
    window.fetch = ((input: RequestInfo | URL, init?: RequestInit) => {
      const headers = new Headers(init?.headers)
      headers.set("x-codenomad-fixture-receipts-read", id)
      return originalFetch.call(window, input, { ...init, headers })
    }) as typeof window.fetch
    try {
      const result = original(instanceId, sessionId, scope, cursor, signal)
      receiptsOutcomes.set(id, result.then(() => false, error =>
        signal?.aborted === true && error instanceof DOMException && error.name === "AbortError"))
      return result
    } finally {
      window.fetch = originalFetch
    }
  }) as typeof serverApi.fetchPermissionReceipts
}
;(window as any).fixtureReceiptsReadCancelled = async (id: string) => await receiptsOutcomes.get(id) ?? false
render(() => <ConfigProvider><I18nProvider><ThemeProvider>
  <Show when={visible()}><SessionView sessionId={sessionId} activeSessions={sessions().get(instanceId)!} instanceId={instanceId} instanceFolder="/fixture" escapeInDebounce={false} isActive={active()} /></Show>
</ThemeProvider></I18nProvider></ConfigProvider>, document.getElementById("root")!)
;(window as any).fixture = {
  delayPrompt: () => { delayPrompt = true },
  acceptPrompt: () => releasePrompt?.(),
  /** Holds sends in CodeNomad's context writes, before any prompt reaches OpenCode. */
  holdModelSwitch: () => { holdModelSwitch = true },
  releaseModelSwitch: () => { holdModelSwitch = false; releaseModelSwitch?.() },
  echoPrompt: () => {
    emit("session.inbox.enqueued", { inboxID: admittedPrompt.id, item: { type: "user", payload: { text: admittedPrompt.text }, delivery: "steer" } })
  },
  persistPrompt: () => {
    nativeMessages.push({ type: "user", text: admittedPrompt.text, id: admittedPrompt.id, time: { created: ++time } })
    emit("session.inbox.delivered", { inboxID: admittedPrompt.id })
  },
  reload: () => loadMessages(instanceId, sessionId, { force: true }),
  /** Parks a follow-up in the native inbox while a turn runs (follow-up behaviour "queue"). */
  queueFollowUp: (id: string, text: string) => {
    nativeInbox.push({ id, sessionID: sessionId, type: "user", payload: { text }, delivery: "queue", time: { created: ++time } })
    emit("session.inbox.enqueued", { inboxID: id, item: { type: "user", payload: { text }, delivery: "queue" } })
  },
  /** Another client sends to the idle session: the daemon parks the prompt in
   * the inbox (delivery steer) and the execution starts before admission, so
   * `session.inbox.delivered` lands only once the engine admits the prompt. */
  remoteEnqueue: (id: string, text: string) => {
    nativeInbox.push({ id, sessionID: sessionId, type: "user", payload: { text }, delivery: "steer", time: { created: ++time } })
    emit("session.inbox.enqueued", { inboxID: id, item: { type: "user", payload: { text }, delivery: "steer" } })
    emit("session.execution.started", {})
  },
  /** The engine admits the parked prompt: it leaves the inbox and its row persists. */
  remoteDeliver: (id: string) => {
    const [item] = nativeInbox.splice(nativeInbox.findIndex(entry => entry.id === id), 1)
    nativeMessages.push({ type: "user", text: item.payload.text, id, time: { created: ++time } })
    emit("session.inbox.delivered", { inboxID: id })
  },
  /** Streams a reply whose native row is stored from its first step, as the
   * daemon stores it: an authoritative read mid-stream still serves the row. */
  startStored: () => {
    nativeMessages.push({ id: assistantId, type: "assistant", agent: "build", model, time: { created: ++time }, content: [{ type: "text", text: "" }] })
    emit("session.step.started", { assistantMessageID: assistantId, agent: "build", model })
    emit("session.text.started", { assistantMessageID: assistantId })
  },
  /** Streams text into the stored reply row alongside the live delta. */
  deltaStored: (delta: string) => {
    const row = nativeMessages.find(message => message.id === assistantId)
    if (row) row.content[0].text += delta
    emit("session.text.delta", { assistantMessageID: assistantId, ordinal: 0, delta })
  },
  /** The engine starts the parked follow-up: its native row persists and it leaves the inbox. */
  deliverQueued: (id: string) => {
    const [item] = nativeInbox.splice(nativeInbox.findIndex(entry => entry.id === id), 1)
    nativeMessages.push({ type: "user", text: item.payload.text, id, time: { created: ++time } })
    emit("session.inbox.delivered", { inboxID: id })
  },
  /** A history rewrite (pruning) replaces the session's reducer and reloads the page. */
  prune: () => emit("rpc.codenomad.session-pruning.pruned", { messageID: assistantId, revision: "a".repeat(64) }),
  admitted: () => admittedPrompt?.id,
  seedHistory: async (count = 60) => {
    for (let i = 0; i < count; i++) {
      nativeMessages.push({ id: `msg_${String(i).padStart(4, "0")}`, type: "assistant", agent: "build", model,
        time: { created: i + 1, completed: i + 1 }, content: [{ type: "text", text: `History ${i}\n\n` + "A previously rendered response.\n\n".repeat(3 + i % 5) }] })
    }
    await loadMessages(instanceId, sessionId, { force: true })
  },
  startEmpty: () => emit("session.step.started", { assistantMessageID: assistantId, agent: "build", model }),
  start: () => {
    emit("session.step.started", { assistantMessageID: assistantId, agent: "build", model })
    emit("session.text.started", { assistantMessageID: assistantId })
  },
  /** Streams a reply after a completed `name` tool call in the same step. */
  startAfterTool: (name: string) => {
    emit("session.step.started", { assistantMessageID: assistantId, agent: "build", model })
    emit("session.tool.input.started", { assistantMessageID: assistantId, id: "tool-before-reply", name })
    emit("session.tool.called", { assistantMessageID: assistantId, id: "tool-before-reply", input: { filePath: "a.txt" } })
    emit("session.tool.success", { assistantMessageID: assistantId, id: "tool-before-reply", content: [{ type: "text", text: "read" }], metadata: {} })
    emit("session.text.started", { assistantMessageID: assistantId })
  },
  delta: (delta: string) => emit("session.text.delta", { assistantMessageID: assistantId, ordinal: 0, delta }),
  /** Starts a live step that streams model reasoning instead of reply text. */
  startReasoning: () => {
    emit("session.step.started", { assistantMessageID: assistantId, agent: "build", model })
    emit("session.reasoning.started", { assistantMessageID: assistantId })
  },
  reasoningDelta: (delta: string) => emit("session.reasoning.delta", { assistantMessageID: assistantId, delta }),
  endReasoning: (text: string) => emit("session.reasoning.ended", { assistantMessageID: assistantId, text }),
  /** Shows thinking rows (hidden by default) expanded, reactively after mount. */
  revealThinking: () => applyUiSettings({ showThinkingBlocks: true, thinkingBlocksExpansion: "expanded" }),
  appendTextPart: (text: string) => {
    emit("session.text.started", { assistantMessageID: assistantId })
    emit("session.text.delta", { assistantMessageID: assistantId, ordinal: 1, delta: text })
    emit("session.text.ended", { assistantMessageID: assistantId, ordinal: 1, text })
  },
  end: (text: string) => {
    nativeMessages.push({ id: assistantId, type: "assistant", agent: "build", model, time: { created: time, completed: time }, content: [{ type: "text", text }] })
    emit("session.text.ended", { assistantMessageID: assistantId, ordinal: 0, text })
  },
  dropAssistant: async () => {
    const index = nativeMessages.findIndex(message => message.id === assistantId)
    if (index >= 0) nativeMessages.splice(index, 1)
    await loadMessages(instanceId, sessionId, { force: true })
  },
  restoreAssistant: async (text: string) => {
    nativeMessages.push({ id: assistantId, type: "assistant", agent: "build", model, time: { created: time }, content: [{ type: "text", text }] })
    await loadMessages(instanceId, sessionId, { force: true })
  },
  setAssistantContent: (content: unknown[]) => {
    const row = nativeMessages.find(message => message.id === assistantId)
    if (row) row.content = content
    else nativeMessages.push({ id: assistantId, type: "assistant", agent: "build", model, time: { created: ++time, completed: time }, content })
    return loadMessages(instanceId, sessionId, { force: true })
  },
  switchAway: () => { setActiveSession(instanceId, "other"); setVisible(false) },
  return: () => { setActiveSession(instanceId, sessionId); setVisible(true) },
  // Keeps the SessionView mounted, as a project tab or session switch does.
  setActive,
  snapshot: () => ({ calls, ids: store.getSessionMessageIds(sessionId), window: store.getMessageWindow(sessionId), scroll: store.getScrollSnapshot(sessionId, "message-stream"), text: store.getMessage(assistantId)?.parts[`${assistantId}-text-0`]?.data.text,
    replyText: Object.values(store.getMessage(assistantId)?.parts ?? {}).flatMap(part => part.data.type === "text" ? [part.data.text] : []).join("") }),
}
