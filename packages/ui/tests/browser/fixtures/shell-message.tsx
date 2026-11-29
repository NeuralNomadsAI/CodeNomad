import { render } from "solid-js/web"
import MessageSection from "../../../src/components/message-section"
import { transcriptPresetPatch } from "../../../src/components/transcript-visibility"
import { ConfigProvider } from "../../../src/stores/preferences"
import { I18nProvider } from "../../../src/lib/i18n"
import { ThemeProvider } from "../../../src/lib/theme"
import { applyUiSettings } from "./ui-settings"
import { sdkManager } from "../../../src/lib/sdk-manager"
import { addInstance } from "../../../src/stores/instances"
import { setSessions, setActiveSession } from "../../../src/stores/session-state"
import { sseManager } from "../../../src/lib/sse-manager"
import { loadMessages } from "../../../src/stores/session-api"
import "../../../src/index.css"

const scenario = new URLSearchParams(location.search).get("scenario")

// Native session messages, exactly as the OpenCode V2 message API returns them.
// Shell mode runs the command through session.shell; the daemon stores the
// result as a `type: "shell"` message.
const created = Date.UTC(2026, 10, 29, 5, 22)
const messages = [
  {
    id: "shell-running", type: "shell", shellID: "shl_running",
    command: "sleep 30", status: "running",
    time: { created: created + 6000 },
  },
  {
    id: "shell-success", type: "shell", shellID: "shl_success",
    command: "echo SHELL_MODE_FIXTURE_OK", status: "exited", exit: 0,
    output: { output: "SHELL_MODE_FIXTURE_OK\n", cursor: 22, size: 22, truncated: false },
    time: { created: created + 4000, completed: created + 4200 },
  },
  {
    id: "shell-failed", type: "shell", shellID: "shl_failed",
    command: "grep missing-word /fixture/notes.txt", status: "exited", exit: 2,
    output: { output: "grep: /fixture/notes.txt: No such file or directory\n", cursor: 50, size: 50, truncated: false },
    time: { created: created + 2000, completed: created + 2400 },
  },
  {
    id: "assistant-answer", type: "assistant", agent: "build", model: { providerID: "fixture", id: "fixture" },
    time: { created: created + 1000, completed: created + 5000 },
    // An agent shell tool call, to contrast with the user-run shell messages
    // when the agent tool visibility is hidden.
    content: [
      { type: "text", text: "The workspace is clean." },
      {
        id: "agent-shell-tool", type: "tool", name: "bash", time: { created: created + 2000, completed: created + 2600 },
        state: { status: "completed", input: { command: "git status --short", description: "check the working tree" }, metadata: {},
          content: [{ type: "text", text: "nothing to commit, working tree clean" }] },
      },
    ],
  },
  { id: "user-prompt", type: "user", time: { created }, text: "Check the workspace." },
]
const client: any = {
  session: { active: async () => ({}), inbox: { list: async () => ({ data: [] }) },
    get: async () => ({ id: "shell-message-session", location: { directory: "/fixture" }, time: { created, updated: created + 5000 } }) },
  message: { list: async () => ({ data: messages, cursor: {} }) },
}
const instanceId = "shell-message-instance", sessionId = "shell-message-session"
;(sdkManager as any).clients.set(`${instanceId}:/workspaces/${instanceId}/instance`, client)
sseManager.getStatuses = () => new Map([[instanceId, "connected"]])
addInstance({ id: instanceId, folder: "/fixture", port: 0, pid: 0, proxyPath: "", status: "ready", client })
setSessions(previous => new Map(previous).set(instanceId, new Map([[sessionId, {
  id: sessionId, instanceId, parentId: null, title: "Shell message rendering", location: { directory: "/fixture" },
  status: "idle", agent: "build", model: { providerId: "fixture", modelId: "fixture" }, time: { created, updated: created + 5000 },
} as any]])))
setActiveSession(instanceId, sessionId)
await applyUiSettings(scenario === "hidden-tools"
  ? transcriptPresetPatch("nothing")
  : { toolCallExpansionDefaults: { preset: "custom", thinking: "collapsed", tools: { bash: "expanded", other: "expanded" } } })
await loadMessages(instanceId, sessionId, { force: true })
render(() => <ConfigProvider><I18nProvider><ThemeProvider>
  <main style={{ display: "flex", height: "600px", width: "1000px" }}>
    <MessageSection instanceId={instanceId} sessionId={sessionId} isActive={true} />
  </main>
</ThemeProvider></I18nProvider></ConfigProvider>, document.getElementById("root")!)
;(window as any).fixture = { sessionId, requests: [sessionId] }
