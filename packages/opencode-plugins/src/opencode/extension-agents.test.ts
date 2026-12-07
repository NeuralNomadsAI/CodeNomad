import assert from "node:assert/strict"
import { test } from "node:test"
import { mkdir, mkdtemp, rm, utimes, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { Effect, Exit, Scope } from "effect"
import { observeAgentsRequest, PRESENCE_EXPIRY_MS } from "./desktop-plugin-presence"
import { desktopPlugin } from "./session-pruning/desktop-plugin"
import { leaseAgentFiles, parseExtensionAgents, registerExtensionAgents, type AgentFiles } from "./extension-agents"

const AGENT = `---
# A comment, as the Design agent's licence header.
description: "Creates project images, then reviews them."
mode: primary
---
codenomad-design-content: 1

Be Design.`
const SKILL = `---
name: design-core
description: Core design rules
metadata:
  opencode/autoinvoke: false
---
Rules.`
const FILES: AgentFiles = { "agents/design.md": AGENT, "skills/design-core/SKILL.md": SKILL }
const lease = (files: AgentFiles) => JSON.stringify({ version: 1, opencode: files })

type Agent = { id: string; name?: string; mode?: string; system?: string; permissions?: unknown[] }
type Skill = { id: string; path?: string; autoinvoke?: boolean; content?: string }

// A spy plugin context: transforms are recorded and replayed in order on demand, like native state.
function spyContext() {
  const agentTransforms: Array<(editor: any) => void> = [], skillTransforms: Array<(editor: any) => void> = []
  const reloads: string[] = []
  let disposed = 0
  const transform = (list: Array<(editor: any) => void>) => (callback: (editor: any) => void) => Effect.acquireRelease(
    Effect.sync(() => { list.push(callback); return { dispose: Effect.void } }), () => Effect.sync(() => { disposed++ }))
  const ctx = {
    agent: { transform: transform(agentTransforms), reload: () => Effect.sync(() => { reloads.push("agent") }) },
    skill: { transform: transform(skillTransforms), reload: () => Effect.sync(() => { reloads.push("skill") }) as Effect.Effect<void> },
  }
  const state = (user: { agents?: Agent[]; skills?: Skill[] } = {}) => {
    const agents = new Map<string, Agent>((user.agents ?? []).map(agent => [agent.id, agent]))
    const skills = new Map<string, Skill>((user.skills ?? []).map(skill => [skill.id, skill]))
    for (const transform of agentTransforms) transform({ get: (id: string) => agents.get(id), update: (id: string, update: (agent: Agent) => void) => {
      const agent = agents.get(id) ?? { id, permissions: [] }
      agents.set(id, agent)
      update(agent)
    } })
    for (const transform of skillTransforms) transform({ get: (id: string) => skills.get(id), add: (skill: Skill) => skills.set(skill.id, skill) })
    return { agents, skills }
  }
  return { ctx, agentTransforms, skillTransforms, reloads, state, disposed: () => disposed }
}

async function waitFor(predicate: () => boolean) {
  for (let attempt = 0; attempt < 200 && !predicate(); attempt++) await delay(5)
  assert(predicate(), "Expected the reconciliation to finish")
}

async function open(effect: Effect.Effect<void, never, Scope.Scope>) {
  const scope = await Effect.runPromise(Scope.make())
  await Effect.runPromise(Scope.provide(scope)(effect))
  return () => Effect.runPromise(Scope.close(scope, Exit.void))
}

test("a lease carries agent and skill files only as an exact version 1 map of strings", () => {
  assert.deepEqual(leaseAgentFiles(lease(FILES)), FILES)
  assert.deepEqual(leaseAgentFiles(lease({ ...FILES, "NOTICE.md": "N", "agents/x/y.md": "", "skills/a/b.md": "" })), FILES)
  assert.deepEqual(leaseAgentFiles(JSON.stringify({ version: 2, opencode: FILES })), {})
  assert.deepEqual(leaseAgentFiles(JSON.stringify({ version: 1, design: true })), {}, "an older backend's Design request carries nothing")
  assert.deepEqual(leaseAgentFiles(""), {})
  assert.deepEqual(leaseAgentFiles("{"), {})
  assert.deepEqual(leaseAgentFiles(lease({ "agents/design.md": 1 } as never)), {})
})

test("files parse strictly: one OpenCode would read differently is reported and skipped", () => {
  const errors: unknown[] = []
  const parsed = parseExtensionAgents({ ...FILES, "agents/bad.md": "---\ndescription: x\nmode: weird\n---\n", "agents/plain.md": "no frontmatter",
    "agents/extra.md": "---\ndescription: x\ncolor: red\n---\n" }, error => errors.push(error))
  assert.deepEqual(parsed.agents, [{ id: "design", name: "Design", description: "Creates project images, then reviews them.", mode: "primary",
    system: "codenomad-design-content: 1\n\nBe Design." }])
  assert.deepEqual(parsed.skills, [{ id: "design-core", name: "design-core", description: "Core design rules", autoinvoke: false, content: "Rules." }])
  assert.equal(errors.length, 3)
  const minimal = parseExtensionAgents({ "agents/helper.md": "---\ndescription: Helps\n---\nHelp." })
  assert.deepEqual(minimal.agents[0], { id: "helper", name: "Helper", description: "Helps", mode: "primary", system: "Help." })
})

test("transforms register once at load; reconciliation reloads only on an actual change", async () => {
  const spy = spyContext()
  let files: AgentFiles = FILES, reads = 0, released = 0
  const request = { read: async () => { reads++; return files }, release: () => { released++ } }
  const close = await open(registerExtensionAgents(spy.ctx as never, request, "/bundle/plugin.mjs", 10))
  assert.deepEqual(spy.reloads, [], "The initial leases apply without a reload")
  const { agents, skills } = spy.state()
  assert.equal(agents.get("design")?.system, "codenomad-design-content: 1\n\nBe Design.")
  assert.equal(agents.get("design")?.name, "Design")
  assert.deepEqual([...skills.values()].map(skill => [skill.id, skill.autoinvoke, skill.path]), [["design-core", false, "/bundle/plugin.mjs"]])

  await waitFor(() => reads >= 5)
  assert.deepEqual(spy.reloads, [], "Unchanged renewals never reload")
  files = {}
  await waitFor(() => spy.reloads.length === 2)
  assert.deepEqual(spy.reloads, ["agent", "skill"])
  assert.equal(spy.state().agents.has("design"), false)
  assert.equal(spy.state().skills.size, 0)
  files = FILES
  await waitFor(() => spy.reloads.length === 4)
  assert.equal(spy.state().agents.has("design"), true)
  assert.equal(spy.agentTransforms.length, 1, "Reconciliation never registers another transform")
  await close()
  assert.equal(spy.disposed(), 2, "Transforms are released with the plugin scope")
  assert.equal(released, 1)
  const stopped = reads
  await delay(40)
  assert.equal(reads, stopped, "No reconciliation runs after the scope closes")
})

test("the user's own agent and skills of the same id win", async () => {
  const spy = spyContext()
  const close = await open(registerExtensionAgents(spy.ctx as never, { read: async () => FILES, release() {} }, "/p", 1_000))
  const { agents, skills } = spy.state({ agents: [{ id: "design", system: "USER" }], skills: [{ id: "design-core", content: "USER" }] })
  assert.equal(agents.get("design")?.system, "USER")
  assert.equal(skills.get("design-core")?.content, "USER")
  await close()
})

test("a failed reload is retried at the next interval", async () => {
  const spy = spyContext()
  let files: AgentFiles = {}, failures = 1
  spy.ctx.skill.reload = () => failures-- > 0 ? Effect.die(new Error("fixture reload failure")) : Effect.sync(() => { spy.reloads.push("skill") })
  const errors: unknown[] = []
  const close = await open(registerExtensionAgents(spy.ctx as never, { read: async () => files, release() {} }, "/p", 10, error => errors.push(error)))
  files = FILES
  await waitFor(() => spy.reloads.includes("skill"))
  assert.equal(errors.length, 1)
  assert.deepEqual(spy.reloads, ["agent", "agent", "skill"])
  await close()
})

test("a runtime without agent or skill transforms gets no extension agents", async () => {
  let released = 0
  const close = await open(registerExtensionAgents({ agent: {}, skill: {} } as never, { read: async () => FILES, release: () => { released++ } }, "/p", 10))
  assert.equal(released, 1)
  await close()
})

test("live leases are merged in name order; expired, oversized or foreign ones carry nothing", async t => {
  const directory = await mkdtemp(path.join(os.tmpdir(), "codenomad-agents-leases-"))
  t.after(() => rm(directory, { recursive: true, force: true }))
  await writeFile(path.join(directory, "a.lease"), lease({ "agents/design.md": AGENT }))
  await writeFile(path.join(directory, "b.lease"), lease({ "agents/design.md": "LATER", ...FILES, "agents/other.md": "---\ndescription: O\n---\nO" }))
  await writeFile(path.join(directory, "c.lease"), lease({ "agents/expired.md": "E" }))
  const old = new Date(Date.now() - PRESENCE_EXPIRY_MS - 1_000)
  await utimes(path.join(directory, "c.lease"), old, old)
  await writeFile(path.join(directory, "d.lease"), lease({ "agents/huge.md": "x".repeat(1024 * 1024) }))
  await mkdir(path.join(directory, "e.lease"))
  await writeFile(path.join(directory, "notes.txt"), lease({ "agents/foreign.md": "F" }))
  const request = observeAgentsRequest(directory)
  try {
    assert.deepEqual(Object.keys(await request.read()).sort(), ["agents/design.md", "agents/other.md", "skills/design-core/SKILL.md"])
    assert.equal((await request.read())["agents/design.md"], AGENT, "the first lease's file of a path wins")
  } finally { request.release() }
})

test("the session-pruning plugin registers agent transforms at load, without any backend presence", async t => {
  const directory = await mkdtemp(path.join(os.tmpdir(), "codenomad-agents-load-"))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const spy = spyContext()
  const close = await open(desktopPlugin(path.join(directory, "presence")).effect({ ...spy.ctx, location: { directory } } as never))
  assert.equal(spy.agentTransforms.length, 1)
  assert.equal(spy.skillTransforms.length, 1)
  assert.equal(spy.state().agents.size, 0, "No lease carries agents")
  await close()
  assert.equal(spy.disposed(), 2)
})
