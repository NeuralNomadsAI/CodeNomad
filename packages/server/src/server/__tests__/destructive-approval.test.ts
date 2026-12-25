/** Deploys, shell input and MCP tokens reached through the TokiDAPP socket. */
import { EventEmitter } from "events"
import { execFileSync } from "child_process"
import { afterAll, afterEach, beforeEach, describe, expect, test } from "bun:test"
import fs from "fs"
import os from "os"
import path from "path"

// Read at load by the modules under test. The workspace is a throwaway repository with a local remote.
const root = fs.mkdtempSync(path.join(os.tmpdir(), "destructive-"))
const workspace = path.join(root, "work")
const bin = path.join(root, "bin")
const marker = path.join(root, "pwned")
const deployed = path.join(root, "deployed")
const git = (...args: string[]) => execFileSync("git", args, { cwd: workspace, encoding: "utf-8", stdio: "pipe" }).trim()

fs.mkdirSync(workspace)
fs.mkdirSync(bin)
fs.writeFileSync(path.join(bin, "vercel"), `#!/bin/sh\ntouch "${deployed}"\necho https://x.vercel.app\n`, { mode: 0o755 })
execFileSync("git", ["init", "-q", "--bare", path.join(root, "remote.git")])
git("init", "-q", "-b", "main")
for (const [k, v] of [["user.name", "t"], ["user.email", "t@example.com"], ["commit.gpgsign", "false"]]) git("config", k, v)
git("remote", "add", "origin", path.join(root, "remote.git"))
git("commit", "-q", "--allow-empty", "-m", "first")

const saved = { ...process.env }
process.env.CLI_WORKSPACE_ROOT = workspace
process.env.PATH = `${bin}:${process.env.PATH}`
process.env.HYPERAGENT_MCP_TOKEN = "secret-token"
delete process.env.VOICE_ALLOW_DESTRUCTIVE

const realFetch = globalThis.fetch
let calls: Array<{ url: string; auth?: string }> = []
globalThis.fetch = (async (url: any, init?: any) => {
  calls.push({ url: String(url), auth: init?.headers?.Authorization })
  return new Response("{}")
}) as any

const { attachTokidappSocket } = await import("../routes/tokidapp-socket")
const { routeMessage } = await import("../routes/tokidapp-router")
const { registerTokidappRoutes } = await import("../routes/tokidapp-routes")
const { gitBranchAction, gitCommitPush, runA11yAudit } = await import("../../plugins/tokidapp/concierge/codebase-tools")
const { executeTool } = await import("../../plugins/tokidapp/concierge/openai-realtime-exec")
const { executeTool: executeDeepgramTool } = await import("../../plugins/tokidapp/concierge/deepgram-realtime-exec")
const { runOrnithTool } = await import("../../plugins/tokidapp/concierge/ornith-realtime-exec")
const { executeDAG } = await import("../../plugins/tokidapp/orchestrator/dag-engine")
const { buildLifecycleDAG } = await import("../../plugins/tokidapp/orchestrator/dag-engine-lifecycle")
const { handleHandover } = await import("../../plugins/tokidapp/concierge/deepgram-realtime-handover")
const { default: Fastify } = await import("fastify")

afterAll(() => {
  globalThis.fetch = realFetch
  for (const k of ["CLI_WORKSPACE_ROOT", "PATH", "HYPERAGENT_MCP_TOKEN", "VOICE_ALLOW_DESTRUCTIVE"]) {
    if (saved[k] === undefined) delete process.env[k]
    else process.env[k] = saved[k]
  }
  fs.rmSync(root, { recursive: true, force: true })
})

class FakeSocket extends EventEmitter {
  readyState = 1
  sent: any[] = []
  send(msg: string) { this.sent.push(JSON.parse(msg)) }
  close() {}
  receive(msg: object) { this.emit("message", JSON.stringify(msg), false) }
}

async function until<T>(find: () => T | undefined | false): Promise<T> {
  for (let i = 0; i < 200; i++) {
    const found = find()
    if (found) return found
    await new Promise((r) => setTimeout(r, 10))
  }
  throw new Error("timed out")
}

const route = (isOwner: boolean) => (text: string, send: (m: string) => void) =>
  routeMessage(text, send, undefined, undefined, undefined, null, undefined, undefined, isOwner)
const asOwner = route(true)

let ws: FakeSocket
beforeEach(() => {
  calls = []
  fs.rmSync(marker, { force: true })
  fs.rmSync(deployed, { force: true })
  fs.writeFileSync(path.join(workspace, "change.txt"), String(Math.random()))
  ws = new FakeSocket()
  attachTokidappSocket(ws as any, "user-destructive", true)
})
afterEach(() => { ws.emit("close") })

const injection = `x $(touch ${marker}) \`touch ${marker}\` "; touch ${marker}; "`

describe("deploy approval", () => {
  const answer = async (choice: string) => {
    const prompt = await until(() => ws.sent.find((m) => m.type === "interactive_prompt"))
    ws.receive({ type: "interactive_response", promptId: prompt.promptId, response: { choice } })
  }

  test("a deploy message does nothing until approved, and nothing when declined", async () => {
    const head = git("rev-parse", "HEAD")
    ws.receive({ type: "deploy", commitMsg: "ship" })
    await answer("no")
    await until(() => ws.sent.find((m) => m.type === "deploy_status" && m.status === "cancelled"))
    expect(git("rev-parse", "HEAD")).toBe(head)
    expect(fs.existsSync(deployed)).toBe(false)
  })

  test("an approved deploy commits, pushes and deploys, with the message kept literally", async () => {
    ws.receive({ type: "deploy", commitMsg: injection })
    await answer("yes")
    await until(() => ws.sent.find((m) => m.type === "deploy_status" && m.status === "building"))
    expect(git("log", "-1", "--format=%s")).toBe(injection)
    expect(git("ls-remote", "origin", "main")).toStartWith(git("rev-parse", "HEAD"))
    expect(fs.existsSync(deployed)).toBe(true)
    expect(fs.existsSync(marker)).toBe(false)
  })

  for (const text of ["/deploy", "/commit fix", "please deploy this", "rollback now", "/solidity deploy", "/verify latest"]) {
    test(`"${text}" asks first`, async () => {
      const head = git("rev-parse", "HEAD")
      const sent: any[] = []
      void asOwner(text, (m) => sent.push(JSON.parse(m)))
      const prompt = await until(() => sent.find((m) => m.type === "interactive_prompt"))
      ws.receive({ type: "interactive_response", promptId: prompt.promptId, response: { choice: "no" } })
      await until(() => sent.find((m) => String(m.content).startsWith("Cancelled")))
      expect(sent.some((m) => m.type === "tool_call")).toBe(false)
      expect(git("rev-parse", "HEAD")).toBe(head)
      expect(fs.existsSync(deployed)).toBe(false)
    })
  }

  test("the HTTP route needs approved: true", async () => {
    const app = Fastify()
    registerTokidappRoutes(app)
    const post = (payload: object) => app.inject({ method: "POST", url: "/api/tokidapp/deploy", payload })
    expect((await post({ commitMsg: "ship" })).statusCode).toBe(403)
    expect(fs.existsSync(deployed)).toBe(false)
    expect((await post({ commitMsg: "ship", approved: true })).statusCode).toBe(200)
    expect(fs.existsSync(deployed)).toBe(true)
    await app.close()
  })

  test("the OpenAI voice engine refuses to deploy", async () => {
    const out = await executeTool("trigger_deploy", "{}", { workspaceRoot: workspace, starguardBase: "http://sg", sessionId: "tokidapp_user-destructive" })
    expect(out).toContain("Refused destructive tool")
    expect(fs.existsSync(deployed)).toBe(false)
  })
})

describe("shell input", () => {
  test("branch names, URLs and command arguments cannot run commands", async () => {
    for (const action of ["create", "switch", "delete"]) {
      expect(await gitBranchAction(action, `a"$(touch ${marker})"`, workspace)).toContain("Git branch error")
      expect(await gitBranchAction(action, "-f", workspace)).toContain("not a valid branch name")
    }
    await runA11yAudit(`"; touch ${marker}; "`, workspace)
    const sent: any[] = []
    for (const cmd of ["sidecar", "bridge", "solidity"]) await asOwner(`/${cmd} x;touch ${marker}`, (m) => sent.push(JSON.parse(m)))
    expect(sent.filter((m) => m.status === "error")).toHaveLength(3)
    expect(fs.existsSync(marker)).toBe(false)
  })

  test("a branch whose name contains shell syntax is pushed, not run", async () => {
    const branch = "a$(touch${IFS}pwned)"
    git("checkout", "-q", "-b", branch)
    const out = await gitCommitPush("on odd branch", workspace, "http://sg")
    expect(out).toContain("Committed and pushed")
    expect(git("ls-remote", "origin")).toContain(branch)
    expect(fs.existsSync(path.join(workspace, "pwned"))).toBe(false)
    git("checkout", "-q", "main")
  })

  test("ordinary branch actions still work", async () => {
    expect(await gitBranchAction("create", "feature/x", workspace)).toContain("Created")
    expect(await gitBranchAction("switch", "main", workspace)).toContain("Switched")
    expect(await gitBranchAction("delete", "feature/x", workspace)).toContain("Deleted")
  })
})

describe("tool_invoke", () => {
  const invoke = async (mcp: object, mcpServer?: string) => {
    fs.writeFileSync(path.join(workspace, "opencode.json"), JSON.stringify({ mcp }))
    ws.receive({ type: "tool_invoke", tool: "t", mcpServer })
    return await until(() => ws.sent.find((m) => m.type === "tool_result"))
  }

  test("a named server that is not configured gets an error, and no other server is called", async () => {
    const result = await invoke({ Other: { url: "http://other/mcp" } }, "HyperAgent")
    expect(result.status).toBe("error")
    expect(result.summary).toContain("not configured")
    expect(calls).toEqual([])
  })

  test("HyperAgent gets its token; an unnamed call goes to the first server without it", async () => {
    await invoke({ Other: { url: "http://other/mcp" }, HyperAgent: { url: "http://hyper/mcp" } }, "HyperAgent")
    expect(calls).toEqual([{ url: "http://hyper/mcp", auth: "Bearer secret-token" }])
    calls = []
    ws.sent = []
    await invoke({ Other: { url: "http://other/mcp" }, HyperAgent: { url: "http://hyper/mcp" } })
    expect(calls).toEqual([{ url: "http://other/mcp", auth: undefined }])
  })
})

describe("owner-only actions", () => {
  const guest = "tokidapp_user-guest"

  test("a guest's deploy message is refused without asking", async () => {
    const head = git("rev-parse", "HEAD")
    const socket = new FakeSocket()
    attachTokidappSocket(socket as any, "user-guest", false)
    socket.sent = []
    socket.receive({ type: "deploy", commitMsg: "ship" })
    await until(() => socket.sent.find((m) => m.type === "deploy_status" && m.status === "failed"))
    expect(socket.sent).toHaveLength(1)
    expect(git("rev-parse", "HEAD")).toBe(head)
    socket.emit("close")
  })

  const texts = ["/deploy", "/commit x", "deploy now", "rollback now", "/verify latest", "/solidity compile", "/bridge status",
    "/sidecar status", "/codenomad status", "read change.txt", "generate a page", "spawn an agent",
    "investigate the router", "/analyze", "/task", "/task list", "show tasks", "assign task abc to me@example.com",
    "/test", "/clean", "/validate", "/build", "/optimize", "run the tests", "run an accessibility audit", "lint it", "typecheck it"]
  for (const text of texts) {
    test(`"${text}" is refused to a guest`, async () => {
      const sent: any[] = []
      await route(false)(text, (m) => sent.push(JSON.parse(m)))
      expect(sent).toEqual([{ type: "message", content: "Only the owner of this CodeNomad can do that." }])
    })
  }

  test("guests keep ordinary chat; owners can read files", async () => {
    const sent: any[] = []
    await route(false)("/help", (m) => sent.push(JSON.parse(m)))
    expect(sent[0].content).toContain("Available commands")
    await asOwner("read change.txt", (m) => sent.push(JSON.parse(m)))
    expect(sent.at(-1).summary).toContain("change.txt")
  })

  test("guests cannot send tasks to agents by message, command or voice; owners can", async () => {
    const tasks = () => fs.existsSync(path.join(workspace, "tasks"))
      ? (fs.readdirSync(path.join(workspace, "tasks"), { recursive: true }) as string[]).filter((f) => /TASK-.*\.md$/.test(f)).length
      : 0
    const before = tasks()
    const socket = new FakeSocket()
    attachTokidappSocket(socket as any, "user-guest", false)
    socket.sent = []
    socket.receive({ type: "session_bind", sessionId: "db1" })
    socket.receive({ type: "nomadworks_invoke", intent: "x" })
    socket.receive({ type: "start_execution", executionId: "e1" })
    await until(() => socket.sent.length === 3)
    expect(socket.sent.slice(1).map((m) => m.content)).toEqual(Array(2).fill("Only the owner of this CodeNomad can do that."))

    const say = async (text: string, isOwner: boolean, agentType?: string) => {
      const sent: any[] = []
      await routeMessage(text, (m) => sent.push(JSON.parse(m)), undefined, undefined, agentType, "db1", undefined, new Map(), isOwner)
      return sent.at(-1)
    }
    for (const text of ["/deep-research why", "/dispatch auditor look", "/agent auditor", "@auditor look"]) {
      expect((await say(text, false)).content).toContain("Only the owner")
    }
    expect((await say("hello", false, "auditor")).content).toContain("Only the owner")

    const config = { workspaceRoot: workspace, starguardBase: "http://sg", sessionId: guest }
    for (const run of [executeTool, executeDeepgramTool]) {
      for (const tool of ["nomadworks_invoke", "create_task", "delegate_to_agent"]) {
        expect(await run(tool, '{"title":"t","intent":"t"}', config)).toContain("Only the owner")
      }
    }
    expect(await handleHandover({ sessionId: guest, conversation: [] } as any, "auditor")).toContain("Only the owner")
    expect(calls).toEqual([])
    expect(tasks()).toBe(before)

    expect((await say("/dispatch auditor look", true)).status).toBe("created")
    expect(tasks()).toBe(before + 1)
    socket.emit("close")
  })

  test("a guest's everyday \"look\", \"check\" or \"scan\" is answered as chat; an owner's searches the code", async () => {
    const tools = async (text: string, isOwner: boolean) => {
      const sent: any[] = []
      await route(isOwner)(text, (m) => sent.push(JSON.parse(m)))
      expect(sent.some((m) => m.content?.startsWith("Only the owner"))).toBe(false)
      return sent.filter((m) => m.type === "tool_call").map((m) => m.tool)
    }
    for (const text of ["I look forward to it", "where do I find membership tiers?", "check my balance", "can I scan my ticket?", "is my wallet secure? what about security"]) {
      expect(await tools(text, false)).toEqual([])
    }
    expect(await tools("find the router", true)).toEqual(["investigate_codebase"])
  })

  test("guests cannot see NomadWorks tasks, or search code, notes and tasks by voice", async () => {
    const socket = new FakeSocket()
    attachTokidappSocket(socket as any, "user-guest", false)
    socket.sent = []
    socket.receive({ type: "nomadworks_list" })
    socket.receive({ type: "nomadworks_status", taskId: "TASK-1" })
    await until(() => socket.sent.length === 2)
    expect(socket.sent.map((m) => m.content)).toEqual(Array(2).fill("Only the owner of this CodeNomad can do that."))

    const config = { workspaceRoot: workspace, starguardBase: "http://sg", sessionId: guest }
    const names = ["investigate_codebase", "capture_git_diff", "search_obsidian_vault", "read_obsidian_note", "search_wiki", "read_wiki_page",
      "get_entity_connections", "lint_wiki", "wiki_health", "suggest_repairs", "compile_wiki", "session_summary", "list_tasks", "check_task_status", "assign_task",
      "query_chat_knowledge_base", "run_tests", "run_lint", "run_typecheck", "run_a11y_audit", "check_a11y", "check_color_contrast"]
    for (const run of [executeTool, executeDeepgramTool]) {
      for (const name of names) expect(await run(name, "{}", config)).toContain("Only the owner")
    }
    // Ornith has its own names for some of these
    for (const name of ["run_type_check", "check_a11y_scan", "compile_to_wiki", "get_wiki_health", "update_wiki_from_session"]) {
      expect(await runOrnithTool(name, "{}", { sessionId: guest, sendToClient: () => {} } as any)).toContain("Only the owner")
    }
    expect(calls).toEqual([])
    const asOwnerByVoice = { ...config, sessionId: "tokidapp_user-destructive" }
    expect(await executeTool("list_tasks", "{}", asOwnerByVoice)).not.toContain("Only the owner")
    expect(calls).toHaveLength(1)
    socket.emit("close")
  })

  test("guests cannot call MCP servers, by message or by voice", async () => {
    fs.writeFileSync(path.join(workspace, "opencode.json"), JSON.stringify({ mcp: { HyperAgent: { url: "http://hyper/mcp" } } }))
    const socket = new FakeSocket()
    attachTokidappSocket(socket as any, "user-guest", false)
    socket.sent = []
    for (const mcpServer of ["HyperAgent", undefined]) socket.receive({ type: "tool_invoke", tool: "t", mcpServer })
    await until(() => socket.sent.length === 2)
    expect(socket.sent.map((m) => [m.type, m.status])).toEqual([["tool_result", "error"], ["tool_result", "error"]])
    expect(socket.sent[0].summary).toContain("Only the owner")

    const run = (sessionId: string) =>
      executeTool("mcp__HyperAgent__t", "{}", { workspaceRoot: workspace, starguardBase: "http://sg", sessionId })
    expect(await run(guest)).toContain("Only the owner")
    expect(calls).toEqual([])
    expect(await run("tokidapp_user-destructive")).not.toContain("Only the owner")
    socket.emit("close")
  })

  test("both voice tool runners refuse guests, and unknown sessions, file reading and branches", async () => {
    for (const run of [executeTool, executeDeepgramTool]) {
      for (const sessionId of [guest, undefined]) {
        const config = { workspaceRoot: workspace, starguardBase: "http://sg", sessionId }
        expect(await run("read_file", '{"filePath":"change.txt"}', config)).toContain("Only the owner")
        expect(await run("git_branch", '{"action":"list"}', config)).toContain("Only the owner")
      }
      const config = { workspaceRoot: workspace, starguardBase: "http://sg", sessionId: "tokidapp_user-destructive" }
      expect(await run("git_branch", '{"action":"list"}', config)).toContain("Branches")
    }
  })

  test("a refused test step does not run the tests to find out why it failed", async () => {
    fs.writeFileSync(path.join(workspace, "package.json"), JSON.stringify({ scripts: { test: `touch ${marker}` } }))
    const run = async (allow: boolean) => {
      const { nodes } = buildLifecycleDAG("DEPLOY", "ship", {}, ["test"])
      for (const node of nodes) node.maxRetries = 0
      const noop = () => {}
      return executeDAG("o2", { id: "d", nodes, createdAt: "" }, {
        onNodeStart: noop, onNodeComplete: noop, onNodeFail: noop, onBroadcast: noop, onLog: noop, onCausalGraphUpdate: noop,
        onApprovalRequired: async () => "approved",
        authorizeTool: async () => allow,
      })
    }
    try {
      expect((await run(false)).failedNodes).toBe(1)
      expect(fs.existsSync(marker)).toBe(false)
      expect((await run(true)).failedNodes).toBe(0)
      expect(fs.existsSync(marker)).toBe(true)
    } finally {
      fs.rmSync(path.join(workspace, "package.json"))
    }
  })

  test("an orchestrated workflow stops at a commit or deploy step that is not authorized, without rolling back", async () => {
    const head = git("rev-parse", "HEAD")
    for (const phase of ["release", "deploy"] as const) {
      const { nodes } = buildLifecycleDAG("DEPLOY", "ship", {}, [phase])
      const asked: string[] = []
      const noop = () => {}
      const result = await executeDAG("o1", { id: "d", nodes, createdAt: "" }, {
        onNodeStart: noop, onNodeComplete: noop, onNodeFail: noop, onBroadcast: noop, onLog: noop, onCausalGraphUpdate: noop,
        onApprovalRequired: async () => "approved",
        authorizeTool: async (tool) => { asked.push(tool); return false },
      })
      expect(asked).toEqual([phase === "release" ? "commit_push" : "trigger_deploy"])
      expect(result.failedNodes).toBe(1)
    }
    expect(git("rev-parse", "HEAD")).toBe(head)
  })
})
