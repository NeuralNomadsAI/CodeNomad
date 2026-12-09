import { createHash } from "node:crypto"
import fs from "node:fs/promises"
import path from "node:path"
import { forgeRepositoryOpener, type ForgeRepositoryOpener } from "../forge/open-repository"
import { includedCliTransport, type ForgeTransport } from "../forge/transport"
import { runGitProcess } from "../workspaces/git-process"
import {
  stableToken,
  type MissionEventCheckpointV3,
  type MissionEventConditionV3,
} from "./schema"

const EVENT_DEADLINE_MS = 15_000
const MAX_LOCAL_FILE_BYTES = 4 * 1024 * 1024
const FORGE_PAGE_SIZE = 25

export interface EventEvaluatorDeps {
  readonly runGit?: (directory: string, args: string[]) => Promise<string>
  readonly forge?: Pick<ForgeRepositoryOpener, "openRepository">
  readonly githubTransport?: () => ForgeTransport
  readonly now?: () => number
}

export interface EventEvaluationResult {
  readonly status: "changed" | "unchanged" | "unread"
  readonly checkpoints: MissionEventCheckpointV3[]
  readonly summary?: string
  readonly error?: string
}

export function conditionKey(condition: MissionEventConditionV3): string {
  return stableToken(JSON.stringify(condition), 32)
}

function sha256(value: string | Buffer): string {
  return createHash("sha256").update(value).digest("hex")
}

function safeRelativeFilePath(root: string, relative: string): string {
  if (!relative || relative.includes("\\") || relative.includes(":") || /[\x00-\x1f\x7f]/.test(relative)) {
    throw new Error(`Invalid relative path: ${relative}`)
  }
  const parts = relative.split("/")
  if (parts.some(part => !part || part === "." || part === "..")) {
    throw new Error(`Path traversal rejected: ${relative}`)
  }
  const resolved = path.resolve(root, ...parts)
  const rootResolved = path.resolve(root)
  if (resolved !== rootResolved && !resolved.startsWith(`${rootResolved}${path.sep}`)) {
    throw new Error(`Path escapes project root: ${relative}`)
  }
  return resolved
}

async function readFilesChanged(
  root: string,
  paths: readonly string[],
  signal: AbortSignal,
): Promise<{ fingerprint: string; summary: string }> {
  let totalBytes = 0
  const digests: Array<{ path: string; digest: string | null }> = []
  for (const rel of [...paths].sort()) {
    signal.throwIfAborted()
    const abs = safeRelativeFilePath(root, rel)
    try {
      const stat = await fs.lstat(abs)
      if (stat.isSymbolicLink() || !stat.isFile()) {
        throw new Error(`Unsupported file entry: ${rel}`)
      }
      totalBytes += stat.size
      if (totalBytes > MAX_LOCAL_FILE_BYTES) {
        throw new Error("Monitored files exceed size bound")
      }
      const bytes = await fs.readFile(abs)
      digests.push({ path: rel, digest: sha256(bytes) })
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") {
        digests.push({ path: rel, digest: null })
      } else {
        throw error
      }
    }
  }
  return {
    fingerprint: sha256(JSON.stringify(digests)),
    summary: `Files changed (${paths.slice(0, 3).join(", ")}${paths.length > 3 ? "…" : ""})`,
  }
}

async function readBranchCommits(
  root: string,
  ref: string,
  directory: string | undefined,
  runGit: (dir: string, args: string[]) => Promise<string>,
): Promise<{ fingerprint: string; summary: string }> {
  const targetDir = directory ? path.resolve(directory) : path.resolve(root)
  const oid = (await runGit(targetDir, ["rev-parse", "--verify", ref])).trim()
  if (!oid) throw new Error(`Ref not found: ${ref}`)
  return {
    fingerprint: oid,
    summary: `Branch ${ref} moved to ${oid.slice(0, 10)}`,
  }
}

async function readRemoteBranch(
  root: string,
  condition: Extract<MissionEventConditionV3, { kind: "remote-branch-commits" }>,
  forge: Pick<ForgeRepositoryOpener, "openRepository">,
  signal: AbortSignal,
): Promise<{ fingerprint: string; summary: string }> {
  const conn = await forge.openRepository(root, false, signal)
  if (conn.status !== "ok") throw new Error(`Forge unavailable: ${conn.reason}`)
  const branch = condition.ref.replace(/^refs\/heads\//, "")
  const encoded = encodeURIComponent(branch)
  const endpoint = condition.provider === "gitlab"
    ? `projects/${encodeURIComponent(condition.repository)}/repository/branches/${encoded}`
    : `repos/${condition.repository}/branches/${encoded}`
  const response = await conn.transport.request(endpoint, signal)
  if (response.status !== 200) throw new Error(`Remote branch request failed (${response.status})`)
  const body = JSON.parse(response.body) as { commit?: { sha?: string; id?: string } }
  const oid = body.commit?.sha ?? body.commit?.id
  if (!oid) throw new Error("Remote branch response missing commit SHA")
  return {
    fingerprint: oid,
    summary: `Remote branch ${condition.repository}:${branch} at ${oid.slice(0, 10)}`,
  }
}

function summarizeForgeItems(raw: unknown): string[] {
  if (!Array.isArray(raw)) throw new Error("Expected array response from forge API")
  const tokens: string[] = []
  for (const item of raw.slice(0, FORGE_PAGE_SIZE)) {
    if (!item || typeof item !== "object") continue
    const rec = item as Record<string, unknown>
    const id = String(rec.id ?? rec.iid ?? rec.number ?? rec.tag_name ?? "")
    const stamp = String(rec.updated_at ?? rec.created_at ?? rec.published_at ?? "")
    if (id) tokens.push(`${id}@${stamp}`)
  }
  return tokens.sort()
}

async function readForgeActivity(
  root: string,
  condition: Extract<
    MissionEventConditionV3,
    {
      kind:
        | "repository-activity"
        | "github-issue"
        | "github-pull-request"
        | "github-security-alert"
        | "github-notification"
    }
  >,
  deps: Required<EventEvaluatorDeps>,
  signal: AbortSignal,
): Promise<{ fingerprint: string; summary: string }> {
  let transport: ForgeTransport
  let endpoint: string
  if (condition.kind === "repository-activity") {
    const conn = await deps.forge.openRepository(root, false, signal)
    if (conn.status !== "ok") throw new Error(`Forge unavailable: ${conn.reason}`)
    transport = conn.transport
    const repo = condition.provider === "gitlab" ? encodeURIComponent(condition.repository) : condition.repository
    const prefix = condition.provider === "gitlab" ? `projects/${repo}` : `repos/${repo}`
    if (condition.activity === "releases") {
      endpoint = `${prefix}/releases?per_page=${FORGE_PAGE_SIZE}`
    } else if (condition.activity === "pull-requests") {
      endpoint = condition.provider === "gitlab"
        ? `${prefix}/merge_requests?per_page=${FORGE_PAGE_SIZE}`
        : `${prefix}/pulls?state=all&per_page=${FORGE_PAGE_SIZE}`
    } else {
      endpoint = `${prefix}/issues?state=all&per_page=${FORGE_PAGE_SIZE}`
    }
  } else {
    transport = deps.githubTransport()
    const repo = condition.repository
    if (condition.kind === "github-notification") {
      endpoint = repo
        ? `repos/${repo}/notifications?all=true&per_page=${FORGE_PAGE_SIZE}`
        : `notifications?all=true&per_page=${FORGE_PAGE_SIZE}`
    } else if (condition.kind === "github-security-alert") {
      if (!repo) throw new Error("github-security-alert requires repository")
      endpoint = `repos/${repo}/dependabot/alerts?per_page=${FORGE_PAGE_SIZE}`
    } else {
      if (!repo) throw new Error(`${condition.kind} requires repository`)
      const query = new URLSearchParams({ state: "all", sort: "created", direction: "desc", per_page: String(FORGE_PAGE_SIZE) })
      if (condition.author) query.set("creator", condition.author)
      endpoint = `repos/${repo}/issues?${query.toString()}`
    }
  }
  const response = await transport.request(endpoint, signal)
  if (response.status !== 200) throw new Error(`Forge activity request failed (${response.status})`)
  const tokens = summarizeForgeItems(JSON.parse(response.body))
  return {
    fingerprint: sha256(JSON.stringify(tokens)),
    summary: `New ${condition.kind} activity (${tokens.length} tracked)`,
  }
}

export async function evaluateConditions(
  conditions: readonly MissionEventConditionV3[],
  root: string,
  previous: readonly MissionEventCheckpointV3[] = [],
  deps: EventEvaluatorDeps = {},
  signal?: AbortSignal,
): Promise<EventEvaluationResult> {
  if (conditions.length === 0) {
    return { status: "changed", checkpoints: [...previous] }
  }
  const resolvedDeps: Required<EventEvaluatorDeps> = {
    runGit: deps.runGit ?? ((dir, args) => runGitProcess(dir, args, { timeout: EVENT_DEADLINE_MS })),
    forge: deps.forge ?? forgeRepositoryOpener,
    githubTransport: deps.githubTransport ?? (() => includedCliTransport("gh", "github.com")),
    now: deps.now ?? Date.now,
  }
  const live = AbortSignal.any([...(signal ? [signal] : []), AbortSignal.timeout(EVENT_DEADLINE_MS)])
  const previousMap = new Map(previous.map(item => [item.key, item]))
  const nextCheckpoints: MissionEventCheckpointV3[] = []
  const changes: string[] = []
  const timestamp = resolvedDeps.now()

  try {
    for (const condition of conditions) {
      live.throwIfAborted()
      const key = conditionKey(condition)
      let observed: { fingerprint: string; summary: string }
      if (condition.kind === "files-changed") {
        observed = await readFilesChanged(root, condition.paths, live)
      } else if (condition.kind === "branch-commits") {
        observed = await readBranchCommits(root, condition.ref, condition.directory, resolvedDeps.runGit)
      } else if (condition.kind === "remote-branch-commits") {
        observed = await readRemoteBranch(root, condition, resolvedDeps.forge, live)
      } else {
        observed = await readForgeActivity(root, condition, resolvedDeps, live)
      }
      const prior = previousMap.get(key)
      nextCheckpoints.push({
        key,
        kind: condition.kind,
        fingerprint: observed.fingerprint,
        updatedAt: timestamp,
      })
      if (prior && prior.fingerprint !== observed.fingerprint) {
        changes.push(observed.summary)
      }
    }
  } catch (error) {
    return {
      status: "unread",
      checkpoints: [...previous],
      error: error instanceof Error ? error.message : String(error),
    }
  }

  if (changes.length > 0) {
    return {
      status: "changed",
      checkpoints: nextCheckpoints,
      summary: changes.join("; "),
    }
  }
  return {
    status: "unchanged",
    checkpoints: nextCheckpoints,
  }
}
