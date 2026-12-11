import { Show } from "solid-js"
import { render } from "solid-js/web"
import ToolCall from "../../../src/components/tool-call"
import { Markdown } from "../../../src/components/markdown"
import type { ToolCallPart } from "../../../src/components/tool-call/types"
import { ConfigProvider } from "../../../src/stores/preferences"
import { I18nProvider } from "../../../src/lib/i18n"
import { ThemeProvider } from "../../../src/lib/theme"
import { applyUiSettings } from "./ui-settings"
import { sdkManager } from "../../../src/lib/sdk-manager"
import { addInstance } from "../../../src/stores/instances"
import { setSessions, setActiveSession } from "../../../src/stores/session-state"
import { messageStoreBus } from "../../../src/stores/message-v2/bus"
import { sseManager } from "../../../src/lib/sse-manager"
import { loadMessages } from "../../../src/stores/session-api"
import "../../../src/index.css"

const instanceId = "image-instance", sessionId = "image-session", messageId = "image-message"
const model = { providerID: "fixture", id: "fixture" }
let time = 1, messages: any[] = []
const client: any = {
  session: { active: async () => ({}), inbox: { list: async () => ({ data: [] }) },
    get: async () => ({ id: sessionId, location: { directory: "/fixture" }, time: { created: 1, updated: time } }) },
  message: { list: async () => ({ data: messages, cursor: {} }) },
}
;(sdkManager as any).clients.set(`${instanceId}:/workspaces/${instanceId}/instance`, client)
sseManager.getStatuses = () => new Map([[instanceId, "connected"]])
addInstance({ id: instanceId, folder: "/fixture", port: 0, pid: 0, proxyPath: "", status: "ready", client })
setSessions(previous => new Map(previous).set(instanceId, new Map([[sessionId, {
  id: sessionId, instanceId, parentId: null, title: "Images", location: { directory: "/fixture" },
  status: "idle", agent: "build", model: { providerId: "fixture", modelId: "fixture" }, time: { created: 1, updated: 1 },
} as any]])))
setActiveSession(instanceId, sessionId)
const store = messageStoreBus.getOrCreate(instanceId)
const record = () => store.getMessage(messageId)?.parts.tool
const emit = (type: string, data: any) => (sseManager as any).handleEvent(instanceId, {
  id: `event-${++time}`, type, created: time, location: { directory: "/fixture" },
  data: { sessionID: sessionId, assistantMessageID: messageId, ...data },
})
function image(mime: string, color: string, name?: string) {
  const canvas = document.createElement("canvas")
  canvas.width = 800; canvas.height = 360
  const context = canvas.getContext("2d")!
  context.fillStyle = color; context.fillRect(0, 0, 800, 360)
  context.fillStyle = "#ffffff"; context.font = "32px sans-serif"
  context.fillText("MCP image result", 48, 180)
  return { type: "file", mime, name, uri: canvas.toDataURL(mime) }
}
const png = image("image/png", "#355e76", "generated.png")
const jpeg = image("image/jpeg", "#695342")
/** A large image a transcript page deferred: CodeNomad's session-media route serves it. */
const deferredUri = (digit = "a") => `/api/workspaces/${instanceId}/session-media/${sessionId}/${messageId}/0/0/${digit.repeat(64)}`
function content(kind: string) {
  if (kind === "only") return [png]
  if (kind === "deferred") return [{ ...png, uri: deferredUri() }]
  if (kind === "deferred-missing") return [{ ...png, uri: deferredUri("b") }]
  if (kind === "empty") return [{ type: "text", text: "Text-only result" }]
  // Native Code Mode result: compact JSON, then its logs block.
  if (kind === "json") return [{ type: "text", text: '{"answer":42,"items":["a","b"]}\n\nLogs:\nhello' }]
  if (kind === "broken") return [{ ...png, uri: "data:image/png;base64,broken" }]
  if (kind === "unsafe") return [{ ...png, uri: "javascript:window.unexpectedNavigation=true" }]
  return [{ type: "text", text: "Generated 2 images. Saved successfully." }, png, jpeg]
}
function completed(kind: string, name: string) {
  return { id: messageId, type: "assistant", agent: "build", model, time: { created: 1, completed: ++time },
    content: [{ id: "tool", type: "tool", name, time: { created: 1, completed: time },
      state: { status: "completed", input: { return_image: true }, content: content(kind) } }] }
}
/** An agent answer whose Markdown image names a local file, beside the read tool that holds its bytes. */
const answer = (text: string) => ({ id: "answer-message", type: "assistant", agent: "build", model, time: { created: 2, completed: ++time },
  content: [{ id: "answer", type: "text", text }] })
const readSheep = (uri = png.uri) => ({ ...completed("only", "read"), content: [{ id: "tool", type: "tool", name: "read", time: { created: 1, completed: time },
  state: { status: "completed", input: { filePath: "C:\\Users\\me\\Temp\\images\\sheep.png" },
    content: [{ ...png, uri, name: "C:\\Users\\me\\Temp\\images\\sheep.png" }] } }] })
const answerRecord = () => store.getMessage("answer-message")?.parts["answer-message-text-0"]
await applyUiSettings({ toolInputsVisibility: "hidden", toolOutputExpansion: "expanded",
  toolCallExpansionDefaults: { preset: "custom", thinking: "collapsed", tools: { other: "expanded", read: "expanded" } } })
render(() => <ConfigProvider><I18nProvider><ThemeProvider>
  <main style={{ width: "min(720px, 100%)", padding: "20px", "box-sizing": "border-box" }}>
    <Show when={record()}>{part => <ToolCall toolCall={part().data as ToolCallPart} partVersion={part().revision}
      messageId={messageId} instanceId={instanceId} sessionId={sessionId} />}</Show>
    <Show when={answerRecord()}>{part => <section class="fixture-answer">
      <Markdown part={part().data as any} instanceId={instanceId} sessionId={sessionId} />
    </section>}</Show>
  </main>
</ThemeProvider></I18nProvider></ConfigProvider>, document.getElementById("root")!)
;(window as any).fixture = {
  history: async (kind = "mixed", name = "forge-painter_txt2img") => {
    messages = [completed(kind, name)]
    await loadMessages(instanceId, sessionId, { force: true })
  },
  start: () => {
    emit("session.step.started", { agent: "build", model, started: 1 })
    emit("session.tool.input.started", { id: "tool", name: "forge-painter_txt2img" })
    emit("session.tool.called", { id: "tool", input: { return_image: true } })
  },
  finish: () => {
    messages = [completed("mixed", "forge-painter_txt2img")]
    emit("session.tool.success", { id: "tool", content: content("mixed"), executed: true })
  },
  reload: () => loadMessages(instanceId, sessionId, { force: true }),
  localImageAnswer: async (read: "none" | "valid" | "broken") => {
    messages = [...(read === "none" ? [] : [readSheep(read === "broken" ? "data:image/png;base64,broken" : png.uri)]), answer("Voici ton mouton !\n\n![Un petit mouton](C:/Users/me/Temp/images/sheep.png)\n\n![Absent](C:/Users/me/missing.png)")]
    await loadMessages(instanceId, sessionId, { force: true })
  },
  deferred: () => ({ path: deferredUri(), base64: png.uri.slice(png.uri.indexOf(",") + 1) }),
  /** A shell call the user interrupted, as OpenCode 2.3 settles it: output so far, then the notice. */
  interruptedShell: async () => {
    const notice = "[full output saved to /fixture/out.txt]\n\nCommand interrupted by the user (shell ID: sh_1)."
    messages = [{ ...completed("empty", "shell"), content: [{ id: "tool", type: "tool", name: "shell", time: { created: 1, completed: ++time },
      state: { status: "error", input: { command: "npm test" }, error: { message: `PARTIAL_LINE_1\nPARTIAL_LINE_2\n\n${notice}` },
        metadata: { interrupted: true, truncated: false, shellID: "sh_1", notice } } }] }]
    await loadMessages(instanceId, sessionId, { force: true })
  },
  execute: async (phase: string) => {
    const input = { code: "const results = await Promise.all([tools.paint({ prompt: 'sky' }), tools.fail({})]);\nreturn results" }
    const metadata = { toolCalls: [
      { tool: "paint", status: phase === "running" ? "running" : "completed", input: { prompt: "sky" } },
      { tool: "fail", status: phase === "running" ? "running" : "error", input: { test: true } },
    ], ...(phase === "running" ? {} : { error: true, truncated: true, outputPath: "/fixture/output.txt" }) }
    if (phase === "files-running" || phase === "files-append" || phase === "files-progress" || phase === "files-complete" || phase === "files-history") {
      const editInput = { code: "await tools.edit({ path: 'src/alpha.ts' });\nawait tools.write({ path: 'src/beta.ts' });" }
      const alphaPatchV1 = [
        "Index: src/alpha.ts",
        "===================================================================",
        "--- src/alpha.ts",
        "+++ src/alpha.ts",
        "@@ -1,1 +1,1 @@",
        "-const step = 1",
        "+const step = 2",
        "",
      ].join("\n")
      const alphaPatchV2 = alphaPatchV1.replace("+const step = 2", "+const step = 3")
      const betaPatch = [
        "Index: src/beta.ts",
        "===================================================================",
        "--- /dev/null",
        "+++ src/beta.ts",
        "@@ -0,0 +1,1 @@",
        "+export const created = true",
        "",
      ].join("\n")
      const headerOnlyPatch = [
        "Index: src/empty.ts",
        "===================================================================",
        "--- src/empty.ts",
        "+++ src/empty.ts",
        "",
      ].join("\n")
      const filesMetadata = phase === "files-running"
        ? {
            toolCalls: [{ tool: "edit", status: "running", input: { path: "src/alpha.ts" } }],
            files: [{ file: "src/alpha.ts", status: "modified", additions: 1, deletions: 1, patch: alphaPatchV1 }],
          }
        : phase === "files-append"
          ? {
              toolCalls: [
                { tool: "edit", status: "completed", input: { path: "src/alpha.ts" } },
                { tool: "write", status: "running", input: { path: "src/beta.ts" } },
              ],
              files: [
                { file: "src/alpha.ts", status: "modified", additions: 1, deletions: 1, patch: alphaPatchV1 },
                { file: "src/beta.ts", status: "added", additions: 1, deletions: 0, patch: betaPatch },
              ],
            }
          : {
              toolCalls: [
                { tool: "edit", status: "completed", input: { path: "src/alpha.ts" } },
                { tool: "write", status: phase === "files-progress" ? "running" : "completed", input: { path: "src/beta.ts" } },
              ],
              files: [
                { file: "src/alpha.ts", status: "modified", additions: 1, deletions: 1, patch: alphaPatchV2 },
                { file: "src/beta.ts", status: "added", additions: 1, deletions: 0, patch: betaPatch },
                { file: "src/gamma.ts", status: "deleted", additions: 0, deletions: 12 },
                { file: "src/empty.ts", status: "added", additions: 0, deletions: 0, patch: headerOnlyPatch },
                null,
                { file: "src/ignored.ts", status: "invalid", patch: alphaPatchV1 },
              ],
            }
      if (phase === "files-running") {
        emit("session.step.started", { agent: "build", model, started: 1 })
        emit("session.tool.input.started", { id: "tool", name: "execute" })
        emit("session.tool.called", { id: "tool", input: editInput })
        emit("session.tool.progress", { id: "tool", metadata: filesMetadata })
        return
      }
      if (phase === "files-append" || phase === "files-progress") {
        emit("session.tool.progress", { id: "tool", metadata: filesMetadata })
        return
      }
      const textContent = [{ type: "text", text: "Edited 4 files" }]
      messages = [{ ...completed("text", "execute"), content: [{ id: "tool", type: "tool", name: "execute",
        time: { created: 1, completed: time }, state: { status: "completed", input: editInput, metadata: filesMetadata, content: textContent } }] }]
      if (phase === "files-history") await loadMessages(instanceId, sessionId, { force: true })
      else emit("session.tool.success", { id: "tool", content: textContent, metadata: filesMetadata, executed: true })
      return
    }
    if (phase === "progress") {
      metadata.toolCalls.push({ tool: "third", status: "running", input: { test: true } })
      emit("session.tool.progress", { id: "tool", metadata })
      return
    }
    if (phase === "json") {
      messages = [{ ...completed("json", "execute"), content: [{ id: "tool", type: "tool", name: "execute",
        time: { created: 1, completed: time }, state: { status: "completed", input, metadata: { toolCalls: [] }, content: content("json") } }] }]
      await loadMessages(instanceId, sessionId, { force: true })
      return
    }
    if (phase === "running") {
      emit("session.step.started", { agent: "build", model, started: 1 })
      emit("session.tool.input.started", { id: "tool", name: "execute" })
      emit("session.tool.called", { id: "tool", input })
      emit("session.tool.progress", { id: "tool", metadata })
      return
    }
    messages = [{ ...completed("mixed", "execute"), content: [{ id: "tool", type: "tool", name: "execute",
      time: { created: 1, completed: time }, state: { status: "completed", input, metadata, content: content("mixed") } }] }]
    if (phase === "history") await loadMessages(instanceId, sessionId, { force: true })
    else emit("session.tool.success", { id: "tool", content: content("mixed"), metadata, executed: true })
  },
}
