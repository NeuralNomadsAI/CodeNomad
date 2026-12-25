import { afterAll, afterEach, describe, expect, it, spyOn } from "bun:test"
import crypto from "crypto"
import fs from "fs"
import os from "os"
import path from "path"
import type { CreateTaskParams } from "../routes/nomadworks-bridge.js"

// The bridge resolves tasks/ from the working directory when it loads, so load it inside a
// throwaway one: a static import would be hoisted, and tests would write to the real tasks/.
const originalCwd = process.cwd()
const testRoot = fs.mkdtempSync(path.join(os.tmpdir(), "nomadworks-tasks-"))
delete process.env.CLI_WORKSPACE_ROOT
process.chdir(testRoot)
afterAll(() => {
  process.chdir(originalCwd)
  fs.rmSync(testRoot, { recursive: true, force: true })
})

const { bridge } = await import("../routes/nomadworks-bridge.js")
const { DEEP_RESEARCH_AGENT, resolveTaskRouting, TASK_TRACKS } = await import("../routes/nomadworks-task-tracks.js")
const { findAgent, findCommand } = await import("../../plugins/tokidapp/concierge/command-registry.js")
const { createTask, delegateToAgent } = await import("../../plugins/tokidapp/concierge/voice-orchestrator-tools.js")

const cleanup: string[] = []
afterEach(() => {
  for (const target of cleanup.splice(0)) fs.rmSync(target, { recursive: true, force: true })
})

let n = 0
async function create(params: Partial<CreateTaskParams>) {
  const result = await bridge.createTaskFile({ intent: "compare sync engines", context: {}, sessionId: `tracks-${process.pid}-${n++}`, ...params })
  cleanup.push(result.taskFilePath)
  return { result, content: fs.readFileSync(result.taskFilePath, "utf8") }
}

describe("resolveTaskRouting", () => {
  it("defaults to implementation work for the developer", () => {
    expect(resolveTaskRouting({})).toEqual({ track: "implementation", agentType: "developer" })
  })

  it("lets the research track and the research agent imply each other", () => {
    const research = { track: "deep_research", agentType: DEEP_RESEARCH_AGENT } as const
    expect(resolveTaskRouting({ track: "deep_research" })).toEqual(research)
    expect(resolveTaskRouting({ agentType: DEEP_RESEARCH_AGENT })).toEqual(research)
  })

  it("keeps an explicit pair", () => {
    expect(resolveTaskRouting({ track: "deep_research", agentType: "tech_lead" })).toEqual({ track: "deep_research", agentType: "tech_lead" })
  })

  it("refuses unknown tracks, including YAML injection", () => {
    for (const track of ["research", "spec\nstatus: completed", 3, {}]) {
      expect(() => resolveTaskRouting({ track })).toThrow("Unknown task track")
    }
  })
})

describe("bridge task files", () => {
  it("writes and reads back every track", async () => {
    for (const track of TASK_TRACKS) {
      const { result, content } = await create({ track })
      expect(content).toContain(`\ntrack: ${track}\n`)
      expect((await bridge.readTaskStatus(result.taskId))?.track).toBe(track)
    }
  })

  it("gives deep research its own agent and criteria, pointing at the evidence the bridge collects", async () => {
    const { result, content } = await create({ track: "deep_research", context: { source: "concierge" } })
    expect(content).toContain(`\nagentType: ${DEEP_RESEARCH_AGENT}\n`)
    expect(content).toContain(`AC-1: The report is saved at evidences/${result.taskId}/SUMMARY.md`)
    expect(content).toContain("- **source**: concierge")
  })

  it("leaves other tasks' criteria as they were", async () => {
    const { content } = await create({ agentType: "developer" })
    expect(content).toContain("- AC-1: Implement the requested functionality")
  })

  it("does not hand back an implementation task when the same intent is asked for as research", async () => {
    const sessionId = `tracks-same-${process.pid}`
    const first = await create({ sessionId })
    const second = await create({ sessionId, track: "deep_research" })
    const again = await create({ sessionId, track: "deep_research" })
    expect(second.result.taskId).not.toBe(first.result.taskId)
    expect(again.result.taskId).toBe(second.result.taskId)
  })
})

describe("voice and chat entry points", () => {
  it("creates and delegates research tasks from voice", async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "tracks-"))
    cleanup.push(root)
    const created = await createTask({ title: "Sync engines", track: "deep_research" }, root)
    const file = fs.readFileSync(path.join(root, created.filePath), "utf8")
    expect(file).toContain("track: deep_research")
    expect(file).toContain(`assignee: ${DEEP_RESEARCH_AGENT}`)
    expect(file).toContain(`evidences/${created.taskId}/SUMMARY.md`)

    const plain = await createTask({ title: "Fix login" }, root)
    const plainFile = fs.readFileSync(path.join(root, plain.filePath), "utf8")
    expect(plainFile).toContain("- [ ] Tests passing")
    expect(plainFile).not.toContain("assignee:")

    const delegated = await delegateToAgent({ agentRole: "researcher", prompt: "Compare CRDT libraries" }, root, "")
    expect(delegated.status).toBe("delegated")
    expect(fs.readFileSync(path.join(root, "tasks", "todo", `${delegated.taskId}.md`), "utf8")).toContain("track: deep_research")
  })

  it("is reachable by mention and slash command", () => {
    expect(findAgent("@deep_research")?.name).toBe(DEEP_RESEARCH_AGENT)
    expect(findCommand("/deep-research")?.name).toBe("deep-research")
    expect(findCommand("/research")?.name).toBe("deep-research")
  })
})

describe("task IDs", () => {
  it("draws again when an ID is taken, in any lane", async () => {
    const doneDir = path.join("tasks", "done")
    fs.mkdirSync(doneDir, { recursive: true })
    const taken = path.join(doneDir, "TASK-idtaken-aaaaaaaa.md")
    fs.writeFileSync(taken, "finished work")
    cleanup.push(taken)
    const uuid = spyOn(crypto, "randomUUID")
      .mockReturnValueOnce("aaaaaaaa-0000-4000-8000-000000000000")
      .mockReturnValueOnce("bbbbbbbb-0000-4000-8000-000000000000")
    try {
      const { result } = await create({ sessionId: "idtaken" })
      expect(result.taskId).toBe("TASK-idtaken-bbbbbbbb")
    } finally {
      uuid.mockRestore()
    }
    expect(fs.readFileSync(taken, "utf8")).toBe("finished work")
  })

  it("keeps same-titled voice tasks of one day apart", async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "tracks-"))
    cleanup.push(root)
    const [a, b] = await Promise.all([
      createTask({ title: "Fix login", description: "on mobile" }, root),
      createTask({ title: "Fix login", description: "on desktop" }, root),
    ])
    expect(fs.readFileSync(path.join(root, a.filePath), "utf8")).toContain("on mobile")
    expect(fs.readFileSync(path.join(root, b.filePath), "utf8")).toContain("on desktop")
  })
})
