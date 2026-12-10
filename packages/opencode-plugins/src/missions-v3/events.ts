import { createHash } from "node:crypto"
import type { Stats } from "node:fs"
import fs from "node:fs/promises"
import path from "node:path"
import { forgeRepositoryOpener, type ForgeRepositoryOpener } from "../forge/open-repository"
import { includedCliTransport, type ForgeTransport } from "../forge/transport"
import { runGitProcess } from "../workspaces/git-process"
import { readForgeEvents } from "./forge-activity"
import {
  stableToken,
  type MissionEventCheckpointV3,
  type MissionEventConditionV3,
} from "./schema"

const EVENT_DEADLINE_MS = 15_000
const MAX_LOCAL_FILE_BYTES = 4 * 1024 * 1024
const FORGE_PAGE_SIZE = 25
const REPO_SLUG_RE = /^[A-Za-z0-9._-]+(?:\/[A-Za-z0-9._-]+)+$/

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

function isWithinRoot(rootReal: string, candidateReal: string): boolean {
  const base = process.platform === "win32" ? rootReal.toLowerCase() : rootReal
  const candidate = process.platform === "win32" ? candidateReal.toLowerCase() : candidateReal
  if (candidate === base) return true
  const prefix = base.endsWith(path.sep) ? base : `${base}${path.sep}`
  return candidate.startsWith(prefix)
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
  if (!isWithinRoot(rootResolved, resolved)) {
    throw new Error(`Path escapes project root: ${relative}`)
  }
  return resolved
}

async function resolveSafeEntry(
  root: string,
  rootReal: string,
  relative: string,
  expected: "file" | "dir",
): Promise<{ abs: string; stat: Stats } | null> {
  const abs = safeRelativeFilePath(root, relative)
  const parts = relative.split("/")
  let cur = path.resolve(root)
  let leafStat: Stats | undefined
  for (let i = 0; i < parts.length; i++) {
    cur = path.join(cur, parts[i]!)
    let stat: Stats
    try {
      stat = await fs.lstat(cur)
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") {
        if (expected === "file") return null
        throw new Error(`Directory not found: ${relative}`)
      }
      throw error
    }
    if (stat.isSymbolicLink()) {
      throw new Error(`Symlink path rejected: ${relative}`)
    }
    const isLeaf = i === parts.length - 1
    if (!isLeaf) {
      if (!stat.isDirectory()) throw new Error(`Unsupported path segment: ${relative}`)
    } else {
      if (expected === "file" && !stat.isFile()) throw new Error(`Unsupported file entry: ${relative}`)
      if (expected === "dir" && !stat.isDirectory()) throw new Error(`Unsupported directory entry: ${relative}`)
      leafStat = stat
    }
  }
  const absReal = await fs.realpath(abs)
  if (!isWithinRoot(rootReal, absReal)) {
    throw new Error(`Path escapes project root: ${relative}`)
  }
  return { abs: absReal, stat: leafStat! }
}

function validateRepoSlug(repo: string): string {
  if (!REPO_SLUG_RE.test(repo) || repo.split("/").some(seg => seg === "." || seg === "..")) {
    throw new Error(`Invalid repository slug: ${repo}`)
  }
  return repo
}

function assertForgeMatches(
  actual: { readonly provider: string; readonly host: string },
  expected: { readonly provider: string; readonly host: string },
): void {
  if (actual.provider !== expected.provider || actual.host.toLowerCase() !== expected.host.toLowerCase()) {
    throw new Error(
      `Forge mismatch: workspace remote is ${actual.provider}@${actual.host}, expected ${expected.provider}@${expected.host}`,
    )
  }
}

async function readFilesChanged(
  root: string,
  paths: readonly string[],
  signal: AbortSignal,
): Promise<{ fingerprint: string; summary: string }> {
  const rootReal = await fs.realpath(root)
  let totalBytes = 0
  const digests: Array<{ path: string; digest: string | null }> = []
  for (const rel of [...paths].sort()) {
    signal.throwIfAborted()
    const resolved = await resolveSafeEntry(root, rootReal, rel, "file")
    if (!resolved) {
      digests.push({ path: rel, digest: null })
      continue
    }
    totalBytes += resolved.stat.size
    if (totalBytes > MAX_LOCAL_FILE_BYTES) {
      throw new Error("Monitored files exceed size bound")
    }
    const bytes = await fs.readFile(resolved.abs)
    digests.push({ path: rel, digest: sha256(bytes) })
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
  if (!ref || ref.startsWith("-") || /[\x00-\x1f\x7f\s]/.test(ref)) {
    throw new Error(`Invalid git ref: ${ref}`)
  }
  let targetDir = path.resolve(root)
  if (directory !== undefined && path.isAbsolute(directory)) {
    // v2 stored the absolute location of the monitored checkout.
    if (path.relative(targetDir, directory) !== "") throw new Error("Branch observation moved to another checkout")
  } else if (directory !== undefined) {
    safeRelativeFilePath(root, directory)
    const rootReal = await fs.realpath(root)
    const resolved = await resolveSafeEntry(root, rootReal, directory, "dir")
    targetDir = resolved!.abs
  }
  const oid = (await runGit(targetDir, ["rev-parse", "--verify", "--end-of-options", ref])).trim()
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
  const repoSlug = validateRepoSlug(condition.repository)
  if (!condition.ref || condition.ref.startsWith("-") || /[\x00-\x1f\x7f\s]/.test(condition.ref)) {
    throw new Error(`Invalid remote branch ref: ${condition.ref}`)
  }
  const conn = await forge.openRepository(root, false, signal)
  if (conn.status !== "ok") throw new Error(`Forge unavailable: ${conn.reason}`)
  assertForgeMatches(conn.repository, condition)
  const branch = condition.ref.replace(/^refs\/heads\//, "")
  if (!branch || branch === "." || branch === "..") {
    throw new Error(`Invalid remote branch ref: ${condition.ref}`)
  }
  const encoded = encodeURIComponent(branch)
  const endpoint = condition.provider === "gitlab"
    ? `projects/${encodeURIComponent(repoSlug)}/repository/branches/${encoded}`
    : `repos/${repoSlug}/branches/${encoded}`
  const response = await conn.transport.request(endpoint, signal)
  if (response.status !== 200) throw new Error(`Remote branch request failed (${response.status})`)
  const body = JSON.parse(response.body) as { commit?: { sha?: string; id?: string } }
  const oid = body.commit?.sha ?? body.commit?.id
  if (!oid) throw new Error("Remote branch response missing commit SHA")
  return {
    fingerprint: oid,
    summary: `Remote branch ${repoSlug}:${branch} at ${oid.slice(0, 10)}`,
  }
}

function filterForgeItems(
  raw: unknown,
  options: { readonly author?: string; readonly excludePullRequests?: boolean },
): unknown {
  if (!Array.isArray(raw)) return raw
  const wantAuthor = options.author?.trim().toLowerCase()
  return raw.filter(item => {
    if (!item || typeof item !== "object") return false
    const rec = item as Record<string, unknown>
    if (options.excludePullRequests && "pull_request" in rec && rec.pull_request != null) {
      return false
    }
    if (wantAuthor) {
      const user = rec.user as Record<string, unknown> | undefined
      const author = rec.author as Record<string, unknown> | undefined
      const login = String(user?.login ?? author?.login ?? author?.username ?? "").toLowerCase()
      if (login !== wantAuthor) return false
    }
    return true
  })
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
  previous?: MissionEventCheckpointV3,
): Promise<{ fingerprint: string; summary: string; data?: MissionEventCheckpointV3["data"]; changed?: boolean }> {
  let transport: ForgeTransport
  let endpoint: string
  let filterOpts: { author?: string; excludePullRequests?: boolean } = {}
  if (condition.kind === "repository-activity") {
    const repoSlug = validateRepoSlug(condition.repository)
    const conn = await deps.forge.openRepository(root, false, signal)
    if (conn.status !== "ok") throw new Error(`Forge unavailable: ${conn.reason}`)
    assertForgeMatches(conn.repository, condition)
    if ("event" in condition) {
      if (conn.repository.path !== repoSlug) throw new Error("Repository event source changed")
      return readForgeEvents(conn.transport, condition, previous, signal)
    }
    transport = conn.transport
    const repo = condition.provider === "gitlab" ? encodeURIComponent(repoSlug) : repoSlug
    const prefix = condition.provider === "gitlab" ? `projects/${repo}` : `repos/${repo}`
    const query = new URLSearchParams({ per_page: String(FORGE_PAGE_SIZE) })
    if (condition.activity === "releases") {
      endpoint = `${prefix}/releases?${query.toString()}`
    } else if (condition.activity === "pull-requests") {
      if (condition.provider === "gitlab") {
        if (condition.author) query.set("author_username", condition.author)
        endpoint = `${prefix}/merge_requests?${query.toString()}`
      } else {
        query.set("state", "all")
        endpoint = `${prefix}/pulls?${query.toString()}`
      }
    } else {
      query.set("state", "all")
      if (condition.author) {
        query.set(condition.provider === "gitlab" ? "author_username" : "creator", condition.author)
      }
      endpoint = `${prefix}/issues?${query.toString()}`
    }
    if (condition.author) filterOpts = { author: condition.author }
  } else {
    transport = deps.githubTransport()
    const repo = condition.repository ? validateRepoSlug(condition.repository) : undefined
    if (condition.kind === "github-notification") {
      endpoint = repo
        ? `repos/${repo}/notifications?all=true&per_page=${FORGE_PAGE_SIZE}`
        : `notifications?all=true&per_page=${FORGE_PAGE_SIZE}`
    } else if (condition.kind === "github-security-alert") {
      if (!repo) throw new Error("github-security-alert requires repository")
      endpoint = `repos/${repo}/dependabot/alerts?per_page=${FORGE_PAGE_SIZE}`
    } else if (condition.kind === "github-pull-request") {
      if (!repo) throw new Error("github-pull-request requires repository")
      const query = new URLSearchParams({
        state: "all",
        sort: "created",
        direction: "desc",
        per_page: String(FORGE_PAGE_SIZE),
      })
      endpoint = `repos/${repo}/pulls?${query.toString()}`
      if (condition.author) filterOpts = { author: condition.author }
    } else {
      if (!repo) throw new Error(`${condition.kind} requires repository`)
      const query = new URLSearchParams({
        state: "all",
        sort: "created",
        direction: "desc",
        per_page: String(FORGE_PAGE_SIZE),
      })
      if (condition.author) query.set("creator", condition.author)
      endpoint = `repos/${repo}/issues?${query.toString()}`
      filterOpts = {
        ...(condition.author ? { author: condition.author } : {}),
        excludePullRequests: true,
      }
    }
  }
  const response = await transport.request(endpoint, signal)
  if (response.status !== 200) throw new Error(`Forge activity request failed (${response.status})`)
  const parsed = filterForgeItems(JSON.parse(response.body), filterOpts)
  const tokens = summarizeForgeItems(parsed)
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
      const prior = previousMap.get(key)
      let observed: { fingerprint: string; summary: string; data?: MissionEventCheckpointV3["data"]; changed?: boolean }
      if (condition.kind === "files-changed") {
        observed = await readFilesChanged(root, condition.paths, live)
      } else if (condition.kind === "branch-commits") {
        observed = await readBranchCommits(root, condition.ref, condition.directory, resolvedDeps.runGit)
      } else if (condition.kind === "remote-branch-commits") {
        observed = await readRemoteBranch(root, condition, resolvedDeps.forge, live)
      } else {
        observed = await readForgeActivity(root, condition, resolvedDeps, live, prior)
      }
      nextCheckpoints.push({
        key,
        kind: condition.kind,
        fingerprint: observed.fingerprint,
        updatedAt: timestamp,
        ...(observed.data === undefined ? {} : { data: observed.data }),
      })
      if (observed.changed ?? (prior && prior.fingerprint !== observed.fingerprint)) {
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
