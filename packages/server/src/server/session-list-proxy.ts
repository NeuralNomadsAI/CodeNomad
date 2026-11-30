import crypto from "node:crypto"
import path from "node:path"
import type { OpenCodeClient } from "@opencode/client"
import { decodeSessionListScope, type SessionListScope } from "../opencode/compatibility/proxy-locations"
import { readGitStatus } from "../workspaces/git-requirement"

const SESSION_LIST_CONTINUATION_PREFIX = "cn_sl_"
const MAX_CONTINUATION_HANDLES = 4_096

export interface SessionListProxyManager {
  get(id: string): { id: string; path: string } | undefined
  getServiceDirectory?(id: string): string | undefined
  getServiceDirectoryForPath?(id: string, directory: string): Promise<string | undefined>
  getSharedServiceClient(): Promise<OpenCodeClient>
  ownsLocation(id: string, location: { directory: string }, client?: OpenCodeClient, options?: { signal?: AbortSignal }): Promise<boolean>
}

export type SessionListAuth =
  | { status: "invalid" | "foreign" }
  | { status: "allowed"; filter?: SessionListFilter }

interface SessionListFilter {
  projectID: string
  requiresGit: boolean
  directory?: string
}

interface SessionListContinuation extends SessionListFilter {
  workspaceId: string
  nativeCursor: string
}

const ALLOW_PASSTHROUGH: SessionListAuth = { status: "allowed" }

export class SessionListContinuationStore {
  private readonly entries = new Map<string, SessionListContinuation>()
  private readonly key = crypto.randomBytes(32)

  issue(entry: SessionListContinuation): string {
    // Stable within this server and scope so inventory readers can detect loops.
    const identity = JSON.stringify([entry.workspaceId, entry.projectID, entry.directory, entry.requiresGit, entry.nativeCursor])
    const handle = SESSION_LIST_CONTINUATION_PREFIX + crypto.createHmac("sha256", this.key).update(identity).digest("hex").slice(0, 32)
    this.entries.delete(handle)
    if (this.entries.size >= MAX_CONTINUATION_HANDLES) {
      const oldest = this.entries.keys().next().value
      if (oldest !== undefined) this.entries.delete(oldest)
    }
    this.entries.set(handle, entry)
    return handle
  }

  read(handle: string, workspaceId: string): SessionListContinuation | undefined {
    const entry = this.entries.get(handle)
    if (!entry || entry.workspaceId !== workspaceId) return undefined
    this.entries.delete(handle)
    this.entries.set(handle, entry)
    return entry
  }
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value) && !Buffer.isBuffer(value)
}

function isSafeRelativePath(value: string): boolean {
  return value === "" || (!path.posix.isAbsolute(value) && !path.win32.isAbsolute(value) && !value.split(/[\\/]/).includes(".."))
}

async function isExactRootDirectory(
  manager: SessionListProxyManager,
  workspaceId: string,
  directory: string,
  hostRoot: string | undefined,
  serviceRoot: string | undefined,
  signal?: AbortSignal,
): Promise<boolean> {
  if (directory === hostRoot || (serviceRoot !== undefined && directory === serviceRoot)) return true
  if (!manager.getServiceDirectoryForPath) return false
  const resolvedDirectory = await manager.getServiceDirectoryForPath(workspaceId, directory)
  signal?.throwIfAborted()
  if (!resolvedDirectory) return false
  if (serviceRoot !== undefined && resolvedDirectory === serviceRoot) return true
  if (hostRoot !== undefined) {
    const resolvedRoot = await manager.getServiceDirectoryForPath(workspaceId, hostRoot)
    signal?.throwIfAborted()
    if (resolvedRoot !== undefined && resolvedDirectory === resolvedRoot) return true
  }
  return false
}

async function matchesAuthorizedServiceDirectory(
  manager: SessionListProxyManager,
  workspaceId: string,
  directory: string,
  serviceRoot: string | undefined,
  client?: OpenCodeClient,
  signal?: AbortSignal,
): Promise<boolean> {
  if (manager.getServiceDirectoryForPath) {
    const servicePath = await manager.getServiceDirectoryForPath(workspaceId, directory)
    signal?.throwIfAborted()
    return servicePath !== undefined && (servicePath === directory || directory === serviceRoot)
  }
  return directory === directory.trim() && await manager.ownsLocation(workspaceId, { directory }, client, { signal })
}

async function ownsSessionListScope(
  manager: SessionListProxyManager,
  workspaceId: string,
  scope: SessionListScope,
  client?: OpenCodeClient,
  signal?: AbortSignal,
): Promise<"allowed" | "foreign"> {
  signal?.throwIfAborted()
  if (scope.directory) {
    const owned = await manager.ownsLocation(workspaceId, { directory: scope.directory }, client, { signal })
    return owned ? "allowed" : "foreign"
  }
  if (!scope.project) return "foreign"
  const serviceClient = client ?? await manager.getSharedServiceClient()
  signal?.throwIfAborted()
  const project = (await serviceClient.project.list(undefined, { signal })).find((candidate) => candidate.id === scope.project)
  signal?.throwIfAborted()
  if (!project) return "foreign"
  const directory = scope.subpath === undefined
    ? project.canonical
    : /^[A-Za-z]:[\\/]|^\\\\/.test(project.canonical)
      ? path.win32.resolve(project.canonical, scope.subpath)
      : path.posix.resolve(project.canonical, scope.subpath)
  const owned = await manager.ownsLocation(workspaceId, { directory }, client, { signal })
  return owned ? "allowed" : "foreign"
}

async function authorizeNativeCursor(
  nativeCursor: string,
  manager: SessionListProxyManager,
  workspaceId: string,
  serviceRoot: string | undefined,
  client: OpenCodeClient | undefined,
  signal: AbortSignal | undefined,
  getGitStatus: () => Promise<{ available: boolean }>,
  inherited?: SessionListContinuation,
): Promise<SessionListAuth> {
  const scope = decodeSessionListScope(nativeCursor)
  if (!scope) return { status: "invalid" }
  if (scope.directory !== undefined) {
    const isExactRoot = serviceRoot !== undefined && scope.directory === serviceRoot
    const requiresGit = (inherited?.requiresGit ?? false) || !isExactRoot
    if (requiresGit && !(await getGitStatus()).available) return { status: "foreign" }
    signal?.throwIfAborted()
    const exactMatch = await matchesAuthorizedServiceDirectory(manager, workspaceId, scope.directory, serviceRoot, client, signal)
    if (!exactMatch) return { status: "foreign" }
    const projectID = inherited?.projectID ?? scope.project
    return projectID === undefined ? ALLOW_PASSTHROUGH : {
      status: "allowed", filter: { projectID, requiresGit, directory: inherited?.directory ?? scope.directory },
    }
  }
  if (!scope.project || scope.project === "global" || !(await getGitStatus()).available) return { status: "foreign" }
  signal?.throwIfAborted()
  const ownership = await ownsSessionListScope(manager, workspaceId, scope, client, signal)
  if (ownership !== "allowed") return { status: ownership }
  return {
    status: "allowed",
    filter: { projectID: inherited?.projectID ?? scope.project, requiresGit: true, directory: inherited?.directory },
  }
}

export async function authorizeSessionList(
  targetUrl: URL,
  manager: SessionListProxyManager,
  workspaceId: string,
  continuations: SessionListContinuationStore,
  client?: OpenCodeClient,
  signal?: AbortSignal,
  getGitStatus: () => Promise<{ available: boolean }> = readGitStatus,
): Promise<SessionListAuth> {
  const hostRoot = manager.get(workspaceId)?.path
  const serviceRoot = manager.getServiceDirectory?.(workspaceId) ?? hostRoot
  const cursors = targetUrl.searchParams.getAll("cursor")
  if (cursors.length > 1) return { status: "invalid" }
  if (cursors.length === 1) {
    const rawCursor = cursors[0]
    let inherited: SessionListContinuation | undefined
    let nativeCursor = rawCursor
    if (rawCursor.startsWith(SESSION_LIST_CONTINUATION_PREFIX)) {
      inherited = continuations.read(rawCursor, workspaceId)
      if (!inherited) return { status: "foreign" }
      nativeCursor = inherited.nativeCursor
    }
    const auth = await authorizeNativeCursor(nativeCursor, manager, workspaceId, serviceRoot, client, signal, getGitStatus, inherited)
    if (auth.status !== "allowed") return auth
    for (const key of ["directory", "location[directory]", "project", "subpath"]) {
      targetUrl.searchParams.delete(key)
    }
    if (inherited) targetUrl.searchParams.set("cursor", nativeCursor)
    return auth
  }

  const projects = targetUrl.searchParams.getAll("project")
  const subpaths = targetUrl.searchParams.getAll("subpath")
  const directories = targetUrl.searchParams.getAll("directory")
  if (projects.length > 1 || subpaths.length > 1 || directories.length > 1
    || (subpaths.length && !projects.length)) return { status: "invalid" }
  const directory = directories[0]
  if (directory !== undefined && !directory.trim()) return { status: "invalid" }
  if (!projects.length) {
    if (targetUrl.searchParams.has("location[directory]")) return { status: "invalid" }
    if (directory !== undefined) {
      const isExactRoot = await isExactRootDirectory(manager, workspaceId, directory, hostRoot, serviceRoot, signal)
      if (!isExactRoot && !(await getGitStatus()).available) return { status: "foreign" }
    }
    return ALLOW_PASSTHROUGH
  }
  const project = projects[0]
  const subpath = subpaths[0]
  if (!project || (subpath !== undefined && !isSafeRelativePath(subpath))) return { status: "invalid" }
  if (project === "global") {
    // Legacy V1 global-project scans are only permitted with a literal owned
    // `directory` query parameter and no `subpath`.
    if (directory === undefined || subpath !== undefined) return { status: "foreign" }
    const isExactRoot = await isExactRootDirectory(manager, workspaceId, directory, hostRoot, serviceRoot, signal)
    if (!isExactRoot && !(await getGitStatus()).available) return { status: "foreign" }
    signal?.throwIfAborted()
    const ownership = await ownsSessionListScope(manager, workspaceId, { directory }, client, signal)
    return ownership === "allowed"
      ? { status: "allowed", filter: { projectID: "global", requiresGit: !isExactRoot } }
      : { status: ownership }
  }
  const ownership = await ownsSessionListScope(manager, workspaceId, { project, subpath }, client, signal)
  if (ownership !== "allowed") return { status: ownership }
  if (!(await getGitStatus()).available) {
    signal?.throwIfAborted()
    if (directory && !(await isExactRootDirectory(manager, workspaceId, directory, hostRoot, serviceRoot, signal))) {
      return { status: "foreign" }
    }
    // Narrow the initial query, preserving native directory-scoped pagination.
    // Unlike a project cursor this request has no already-established scope.
    if (!serviceRoot) return { status: "foreign" }
    targetUrl.searchParams.delete("project")
    targetUrl.searchParams.delete("subpath")
    targetUrl.searchParams.set("directory", serviceRoot)
    return ALLOW_PASSTHROUGH
  }
  return { status: "allowed", filter: { projectID: project, requiresGit: true } }
}

const INVALID_LIST_RESPONSE = { status: 502, body: { error: "Invalid upstream session list response" } }

export function readFilteredSessionList(args: {
  workspaceId: string
  workspaceManager: SessionListProxyManager
  client?: OpenCodeClient
  continuations: SessionListContinuationStore
  filter: SessionListFilter
  directory: string | null
}) {
  const { workspaceId, workspaceManager, client, continuations } = args
  const filter = { ...args.filter, directory: args.directory ?? args.filter.directory }
  return async (response: Response, signal: AbortSignal) => {
    if (!/^application\/json(?:\s*;|$)/i.test(response.headers.get("content-type") ?? "")) {
      await response.body?.cancel()
      return INVALID_LIST_RESPONSE
    }
    let payload: unknown
    try {
      payload = await response.json()
    } catch {
      return INVALID_LIST_RESPONSE
    }
    signal.throwIfAborted()
    if (!isPlainObject(payload)) return INVALID_LIST_RESPONSE
    if (!response.ok) {
      const tag = payload._tag
      if (typeof payload.message === "string" && !("data" in payload)) {
        if (response.status === 400 && tag === "InvalidCursorError") {
          return { status: 400, body: { _tag: tag, message: "Invalid session list cursor" } }
        }
        if (response.status === 401 && tag === "UnauthorizedError") {
          return { status: 401, body: { _tag: tag, message: "Unauthorized" } }
        }
      }
      return INVALID_LIST_RESPONSE
    }
    if (!Array.isArray(payload.data) || !isPlainObject(payload.cursor)) return INVALID_LIST_RESPONSE
    const cursorKeys = ["previous", "next"] as const
    for (const key of cursorKeys) {
      const value = payload.cursor[key]
      if (value !== undefined && value !== null && (typeof value !== "string" || !decodeSessionListScope(value))) {
        return INVALID_LIST_RESPONSE
      }
    }
    const serviceRoot = workspaceManager.getServiceDirectory?.(workspaceId) ?? workspaceManager.get(workspaceId)?.path
    const ownership = new Map<string, boolean>()
    const data: unknown[] = []
    for (const item of payload.data) {
      if (!isPlainObject(item) || item.projectID !== filter.projectID || !isPlainObject(item.location)) continue
      const { directory } = item.location
      if (typeof directory !== "string" || !directory.trim()) continue
      if (filter.directory !== undefined && directory !== filter.directory) continue
      let owned = ownership.get(directory)
      if (owned === undefined) {
        owned = await matchesAuthorizedServiceDirectory(workspaceManager, workspaceId, directory, serviceRoot, client, signal)
        signal.throwIfAborted()
        ownership.set(directory, owned)
      }
      if (owned) data.push(item)
    }
    const cursor: { next?: string | null; previous?: string | null } = {}
    for (const key of cursorKeys) {
      const nativeCursor = payload.cursor[key]
      if (typeof nativeCursor === "string") cursor[key] = continuations.issue({ workspaceId, nativeCursor, ...filter })
      else if (nativeCursor === null) cursor[key] = null
    }
    return { status: response.status, body: { data, cursor } }
  }
}
