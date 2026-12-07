// OpenCode agents and skills that enabled panel extensions carry (`opencode.agents`). The
// backend writes their files into its session-pruning leases; the plugin registers them.
import type { Agent, Plugin, Skill } from "@opencode/plugin/effect"
import { Effect, type Scope } from "effect"

/** A session-pruning lease larger than this carries no agents and is never read further. */
export const AGENTS_LEASE_MAX_BYTES = 1024 * 1024

/** The files of one lease, by path under `opencode/`: `agents/<id>.md`, `skills/<id>/SKILL.md`. */
export type AgentFiles = Readonly<Record<string, string>>

const AGENT_PATH = /^agents\/([a-z][a-z0-9-]{0,39})\.md$/
const SKILL_PATH = /^skills\/([a-z][a-z0-9-]{0,63})\/SKILL\.md$/
const MODES = ["primary", "subagent", "all"]

/** Only an exact version 1 lease with an `opencode` map of strings carries files. */
export function leaseAgentFiles(content: string): AgentFiles {
  try {
    const value: unknown = content ? JSON.parse(content) : undefined
    const files = (value as { version?: unknown; opencode?: unknown } | undefined)?.version === 1
      ? (value as { opencode?: unknown }).opencode : undefined
    if (!files || typeof files !== "object" || Array.isArray(files)) return {}
    return Object.fromEntries(Object.entries(files).filter((entry): entry is [string, string] =>
      (AGENT_PATH.test(entry[0]) || SKILL_PATH.test(entry[0])) && typeof entry[1] === "string"))
  } catch {
    return {}
  }
}

export interface ExtensionAgent {
  readonly id: string
  readonly name: string
  readonly description: string
  readonly mode: "primary" | "subagent" | "all"
  readonly system: string
}

export interface ExtensionSkill {
  readonly id: string
  readonly name: string
  readonly description: string
  readonly autoinvoke: boolean
  readonly content: string
}

export interface ExtensionAgents {
  readonly agents: readonly ExtensionAgent[]
  readonly skills: readonly ExtensionSkill[]
}

/** Parses each file strictly; a file OpenCode would read differently is reported and skipped. */
export function parseExtensionAgents(files: AgentFiles, onError: (error: unknown) => void = console.error): ExtensionAgents {
  const agents: ExtensionAgent[] = [], skills: ExtensionSkill[] = []
  for (const [file, source] of Object.entries(files)) {
    try {
      const agent = AGENT_PATH.exec(file)
      if (agent) {
        const { data, body } = parseNativeFile(file, source, ["description", "mode"])
        const mode = data.mode ?? "primary"
        if (!MODES.includes(mode)) throw new Error(`${file}: unsupported mode ${mode}`)
        // Native agent files carry no name: OpenCode names them after the file, shown capitalised.
        agents.push({ id: agent[1], name: agent[1][0].toUpperCase() + agent[1].slice(1), description: required(file, data, "description"),
          mode: mode as ExtensionAgent["mode"], system: body })
        continue
      }
      const skill = SKILL_PATH.exec(file)
      if (!skill) continue
      const { data, metadata, body } = parseNativeFile(file, source, ["name", "description"])
      skills.push({ id: skill[1], name: required(file, data, "name"), description: required(file, data, "description"),
        autoinvoke: metadata["opencode/autoinvoke"] === "true", content: body })
    } catch (error) {
      onError(error)
    }
  }
  return { agents, skills }
}

interface NativeFile {
  readonly data: Record<string, string>
  readonly metadata: Record<string, string>
  readonly body: string
}

// The files use a small YAML subset: comments, `key: value` scalars (plain or JSON-compatible double
// quotes) and one nested `metadata:` map. Any other field is refused rather than read differently.
function parseNativeFile(file: string, source: string, keys: readonly string[]): NativeFile {
  const match = /^---\n([\s\S]*?)\n---\n([\s\S]*)$/.exec(source.replace(/\r\n?/g, "\n"))
  if (!match) throw new Error(`${file}: missing frontmatter`)
  const data: Record<string, string> = {}
  const metadata: Record<string, string> = {}
  let nested: Record<string, string> | undefined
  let seenMetadata = false
  for (const line of match[1].split("\n")) {
    if (!line.trim() || line.trimStart().startsWith("#")) continue
    const entry = /^( *)([\w/-]+):(?: (.+))?$/.exec(line)
    if (!entry) throw new Error(`${file}: unsupported frontmatter line ${JSON.stringify(line)}`)
    const [, indent, key, raw] = entry
    if (indent) {
      if (indent !== "  " || !nested || raw === undefined) throw new Error(`${file}: unexpected nested ${key}`)
      if (key in nested) throw new Error(`${file}: duplicate ${key}`)
      // `metadata` holds YAML booleans such as `opencode/autoinvoke: false`, kept as their text.
      nested[key] = raw === "true" || raw === "false" ? raw : scalar(file, raw)
      continue
    }
    if (key in data || key === "metadata" && seenMetadata) throw new Error(`${file}: duplicate ${key}`)
    if (raw === undefined) {
      if (key !== "metadata") throw new Error(`${file}: unsupported map ${key}`)
      nested = metadata
      seenMetadata = true
      continue
    }
    if (!keys.includes(key)) throw new Error(`${file}: unsupported field ${key}`)
    nested = undefined
    data[key] = scalar(file, raw)
  }
  return { data, metadata, body: match[2].trim() }
}

// Unquoted values are limited to words YAML always reads as the same text; anything else is quoted.
const PLAIN_TEXT = /^[A-Za-z][A-Za-z0-9 ._/-]*[A-Za-z0-9]$|^[A-Za-z]$/
const YAML_KEYWORD = /^(?:null|true|false|yes|no|on|off|y|n)$/i

function scalar(file: string, raw: string): string {
  if (raw.startsWith('"')) return JSON.parse(raw) as string
  if (!PLAIN_TEXT.test(raw) || YAML_KEYWORD.test(raw)) throw new Error(`${file}: ambiguous scalar ${JSON.stringify(raw)}`)
  return raw
}

function required(file: string, data: Record<string, string>, key: string): string {
  const value = data[key]
  if (!value) throw new Error(`${file}: missing ${key}`)
  return value
}

type AgentsContext = Pick<Plugin.Context, "agent" | "skill">
/** The files every live backend lease carries (`observeAgentsRequest`). */
export interface AgentsRequest {
  read(): Promise<AgentFiles>
  release(): void
}

/**
 * Registers the extensions' agents and skills once, while the plugin loads, with content that
 * follows the leases. Registering at load keeps the user's configuration in charge: their
 * permissions apply to these agents, and their own agents or skills of the same id win.
 * Reconciliation at the presence interval only swaps the content and reloads, on an actual
 * change. Owns `request` (released with the plugin scope).
 */
export const registerExtensionAgents = (
  ctx: AgentsContext,
  request: AgentsRequest,
  skillPath: string,
  interval: number,
  onError: (error: unknown) => void = console.error,
) => Effect.gen(function* () {
  // Capability, never version: a runtime without these domains simply gets no extension agents.
  if (typeof ctx.agent?.transform !== "function" || typeof ctx.agent.reload !== "function"
    || typeof ctx.skill?.transform !== "function" || typeof ctx.skill.reload !== "function") {
    request.release()
    return
  }
  yield* Effect.addFinalizer(() => Effect.sync(() => request.release()))
  const observe = async () => {
    const files = await request.read()
    return { key: JSON.stringify(files), files }
  }
  const first = yield* Effect.promise(observe)
  let key = first.key
  let content = parseExtensionAgents(first.files, onError)
  yield* ctx.agent.transform(editor => {
    for (const provided of content.agents) {
      if (editor.get(provided.id)) continue
      editor.update(provided.id, agent => {
        agent.name = provided.name as Agent.Name
        agent.description = provided.description
        agent.mode = provided.mode
        agent.system = provided.system
      })
    }
  })
  yield* ctx.skill.transform(editor => {
    for (const skill of content.skills) {
      if (editor.get(skill.id)) continue
      editor.add({ id: skill.id as Skill.ID, name: skill.name as Skill.Name, description: skill.description,
        content: skill.content, path: skillPath as Skill.Info["path"], autoinvoke: skill.autoinvoke })
    }
  })
  const run = Effect.runPromiseWith(yield* Effect.context<Scope.Scope>())
  let pending: Promise<void> | undefined
  let stale = false
  const reconcile = () => pending ??= (async () => {
    const next = await observe()
    if (next.key === key && !stale) return
    key = next.key
    content = parseExtensionAgents(next.files, onError)
    // A failed reload is retried at the next interval even if the leases are unchanged.
    stale = true
    await run(ctx.agent.reload())
    await run(ctx.skill.reload())
    stale = false
  })().catch(onError).finally(() => { pending = undefined })
  yield* Effect.acquireRelease(Effect.sync(() => {
    const timer = setInterval(() => void reconcile(), interval)
    timer.unref?.()
    return timer
  }), timer => Effect.promise(async () => {
    clearInterval(timer)
    await pending
  }))
})
