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

let ws: FakeSocket
beforeEach(() => {
  calls = []
  fs.rmSync(marker, { force: true })
  fs.rmSync(deployed, { force: true })
  fs.writeFileSync(path.join(workspace, "change.txt"), String(Math.random()))
  ws = new FakeSocket()
  attachTokidappSocket(ws as any, "user-destructive")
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
      void routeMessage(text, (m) => sent.push(JSON.parse(m)))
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
    const out = await executeTool("trigger_deploy", "{}", { workspaceRoot: workspace, starguardBase: "http://sg" })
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
    for (const cmd of ["sidecar", "bridge", "solidity"]) await routeMessage(`/${cmd} x;touch ${marker}`, (m) => sent.push(JSON.parse(m)))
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
