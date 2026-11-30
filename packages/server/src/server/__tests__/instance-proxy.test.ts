import assert from "node:assert/strict"
import { afterEach, describe, it } from "node:test"
import { Readable } from "node:stream"
import http from "node:http"
import Fastify, { type FastifyInstance } from "fastify"
import replyFrom from "@fastify/reply-from"
import { OpenCode, isFormAlreadySettledError, isPermissionNotFoundError, isSessionNotFoundError, type OpenCodeClient, type SessionInfo } from "@opencode/client"
import type { Logger } from "../../logger"
import { redactSecrets, registerInstanceProxyRoutes, type InstanceProxyWorkspaceManager } from "../http-server"
import { SessionCleanupFence } from "../session-cleanup-fence"
import { WorktreeDeletionFence } from "../../workspaces/worktree-session-evacuation"
import { createRuntimeFetch } from "../../opencode/compatibility/transport"
import { PROMPT_INLINE_FILE_LIMITS } from "../../api-types"
import { SESSION_LOCATED_ELSEWHERE_REASON, SESSION_PLACEMENT_HEADER } from "../../opencode/session-access-contract"
import { observePendingDiscovery, PENDING_RECONCILIATION_HEADER, PENDING_DISCOVERY_DEFERRED } from "../../workspaces/pending-discovery"

const apps: FastifyInstance[] = []
afterEach(async () => Promise.all(apps.splice(0).map((app) => app.close())))

const cursor = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url")

function logger(): Logger {
  const value = { debug() {}, trace() {}, error() {}, isLevelEnabled() { return false } }
  return value as unknown as Logger
}

async function harness(
  sessionDirectory = "/repo/worktree",
  activeSessions: Record<string, { type: "running" }> = {},
  sessionLocations: Record<string, string | Error> = {},
  workspacePath = "/repo",
  serviceDirectory = workspacePath,
  pathMappings: Record<string, string> = {},
  ptyDirectories: Record<string, string | Error> = {},
  shellDirectories: Record<string, string | Error> = {},
  directoryMappings: Record<string, string> = {},
  shellSessions: Record<string, string> = {},
  readGitStatus?: () => Promise<{ available: boolean }>,
) {
  const upstream = Fastify({ bodyLimit: PROMPT_INLINE_FILE_LIMITS.maxRequestBodyBytes })
  apps.push(upstream)
  let requests = 0
  let lastUpstreamUrl = ""
  let releaseDelayedUpstream: (() => void) | undefined
  let markDelayedUpstreamStarted!: () => void
  const delayedUpstreamStarted = new Promise<void>((resolve) => { markDelayedUpstreamStarted = resolve })
  upstream.all("/*", async (request, reply) => {
    requests++
    lastUpstreamUrl = request.url
    if (request.headers["x-test-delay-upstream-body"] === "1") {
      let started = false
      const stream = new Readable({
        read() {
          if (started) return
          started = true
          this.push('{"started":')
          markDelayedUpstreamStarted()
          releaseDelayedUpstream = () => {
            this.push("true}")
            this.push(null)
          }
        },
      })
      return reply.type("application/json").send(stream)
    }
    if (request.headers["x-test-delay-upstream"] === "1") {
      markDelayedUpstreamStarted()
      await new Promise<void>((resolve) => { releaseDelayedUpstream = resolve })
    }
    if (request.headers["x-test-message-list"] === "1") {
      const uri = `data:image/png;base64,${"A".repeat(64 * 1024)}`
      return { data: [{ id: "msg_1", type: "assistant", content: [{ type: "tool", id: "call", name: "read",
        state: { status: "completed", content: [{ type: "file", mime: "image/png", uri }] } }] }], cursor: {},
        forwarded: request.headers["x-codenomad-media"] ?? null }
    }
    const sessionPages = request.headers["x-test-session-pages"]
    if (sessionPages === "malformed") return reply.type("application/json").send('{"data": foreign')
    if (sessionPages === "text") return reply.type("text/plain").send("foreign")
    if (sessionPages === "array") return [{ id: "foreign" }]
    if (sessionPages === "no-cursor") return { data: [{ id: "foreign" }] }
    if (sessionPages === "bad-cursor") return { data: [], cursor: { next: "foreign" } }
    if (sessionPages === "error") return reply.code(400).send({ _tag: "InvalidCursorError", message: "foreign", data: ["foreign"] })
    if (sessionPages === "native-error") return reply.code(400).send({ _tag: "InvalidCursorError", message: "foreign" })
    if (sessionPages === "alias") {
      return { data: [
        { id: "owned-alias", projectID: "owned-project", location: { directory: "/checkout-alias" } },
        { id: "foreign-clone", projectID: "owned-project", location: { directory: "/other" } },
      ], cursor: {} }
    }
    if (sessionPages === "1") {
      const reqUrl = new URL(request.raw.url ?? "/api/session", "http://127.0.0.1")
      const rows = [
        { id: "ses_owned_global_1", projectID: "global", location: { directory: "/srv/repo" } },
        { id: "ses_owned_project_1", projectID: "owned-project", location: { directory: "/srv/repo" } },
        { id: "ses_foreign_global_1", projectID: "global", location: { directory: "/other" } },
        { id: "ses_foreign_clone_1", projectID: "owned-project", location: { directory: "/other" } },
        { id: "ses_owned_global_2", projectID: "global", location: { directory: "/srv/repo" } },
        { id: "ses_owned_project_2", projectID: "owned-project", location: { directory: "/srv/worktree" } },
      ]
      const limit = Number(reqUrl.searchParams.get("limit") ?? "20")
      const rawCursor = reqUrl.searchParams.get("cursor")
      const parsed = rawCursor ? JSON.parse(Buffer.from(rawCursor, "base64url").toString("utf8")) as {
        project?: string; directory?: string; anchor: { id: string; direction: "previous" | "next" }
      } : undefined
      const project = parsed ? parsed.project : reqUrl.searchParams.get("project")
      const directory = parsed ? parsed.directory : reqUrl.searchParams.get("directory")
      const filtered = rows.filter(row => (!project || row.projectID === project) && (!directory || row.location.directory === directory))
      const anchor = parsed ? filtered.findIndex(row => row.id === parsed.anchor.id) : -1
      const page = parsed?.anchor.direction === "previous"
        ? filtered.slice(Math.max(0, anchor - limit), Math.max(0, anchor))
        : filtered.slice(anchor + 1, anchor + 1 + limit)
      // Native directory cursors drop `project` and nonempty pages give both anchors.
      const makeCursor = (row: typeof rows[number] | undefined, direction: "previous" | "next") => row
        ? cursor({ ...(directory ? { directory } : { project }), anchor: { id: row.id, time: 1, direction } })
        : null
      return { data: page, cursor: { previous: makeCursor(page[0], "previous"), next: makeCursor(page.at(-1), "next") } }
    }
    reply.header("set-cookie", "upstream_session=secret; Path=/")
    reply.header("www-authenticate", 'Basic realm="OpenCode"')
    reply.header("proxy-authenticate", 'Basic realm="OpenCode proxy"')
    if (request.headers["x-test-challenge"] === "1") reply.code(401)
    if (request.headers["x-test-unavailable"] === "1") reply.code(503)
    return { url: request.raw.url, body: request.body, headers: request.headers }
  })
  await upstream.listen({ host: "127.0.0.1", port: 0 })
  const address = upstream.server.address()
  assert.ok(address && typeof address === "object")

  const owned = new Set([workspacePath, serviceDirectory, "/repo", "/repo/worktree", ...Object.keys(directoryMappings), ...Object.values(directoryMappings)])
  const sessionGets: string[] = []
  const pathOwnershipChecks: string[] = []
  const servicePathCalls: string[] = []
  let invalidations = 0
  const client = {
    permission: { get: async ({ sessionID, requestID }: { sessionID: string; requestID: string }) => ({ id: requestID, sessionID, action: "read", resources: [] }) },
    project: {
      list: async () => [
        { id: "owned-project", canonical: serviceDirectory, time: { created: 1, updated: 1 }, sandboxes: [sessionDirectory, "/other"] },
        { id: "foreign-project", canonical: "/other", time: { created: 1, updated: 1 }, sandboxes: [] },
        { id: "global", canonical: "/", time: { created: 1, updated: 1 }, sandboxes: [] },
      ],
    },
    session: {
      environment: async () => {},
      get: async ({ sessionID }: { sessionID: string }) => {
        sessionGets.push(sessionID)
        const location = sessionLocations[sessionID] ?? sessionDirectory
        if (location instanceof Error) throw location
        return { id: sessionID, location: { directory: location } } as SessionInfo
      },
      active: async () => activeSessions,
    },
    pty: {
      list: async () => ({
        location: { directory: serviceDirectory, project: { id: "project", directory: serviceDirectory, canonical: serviceDirectory } },
        data: Object.entries(ptyDirectories).filter((entry): entry is [string, string] => typeof entry[1] === "string").map(([id, cwd]) => ({
          id, title: id, command: "npm", args: ["run", "dev"], cwd, status: "running" as const, pid: 42,
        })),
      }),
      get: async ({ ptyID }: { ptyID: string }) => {
        const cwd = ptyDirectories[ptyID] ?? sessionDirectory
        if (cwd instanceof Error) throw cwd
        return { data: { id: ptyID, title: ptyID, command: "npm", args: ["run", "dev"], cwd, status: "running", pid: 42 } }
      },
    },
    shell: {
      list: async () => ({
        location: { directory: serviceDirectory, project: { id: "project", directory: serviceDirectory, canonical: serviceDirectory } },
        data: Object.entries(shellDirectories).filter((entry): entry is [string, string] => typeof entry[1] === "string").map(([id, cwd]) => ({
          id, command: "npm run dev", cwd, shell: "sh", file: "/tmp/output", status: "running" as const, pid: 42, metadata: {}, time: { started: 1 },
        })),
      }),
      get: async ({ id }: { id: string }) => {
        const cwd = shellDirectories[id] ?? sessionDirectory
        if (cwd instanceof Error) throw cwd
        return { data: { id, command: "npm run dev", cwd, shell: "sh", file: "/tmp/output", status: "running", pid: 42,
          metadata: shellSessions[id] ? { sessionID: shellSessions[id] } : {}, time: { started: 1 } } }
      },
    },
  } as unknown as OpenCodeClient
  const workspace = { id: "workspace", path: workspacePath } as never
  const manager: InstanceProxyWorkspaceManager = {
    get: () => workspace,
    getSharedServiceEndpoint: async () => ({ url: `http://127.0.0.1:${address.port}` }),
    getSharedServiceConnection: async () => ({
      endpoint: { url: `http://127.0.0.1:${address.port}` }, client,
      fetch: createRuntimeFetch({ url: `http://127.0.0.1:${address.port}` }),
      assertCurrent: () => {}, invalidate: () => { invalidations += 1 },
      profile: async () => "modern",
    }),
    invalidateSharedServiceConnection: () => { invalidations += 1 },
    getInstanceAuthorizationHeader: () => "Basic internal-secret",
    getServiceDirectory: () => serviceDirectory,
    getServiceDirectoryForPath: async (_id, directory) => directory === workspacePath
      ? serviceDirectory
      : owned.has(directory) ? directoryMappings[directory] ?? directory : undefined,
    getWorktreeIdentityForPath: async (_id, directory) => {
      const canonical = directory === workspacePath ? serviceDirectory : directoryMappings[directory] ?? directory
      if (!owned.has(directory)) return undefined
      return canonical.includes("/worktree") ? "workspace:worktree" : "workspace:root"
    },
    getServicePathForPath: async (_id, candidate) => {
      assert.ok(pathOwnershipChecks.includes(candidate), "path must be ownership-checked before translation")
      servicePathCalls.push(candidate)
      return pathMappings[candidate] ?? candidate
    },
    getSharedServiceClient: async () => client,
    getSessionEnvironment: async () => ({}),
    ownsLocation: async (_id, location) => owned.has(location.directory)
      && location.workspaceID === undefined,
    ownsDirectory: async (_id, directory) => owned.has(directory),
    ownsPath: async (_id, candidate) => {
      pathOwnershipChecks.push(candidate)
      return candidate === "/repo" || candidate.startsWith("/repo/") || candidate in pathMappings
    },
  }
  const app = Fastify()
  const worktreeDeletionFence = new WorktreeDeletionFence()
  const sessionCleanup = new SessionCleanupFence()
  apps.push(app)
  await app.register(replyFrom)
  registerInstanceProxyRoutes(app, { workspaceManager: manager, logger: logger(), worktreeDeletionFence, sessionCleanup, readGitStatus })
  await app.ready()
  return {
    app,
    manager,
    servicePathCalls,
    sessionGets,
    worktreeDeletionFence,
    sessionCleanup,
    requestCount: () => requests,
    lastUpstreamUrl: () => new URL(lastUpstreamUrl, "http://127.0.0.1"),
    delayedUpstreamStarted,
    releaseDelayedUpstream: () => releaseDelayedUpstream?.(),
    invalidationCount: () => invalidations,
  }
}

describe("instance proxy location enforcement", () => {
  it("drains native settlement after the downstream disconnects mid-response", { timeout: 10_000 }, async () => {
    const { app, sessionCleanup, releaseDelayedUpstream } = await harness()
    const base = await app.listen({ host: "127.0.0.1", port: 0 })
    let closed!: () => void, released!: () => void
    const downstreamClosed = new Promise<void>(resolve => { closed = resolve })
    const nativeSettled = new Promise<void>(resolve => { released = resolve })
    app.server.on("request", (_request, response) => response.once("close", closed))
    const enter = sessionCleanup.enterMutation.bind(sessionCleanup)
    sessionCleanup.enterMutation = id => {
      const release = enter(id)
      return release && (() => { release(); released() })
    }
    const request = http.request(`${base}/workspaces/workspace/instance/api/session/ses_thread/prompt`, {
      method: "POST", headers: { "x-test-delay-upstream-body": "1", "content-type": "application/json", "content-length": "2" },
    })
    const fragment = new Promise<string>((resolve, reject) => {
      request.on("error", reject)
      request.on("response", response => {
        response.on("error", () => {})
        response.once("data", chunk => resolve(String(chunk)))
      })
    })
    request.end("{}")
    try {
      assert.equal(await fragment, '{"started":')
      request.destroy()
      await downstreamClosed
      assert.equal(sessionCleanup.enterCleanup("ses_thread"), undefined)
    } finally { releaseDelayedUpstream() }
    await nativeSettled
    assert.equal(sessionCleanup.hasUncertain("ses_thread"), false)
    const release = sessionCleanup.enterCleanup("ses_thread")
    assert.ok(release)
    release()
  })
  it("disconnecting after native prompt dispatch leaves the cleanup reservation until native settlement", { timeout: 10_000 }, async () => {
    const { app, sessionCleanup, delayedUpstreamStarted, releaseDelayedUpstream, requestCount } = await harness()
    let disconnected!: () => void
    const closed = new Promise<void>(resolve => { disconnected = resolve })
    app.server.on("request", (request, response) => {
      if (request.headers["x-test-delay-upstream"] === "1") response.once("close", disconnected)
    })
    const address = await app.listen({ host: "127.0.0.1", port: 0 })
    const url = "/workspaces/workspace/instance/api/session/ses_thread/prompt"
    const request = http.request(address + url, { method: "POST", headers: {
      "x-test-delay-upstream": "1", "content-type": "application/json", "content-length": "2",
    } })
    request.on("error", () => {})
    request.end("{}")
    let settled!: () => void
    const nativeSettled = new Promise<void>(resolve => { settled = resolve })
    const open = sessionCleanup.enterMutation.bind(sessionCleanup)
    // Install before request admission, observing its reservation release only.
    sessionCleanup.enterMutation = id => {
      const release = open(id)
      return release && (() => { release(); settled() })
    }
    try {
      await delayedUpstreamStarted
      request.destroy()
      await closed
      assert.equal(sessionCleanup.enterCleanup("ses_thread"), undefined)
      assert.equal(requestCount(), 1)
    } finally { releaseDelayedUpstream() }
    await nativeSettled
    const release = sessionCleanup.enterCleanup("ses_thread")
    assert.ok(release)
    release()
  })

  it("holds the cleanup fence across a real forwarded prompt and refuses a new prompt while cleaning", async () => {
    const { app, sessionCleanup, requestCount, delayedUpstreamStarted, releaseDelayedUpstream } = await harness()
    const url = "/workspaces/workspace/instance/api/session/ses_thread/prompt"
    const release = sessionCleanup.enterCleanup("ses_thread")!
    assert.equal((await app.inject({ method: "POST", url, payload: {} })).statusCode, 409)
    assert.equal(requestCount(), 0)
    release()
    const pending = app.inject({ method: "POST", url, payload: {}, headers: { "x-test-delay-upstream": "1" } }).then(response => response)
    try {
      await delayedUpstreamStarted
      assert.equal(sessionCleanup.enterCleanup("ses_thread"), undefined)
    } finally { releaseDelayedUpstream() }
    assert.equal((await pending).statusCode, 200)
    const after = sessionCleanup.enterCleanup("ses_thread")
    assert.ok(after)
    after()
  })
  it("defers legacy pending lists before slow ownership, rechecks at forwarding, and admits only authorized settlement reconciliation", async () => {
    const { app, manager, requestCount } = await harness()
    const connection = (await manager.getSharedServiceConnection!("workspace"))!
    manager.getSharedServiceConnection = async () => connection
    const compact = (phase: "started" | "ended", seq: number) => observePendingDiscovery(connection, {
      id: `compact-${seq}`, created: seq, type: `session.compaction.${phase}`,
      durable: { aggregateID: "unknown", seq, version: 1 },
      data: { sessionID: "unknown", reason: "auto", text: "summary" },
    } as any)
    const owns = manager.ownsDirectory
    let ownership = 0
    manager.ownsDirectory = async (...args) => { ownership++; return owns(...args) }
    compact("started", 1)
    for (const path of ["permission/request", "form"]) {
      const response = await app.inject({ url: `/workspaces/workspace/instance/api/${path}?location[directory]=/repo/worktree` })
      assert.equal(response.statusCode, 503)
      assert.equal(response.headers["retry-after"], "30")
      assert.equal(response.json().error, PENDING_DISCOVERY_DEFERRED)
    }
    assert.equal(ownership, 0)
    assert.equal(requestCount(), 0)
    // A browser assertion alone never bypasses early admission.
    const headers = { [PENDING_RECONCILIATION_HEADER]: "1" }
    assert.equal((await app.inject({ url: "/workspaces/workspace/instance/api/form?location[directory]=/repo/worktree", headers })).statusCode, 503)
    // Mutations remain authorized and forwarded once; their attempted directory
    // grants a short, exact, workspace-bound read-only reconciliation exception.
    assert.equal((await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session/owned/permission/p/reply", payload: { decision: "once" } })).statusCode, 200)
    const reconciled = await app.inject({ url: "/workspaces/workspace/instance/api/form?location[directory]=/repo/worktree", headers })
    assert.equal(reconciled.statusCode, 200)
    assert.equal(reconciled.json().headers[PENDING_RECONCILIATION_HEADER], undefined)
    assert.equal((await app.inject({ url: "/workspaces/workspace/instance/api/form?location[directory]=/repo/worktree&directory=/repo", headers })).statusCode, 503)
    assert.equal((await app.inject({ url: "/workspaces/workspace/instance/api/form?location[directory]=/other", headers })).statusCode, 503)
    compact("ended", 2)
    const prior = requestCount()
    manager.ownsDirectory = async (...args) => { compact("started", 3); return owns(...args) }
    assert.equal((await app.inject({ url: "/workspaces/workspace/instance/api/form?location[directory]=/repo" })).statusCode, 503)
    assert.equal(requestCount(), prior, "mid-authorization compaction cannot admit the pending list upstream")
  })
  it("preserves both native resume options and refuses invalid interruption queries without forwarding", async () => {
    const { app, manager, requestCount } = await harness()
    const get = manager.get
    manager.get = id => ({ ...get(id)! })
    const url = "/workspaces/workspace/instance/api/session/owned/interrupt"
    for (const query of ["", "?resume=false", "?resume=true"]) {
      const response = await app.inject({ method: "POST", url: url + query })
      assert.equal(response.statusCode, 200)
      assert.equal(response.json().url, "/api/session/owned/interrupt" + query)
    }
    for (const query of ["?resume=no", "?resume=false&resume=true"]) {
      assert.equal((await app.inject({ method: "POST", url: url + query })).statusCode, 400)
    }
    assert.equal(requestCount(), 3)
  })
  it("refuses a control after the captured workspace occurrence is retired", async () => {
    const { app, manager, requestCount } = await harness()
    const connection = (await manager.getSharedServiceConnection!("workspace"))!
    manager.getSharedServiceConnection = async () => connection
    const occurrence = new AbortController()
    manager.captureWorkspaceOperation = () => ({ signal: occurrence.signal, current: () => {
      occurrence.signal.throwIfAborted()
      return true
    } })
    const getPermission = connection.client.permission.get
    connection.client.permission.get = async (...args) => {
      occurrence.abort()
      return getPermission(...args)
    }
    const response = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session/owned/permission/p/reply",
      payload: { decision: "once" } })
    assert.equal(response.statusCode, 403)
    assert.equal(requestCount(), 0)
  })
  it("preserves SDK errors for stale controls and permits only their owned reconciliation during compaction", async () => {
    const { app, manager, requestCount } = await harness()
    const connection = (await manager.getSharedServiceConnection!("workspace"))!
    connection.client.permission.get = async () => { throw { _tag: "PermissionNotFoundError" } }
    connection.client.session.form = {
      get: async () => ({ id: "q", sessionID: "owned", state: { status: "answered" } }),
    } as unknown as OpenCodeClient["session"]["form"]
    const client = OpenCode.make({ baseUrl: "http://localhost/workspaces/workspace/instance/", fetch: async (input, init) => {
      const url = new URL(input as URL)
      const response = await app.inject({ method: init?.method as "POST" | "DELETE", url: url.pathname + url.search,
        headers: Object.fromEntries(new Headers(init?.headers)), payload: init?.body as string | undefined })
      return new Response(response.body, { status: response.statusCode, headers: { "content-type": "application/json" } })
    } })
    const headers = { [PENDING_RECONCILIATION_HEADER]: "1" }
    const list = (directory: string) => app.inject({ url: `/workspaces/workspace/instance/api/form?location[directory]=${directory}`, headers })
    const permission = () => client.permission.reply({ sessionID: "owned", requestID: "p", decision: "once" })
    const form = () => client.session.form.cancel({ sessionID: "owned", formID: "q" })
    const typedPermission = (error: unknown) => isPermissionNotFoundError(error) && Boolean(error.message)
    for (const [send, typed] of [[permission, typedPermission],
      [form, (error: unknown) => isFormAlreadySettledError(error) && Boolean(error.message)]] as const) {
      const fresh = { ...connection }
      manager.getSharedServiceConnection = async () => fresh
      observePendingDiscovery(fresh, {
        id: "compaction", created: 1, type: "session.compaction.started",
        durable: { aggregateID: "owned", seq: 1, version: 1 },
        data: { sessionID: "owned", reason: "auto", text: "summary" },
      } as any)
      assert.equal((await list("/repo/worktree")).statusCode, 503)
      const before = requestCount()
      await assert.rejects(send(), typed)
      assert.equal(requestCount(), before)
      assert.equal((await list("/repo/worktree")).statusCode, 200)
      assert.equal((await list("/repo")).statusCode, 503)
    }
    const getSession = connection.client.session.get
    connection.client.permission.get = async () => {
      connection.client.session.get = async () => { throw new Error("Session reread unavailable") }
      throw { _tag: "PermissionNotFoundError" }
    }
    try { await assert.rejects(permission(), typedPermission) }
    finally { connection.client.session.get = getSession }
  })
  it("rejects native parent creation even when the claimed location is owned", async () => {
    const { app, sessionGets, requestCount } = await harness()
    for (const parentID of ["foreign-parent", "owned-parent", null, "", 42]) {
      const response = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session",
        payload: { parentID, location: { directory: "/repo" } } })
      assert.equal(response.statusCode, 403)
    }
    assert.equal(requestCount(), 0)
    assert.deepEqual(sessionGets, [])
    for (const contentType of ["text/plain", "application/octet-stream", "application/problem+json"]) {
      const opaque = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session",
        headers: { "content-type": contentType }, payload: JSON.stringify({ parentID: "foreign-parent", location: { directory: "/repo" } }) })
      assert.equal(opaque.statusCode, 400)
    }
    assert.equal(requestCount(), 0)
    const root = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session",
      payload: { title: "Owned root", location: { directory: "/repo" } } })
    assert.equal(root.statusCode, 200)
    assert.equal(requestCount(), 1)
    assert.deepEqual(root.json().body, { title: "Owned root", location: { directory: "/repo" } })
  })

  it("admits only owned external integration connection requests", async () => {
    const { app, requestCount } = await harness()
    const url = "/workspaces/workspace/instance/api/integration/azure/connect/external"
    const payload = { methodID: "azure-cli", answer: { resource: "fixture-only" } }
    const response = await app.inject({ method: "POST", url: `${url}?location[directory]=/repo/worktree`, payload })
    assert.equal(response.statusCode, 200)
    assert.deepEqual(response.json().body, payload)
    assert.equal(response.json().headers.authorization, "Basic internal-secret")
    assert.equal((await app.inject({ method: "POST", url: `${url}?location[directory]=/other`, payload })).statusCode, 403)
    assert.equal((await app.inject({ method: "POST", url: `${url}/export`, payload })).statusCode, 403)
    assert.equal(requestCount(), 1)
  })

  it("keeps native credential export and creation outside the workspace proxy", async () => {
    const { app, requestCount } = await harness()
    for (const method of ["GET", "POST"] as const) {
      const response = await app.inject({
        method,
        url: "/workspaces/workspace/instance/api/credential",
        ...(method === "POST" ? { payload: { integrationID: "fixture", value: { type: "key", key: "synthetic-key" } } } : {}),
      })
      assert.equal(response.statusCode, 403)
    }
    assert.equal(requestCount(), 0)
  })

  it("forwards side generation for an owned busy session without mutating its environment", async () => {
    const { app, manager, sessionGets, requestCount } = await harness("/repo/worktree", { owned: { type: "running" } })
    manager.getSessionEnvironment = async () => { throw new Error("Side generation must not replace the session environment") }
    const response = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session/owned/generate",
      payload: { prompt: "Explain the current approach" } })
    assert.equal(response.statusCode, 200)
    assert.deepEqual(sessionGets, ["owned", "owned"])
    assert.deepEqual(response.json().body, { prompt: "Explain the current approach" })
    assert.equal(response.json().url, "/api/session/owned/generate")
    assert.equal(requestCount(), 1)
    // Only the reviewed session-scoped route is opened, never generic generation.
    const generic = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/experimental/generate", payload: { prompt: "test" } })
    assert.equal(generic.statusCode, 403)
    // 2.0.32's voice session brokers a realtime token from server-stored provider keys; it stays unexposed.
    const voice = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/experimental/voice/session",
      payload: { model: "gpt-realtime", transport: { type: "websocket" } } })
    assert.equal(voice.statusCode, 403)
    assert.equal(requestCount(), 1)
  })

  it("types its refusal of a session located outside the workspace", async () => {
    const { app, requestCount } = await harness("/repo/worktree", {}, { foreign: "/other" })
    const foreign = await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/session/foreign" })
    assert.equal(foreign.statusCode, 403)
    assert.deepEqual(foreign.json(), { error: "Session does not belong to workspace", reason: SESSION_LOCATED_ELSEWHERE_REASON })
    assert.equal(requestCount(), 0)
  })

  it("refuses an unreadable session placement without reporting a move", async () => {
    const { app, manager, requestCount } = await harness("/repo/worktree")
    const unavailable = async (_id: string, _location: unknown, options?: { strict?: boolean }) => {
      if (options?.strict) throw new Error("WSL host directory translation unavailable")
      return undefined
    }
    manager.resolveLocationPlacement = unavailable
    manager.ownsLocation = async (id, location, _client, options) => Boolean(await unavailable(id, location, options))
    for (const headers of [{}, { [SESSION_PLACEMENT_HEADER]: "1" }]) {
      const response = await app.inject({ url: "/workspaces/workspace/instance/api/session/owned", headers })
      assert.equal(response.statusCode, 403)
      assert.deepEqual(response.json(), { error: "Session does not belong to workspace" })
    }
    assert.equal(requestCount(), 0)
  })

  it("returns registered list identity only for an exact placement, keeping its native directory", async () => {
    const { app, manager, requestCount } = await harness("/repo/worktree", {}, {
      alias: "/checkout-alias", nested: "/repo/nested", foreign: "/other",
    })
    manager.resolveLocationPlacement = async (_id, { directory }) => {
      if (directory === "/checkout-alias") return { directory: "/repo/worktree", listWorktreeSlug: "linked" }
      if (directory === "/repo/nested") return { directory }
    }
    const read = (id: string) => app.inject({ url: `/workspaces/workspace/instance/api/session/${id}`,
      headers: { [SESSION_PLACEMENT_HEADER]: "1" } })
    const alias = await read("alias")
    assert.equal(alias.statusCode, 200)
    assert.deepEqual(alias.json().data, { id: "alias", location: { directory: "/checkout-alias" }, listWorktreeSlug: "linked" })
    const nested = await read("nested")
    assert.equal(nested.statusCode, 200)
    assert.equal(nested.json().data.listWorktreeSlug, undefined)
    const foreign = await read("foreign")
    assert.equal(foreign.statusCode, 403)
    assert.equal(foreign.json().reason, SESSION_LOCATED_ELSEWHERE_REASON)
    assert.equal(requestCount(), 0, "the placement uses the admitted session read")
  })

  it("rejects side generation for a foreign session and during worktree deletion", async () => {
    const { app, requestCount, worktreeDeletionFence } = await harness("/repo/worktree", {}, { foreign: "/other" })
    const foreign = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session/foreign/generate", payload: { prompt: "test" } })
    assert.equal(foreign.statusCode, 403)
    assert.equal(requestCount(), 0)
    let release!: () => void
    const deletion = worktreeDeletionFence.run("workspace:worktree", ["workspace:worktree"], () => (
      new Promise<void>(resolve => { release = resolve })
    ))
    try {
      const deleting = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session/owned/generate", payload: { prompt: "test" } })
      assert.equal(deleting.statusCode, 409)
      assert.equal(requestCount(), 0)
    } finally { release(); await deletion }
  })

  it("authorizes transcript reads without resolving the mutation checkout identity", async () => {
    const { app, manager, sessionGets } = await harness()
    manager.getWorktreeIdentityForPath = async () => { throw new Error("Unexpected Git mutation identity read") }
    const response = await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/session/session/message?limit=200" })
    assert.equal(response.statusCode, 200)
    assert.deepEqual(sessionGets, ["session"])
    manager.ownsLocation = async () => false
    const denied = await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/session/session/message" })
    assert.equal(denied.statusCode, 403)
  })

  it("defers large tool images only in opted-in transcript list reads, never forwarding the opt-in", async () => {
    const { app } = await harness()
    const read = async (path: string, optIn: boolean) => (await app.inject({ url: `/workspaces/workspace/instance/api/session/session/${path}`,
      headers: { "x-test-message-list": "1", ...(optIn ? { "x-codenomad-media": "deferred" } : {}) } })).json()
    const uri = (body: any) => body.data[0].content[0].state.content[0].uri as string
    const deferred = await read("message?limit=200&order=desc", true)
    assert.match(uri(deferred), /^\/api\/workspaces\/workspace\/session-media\/session\/msg_1\/0\/0\/[a-f0-9]{64}$/)
    assert.equal(deferred.forwarded, null)
    assert.match(uri(await read("message?limit=200", false)), /^data:image\/png;base64,/)
    assert.match(uri(await read("message/msg_1", true)), /^data:image\/png;base64,/, "a single message read stays whole")
  })

  it("forwards native execution settlement only for a session owned by the workspace", async () => {
    const { app, requestCount, sessionGets } = await harness()
    const response = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/experimental/session/session/wait" })
    assert.equal(response.statusCode, 200)
    assert.equal(JSON.parse(response.body).url, "/api/experimental/session/session/wait")
    assert.deepEqual(sessionGets, ["session"])
    assert.equal(requestCount(), 1)
  })

  it("rejects settlement waits for sessions belonging to another workspace", async () => {
    const { app, requestCount } = await harness("/other")
    const response = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/experimental/session/session/wait" })
    assert.equal(response.statusCode, 403)
    assert.equal(requestCount(), 0)
  })

  it("allows a rename after a failed settlement read, but holds a session after an uncertain rename", async () => {
    const { app, requestCount, sessionCleanup } = await harness()
    const root = "/workspaces/workspace/instance/api"
    const unavailable = { "x-test-unavailable": "1" }
    const wait = () => app.inject({ method: "POST", url: `${root}/experimental/session/session/wait`, headers: unavailable })
    const rename = (title: string, headers = {}) => app.inject({
      method: "PATCH", url: `${root}/session/session`, payload: { title }, headers,
    })

    assert.equal((await wait()).statusCode, 503)
    const renamed = await rename("First rename")
    assert.equal(renamed.statusCode, 200)
    assert.deepEqual(renamed.json().body, { title: "First rename" })
    assert.equal(requestCount(), 2)
    assert.equal((await rename("Uncertain rename", unavailable)).statusCode, 503)
    assert.equal(sessionCleanup.hasUncertain("session"), true)
    assert.equal((await wait()).statusCode, 503, "read remains available during an uncertain write")
    assert.equal((await rename("Conflicting rename")).statusCode, 409)
    assert.equal(requestCount(), 4)
  })

  it("proxies session instruction entries with or without ambient location context", async () => {
    const { app, requestCount, sessionGets } = await harness()
    const ambient = { "x-codenomad-location": encodeURIComponent(JSON.stringify({ directory: "/repo/worktree" })) }
    const remove = await app.inject({ method: "DELETE",
      url: "/workspaces/workspace/instance/api/experimental/session/session/instructions/entries/codenomad.voice-mode",
      headers: ambient })
    assert.equal(remove.statusCode, 200)
    assert.equal(JSON.parse(remove.body).url, "/api/experimental/session/session/instructions/entries/codenomad.voice-mode")
    assert.equal(JSON.parse(remove.body).headers["x-codenomad-location"], undefined)
    const put = await app.inject({ method: "PUT",
      url: "/workspaces/workspace/instance/api/experimental/session/session/instructions/entries/codenomad.voice-mode",
      payload: { value: "x" }, headers: ambient })
    assert.equal(put.statusCode, 200)
    // The generated list route must be reachable through the workspace as well.
    const list = await app.inject({ method: "GET",
      url: "/workspaces/workspace/instance/api/experimental/session/session/instructions/entries" })
    assert.equal(list.statusCode, 200)
    assert.deepEqual(sessionGets, ["session", "session", "session", "session", "session"])
    assert.equal(requestCount(), 3)
  })

  it("rejects instruction entries for sessions belonging to another workspace", async () => {
    const { app, requestCount } = await harness("/repo/worktree", {}, { session: "/other" })
    const response = await app.inject({ method: "DELETE",
      url: "/workspaces/workspace/instance/api/experimental/session/session/instructions/entries/codenomad.voice-mode" })
    assert.equal(response.statusCode, 403)
    assert.equal(requestCount(), 0)
  })

  it("filters the project list and its sandboxes to the workspace", async () => {
    const { app, requestCount } = await harness()
    const response = await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/project" })
    assert.equal(response.statusCode, 200)
    assert.deepEqual(JSON.parse(response.body), [{
      id: "owned-project",
      canonical: "/repo",
      time: { created: 1, updated: 1 },
      sandboxes: ["/repo/worktree"],
    }])
    assert.equal(requestCount(), 0)
  })

  it("rejects arbitrary locations instead of overwriting them", async () => {
    const { app, requestCount } = await harness()
    const bodyResponse = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session",
      payload: { location: { directory: "/other" } },
    })
    const queryResponse = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?directory=%2Fother",
    })
    const activationResponse = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/plugin/await-activation?location%5Bdirectory%5D=%2Fother",
    })
    assert.equal(bodyResponse.statusCode, 403)
    assert.equal(queryResponse.statusCode, 403)
    assert.equal(activationResponse.statusCode, 403)
    assert.equal(requestCount(), 0)
    assert.doesNotMatch(bodyResponse.body, /internal-secret/)
  })

  it("rejects removed workspace selectors even alongside owned directories", async () => {
    const { app, requestCount } = await harness()
    const query = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/model?location%5Bdirectory%5D=%2Frepo%2Fworktree&location%5Bworkspace%5D=worktree-location",
    })
    assert.equal(query.statusCode, 400)

    const create = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session",
      payload: { location: { directory: "/repo", workspaceID: "owned-location" } },
    })
    assert.equal(create.statusCode, 400)

    const foreign = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/model?location%5Bdirectory%5D=%2Frepo%2Fworktree&location%5Bworkspace%5D=owned-location",
    })
    assert.equal(foreign.statusCode, 400)

    const unsupported = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/model?workspace=owned-location",
    })
    assert.equal(unsupported.statusCode, 400)
    assert.equal(requestCount(), 0)
  })

  it("rejects session admission while a worktree deletion is pending", async () => {
    const { app, worktreeDeletionFence, requestCount } = await harness()
    let release!: () => void
    const deletion = worktreeDeletionFence.run("workspace:worktree", ["workspace:worktree"], () => (
      new Promise<void>((resolve) => { release = resolve })
    ))

    const response = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session",
      payload: { location: { directory: "/repo/worktree" } },
    })

    assert.equal(response.statusCode, 409)
    assert.equal(requestCount(), 0)
    release()
    await deletion
  })

  it("holds mutation admission until the upstream response arrives", async () => {
    const { app, worktreeDeletionFence, delayedUpstreamStarted, releaseDelayedUpstream } = await harness()
    const mutation = app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session",
      headers: { "x-test-delay-upstream": "1" },
      payload: { location: { directory: "/repo/worktree" } },
    })
    await delayedUpstreamStarted
    let deleted = false
    const deletion = worktreeDeletionFence.run("workspace:worktree", ["workspace:worktree"], async () => { deleted = true })

    await new Promise((resolve) => setImmediate(resolve))
    assert.equal(deleted, false)
    releaseDelayedUpstream()
    assert.equal((await mutation).statusCode, 200)
    await deletion
    assert.equal(deleted, true)
  })

  it("fences the effective default location of session, Shell, PTY and global Form writes", async () => {
    const { app, worktreeDeletionFence, requestCount } = await harness()
    await worktreeDeletionFence.run("workspace:root", ["workspace:root"], async () => {
      for (const route of ["session", "shell", "pty", "session/global/form/form/reply"]) {
        const response = await app.inject({ method: "POST", url: `/workspaces/workspace/instance/api/${route}`, payload: {} })
        assert.equal(response.statusCode, 409, route)
      }
      assert.equal(requestCount(), 0)
    })
  })

  it("retains default-location admission until the actual upstream response body ends", async () => {
    const { app, worktreeDeletionFence, delayedUpstreamStarted, releaseDelayedUpstream } = await harness()
    const mutation = app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session",
      headers: { "x-test-delay-upstream-body": "1" }, payload: {} })
    await delayedUpstreamStarted
    let deleted = false
    const deletion = worktreeDeletionFence.run("workspace:root", ["workspace:root"], async () => { deleted = true })
    try {
      await new Promise(resolve => setImmediate(resolve))
      assert.equal(deleted, false)
    } finally { releaseDelayedUpstream() }
    assert.equal((await mutation).statusCode, 200)
    await deletion
    assert.equal(deleted, true)
  })

  it("fences native resource cwd as well as the request's default location", async () => {
    const { app, worktreeDeletionFence, requestCount } = await harness("/repo/worktree", {}, {}, "/repo", "/repo", {},
      { terminal: "/repo/worktree" }, { background: "/repo/worktree" })
    await worktreeDeletionFence.run("workspace:worktree", ["workspace:worktree"], async () => {
      for (const route of ["pty/terminal", "shell/background"]) {
        const response = await app.inject({ method: "DELETE", url: `/workspaces/workspace/instance/api/${route}` })
        assert.equal(response.statusCode, 409, route)
      }
      assert.equal(requestCount(), 0)
    })
  })

  it("rejects a default write whose mutation identity cannot be established without affecting reads", async () => {
    const { app, manager, requestCount } = await harness()
    manager.getWorktreeIdentityForPath = async () => undefined
    const write = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/session", payload: {} })
    assert.equal(write.statusCode, 403)
    assert.equal(requestCount(), 0)
    const read = await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/location" })
    assert.equal(read.statusCode, 200)
    assert.equal(requestCount(), 1)
  })

  it("holds mutation admission until the upstream response body ends", async () => {
    const { app, worktreeDeletionFence, delayedUpstreamStarted, releaseDelayedUpstream } = await harness()
    const mutation = app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session",
      headers: { "x-test-delay-upstream-body": "1" },
      payload: { location: { directory: "/repo/worktree" } },
    })
    await delayedUpstreamStarted
    let deleted = false
    const deletion = worktreeDeletionFence.run("workspace:worktree", ["workspace:worktree"], async () => { deleted = true })

    await new Promise((resolve) => setImmediate(resolve))
    assert.equal(deleted, false)
    releaseDelayedUpstream()
    assert.equal((await mutation).statusCode, 200)
    await deletion
    assert.equal(deleted, true)
  })

  it("streams reply-from upstream bodies and holds mutation admission until they end", async () => {
    const { app, manager, worktreeDeletionFence, delayedUpstreamStarted, releaseDelayedUpstream } = await harness()
    // Without a pinned connection or runtime fetch the proxy forwards through @fastify/reply-from.
    manager.getSharedServiceConnection = undefined
    const mutation = app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session",
      headers: { "x-test-delay-upstream-body": "1" },
      payload: { location: { directory: "/repo/worktree" } },
    })
    await delayedUpstreamStarted
    let deleted = false
    const deletion = worktreeDeletionFence.run("workspace:worktree", ["workspace:worktree"], async () => { deleted = true })

    await new Promise((resolve) => setImmediate(resolve))
    assert.equal(deleted, false)
    releaseDelayedUpstream()
    const response = await mutation
    assert.equal(response.statusCode, 200, response.body)
    assert.match(String(response.headers["content-type"]), /^application\/json/)
    assert.deepEqual(response.json(), { started: true })
    await deletion
    assert.equal(deleted, true)
  })

  it("forwards no body for a bodiless DELETE, even one declaring JSON", async () => {
    const { app, requestCount } = await harness("/repo/worktree", {}, {}, "/repo", "/repo", {}, { terminal: "/repo/worktree" })
    for (const [headers, body] of [
      [{}, undefined],
      [{ "content-type": "application/json" }, undefined],
      // A framed empty JSON body still reads as an empty object.
      [{ "content-type": "application/json", "content-length": "0" }, {}],
    ] as const) {
      const response = await app.inject({ method: "DELETE", url: "/workspaces/workspace/instance/api/pty/terminal", headers })
      assert.equal(response.statusCode, 200, `${JSON.stringify(headers)} ${response.body}`)
      assert.deepEqual(response.json().body, body, JSON.stringify(headers))
    }
    assert.equal(requestCount(), 3)
  })

  it("blocks lexical aliases after translation to the canonical worktree", async () => {
    const { app, worktreeDeletionFence, requestCount } = await harness(
      "/repo/worktree", {}, {}, "/repo", "/repo", {}, {}, {}, { "/repo/worktree/.": "/repo/worktree" },
    )
    let release!: () => void
    const deletion = worktreeDeletionFence.run("workspace:worktree", ["workspace:worktree"], () => (
      new Promise<void>((resolve) => { release = resolve })
    ))

    const response = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session",
      payload: { location: { directory: "/repo/worktree/." } },
    })

    assert.equal(response.statusCode, 409)
    assert.equal(requestCount(), 0)
    release()
    await deletion
  })

  it("blocks existing-session mutations through their canonical directory", async () => {
    const { app, worktreeDeletionFence, requestCount } = await harness(
      "/repo/worktree", {}, { session: "/repo/worktree/." }, "/repo", "/repo", {}, {}, {}, { "/repo/worktree/.": "/repo/worktree" },
    )
    let release!: () => void
    const deletion = worktreeDeletionFence.run("workspace:worktree", ["workspace:worktree"], () => (
      new Promise<void>((resolve) => { release = resolve })
    ))

    const response = await app.inject({
      method: "DELETE",
      url: "/workspaces/workspace/instance/api/session/session",
    })

    assert.equal(response.statusCode, 409)
    assert.equal(requestCount(), 0)
    release()
    await deletion
  })

  it("blocks mutations in nested directories of the deleting worktree", async () => {
    const { app, worktreeDeletionFence, requestCount } = await harness(
      "/repo/worktree", {}, {}, "/repo", "/repo", {}, {}, {}, { "/repo/worktree/nested": "/repo/worktree/nested" },
    )
    let release!: () => void
    const deletion = worktreeDeletionFence.run("workspace:worktree", ["workspace:worktree"], () => (
      new Promise<void>((resolve) => { release = resolve })
    ))

    const response = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session",
      payload: { location: { directory: "/repo/worktree/nested" } },
    })

    assert.equal(response.statusCode, 409)
    assert.equal(requestCount(), 0)
    release()
    await deletion
  })

  it("allows the scoped native location bootstrap", async () => {
    const { app } = await harness()
    const response = await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/location" })
    assert.equal(response.statusCode, 200)
    assert.match(JSON.parse(response.body).url, /\/api\/location\?location%5Bdirectory%5D=%2Frepo/)
  })

  it("blocks the removed message replacement API even for owned sessions", async () => {
    const { app, requestCount, sessionGets } = await harness()
    const response = await app.inject({
      method: "PATCH",
      url: "/workspaces/workspace/instance/api/session/session/message/message",
      payload: { content: [{ type: "text", text: "kept" }] },
    })

    assert.equal(response.statusCode, 403)
    assert.deepEqual(sessionGets, [])
    assert.equal(requestCount(), 0)
  })

  it("does not expose generic RPC through the instance proxy", async () => {
    const { app, requestCount } = await harness()
    const response = await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/rpc/arbitrary/run", payload: { input: {} } })
    assert.equal(response.statusCode, 403)
    assert.equal(requestCount(), 0)
  })

  it("allows owned native VCS reads and rejects foreign locations", async () => {
    const { app, requestCount } = await harness()
    const owned = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/vcs?location%5Bdirectory%5D=%2Frepo%2Fworktree",
    })
    const foreign = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/vcs?location%5Bdirectory%5D=%2Fother",
    })

    assert.equal(owned.statusCode, 200)
    assert.equal(JSON.parse(owned.body).url, "/api/vcs?location%5Bdirectory%5D=%2Frepo%2Fworktree")
    assert.equal(foreign.statusCode, 403)
    assert.equal(requestCount(), 1)
  })

  it("authorizes project-only session lists without adding a directory", async () => {
    const { app, lastUpstreamUrl } = await harness(
      "/repo/worktree", {}, {}, "/repo", "/srv/repo", {}, {}, {}, {}, {}, async () => ({ available: true }),
    )
    const response = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?project=owned-project",
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(response.statusCode, 200)
    assert.equal(lastUpstreamUrl().search, "?project=owned-project")

    const foreign = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?project=foreign-project",
    })
    assert.equal(foreign.statusCode, 403)
  })

  it("authorizes directory-scoped project=global session lists and cursors only for owned literal directories", async () => {
    let gitAvailable = true
    const { app, manager, requestCount, lastUpstreamUrl } = await harness(
      "/repo/worktree", {}, {}, "/repo", "/srv/repo", {}, {}, {},
      { "/repo/worktree": "/srv/worktree", "/repo-alias": "/srv/repo" }, {},
      async () => ({ available: gitAvailable }),
    )

    // Trailing-slash session list route still injects native `directory` rather than `location[directory]`.
    const trailingSlash = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session/",
    })
    assert.equal(trailingSlash.statusCode, 200)
    const trailingUrl = new URL(JSON.parse(trailingSlash.body).url, "http://127.0.0.1")
    assert.equal(trailingUrl.searchParams.get("directory"), "/srv/repo")
    assert.equal(trailingUrl.searchParams.get("location[directory]"), null)

    const ownedRoot = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?project=global&directory=%2Frepo&order=desc&limit=200",
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(ownedRoot.statusCode, 200)
    const rootUrl = lastUpstreamUrl()
    assert.equal(rootUrl.searchParams.get("project"), "global")
    assert.equal(rootUrl.searchParams.get("directory"), "/srv/repo")
    assert.equal(rootUrl.searchParams.get("order"), "desc")
    assert.equal(rootUrl.searchParams.get("limit"), "200")

    const ownedWorktree = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?project=global&directory=%2Frepo%2Fworktree",
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(ownedWorktree.statusCode, 200)
    const worktreeUrl = lastUpstreamUrl()
    assert.equal(worktreeUrl.searchParams.get("project"), "global")
    assert.equal(worktreeUrl.searchParams.get("directory"), "/srv/worktree")

    const serviceWorktreeCursor = cursor({ project: "global", directory: "/srv/worktree", anchor: { id: "session-1", time: 1, direction: "next" } })
    const cursorResponse = await app.inject({
      method: "GET",
      url: `/workspaces/workspace/instance/api/session?cursor=${serviceWorktreeCursor}&directory=%2Fother`,
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(cursorResponse.statusCode, 200)
    assert.equal(lastUpstreamUrl().search, `?cursor=${serviceWorktreeCursor}`)

    // Native OpenCode 2.4.2 codec drops `project` from directory cursors; proxy preserves
    // the `project=global` filter across continuation pages without rewriting the native cursor.
    const page1 = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?project=global&directory=%2Frepo&order=desc&limit=1",
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(page1.statusCode, 200)
    const page1Body = JSON.parse(page1.body) as { data: Array<{ id: string }>; cursor: { next: string | null } }
    assert.deepEqual(page1Body.data.map(row => row.id), ["ses_owned_global_1"])
    assert.ok(page1Body.cursor.next)
    assert.match(page1Body.cursor.next, /^cn_sl_[a-f0-9]{32}$/)

    const page2 = await app.inject({
      method: "GET",
      url: `/workspaces/workspace/instance/api/session?cursor=${page1Body.cursor.next}&limit=5`,
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(page2.statusCode, 200)
    const page2Body = page2.json<{ data: Array<{ id: string }>; cursor: { next: string; previous: string } }>()
    assert.deepEqual(page2Body.data.map(row => row.id), ["ses_owned_global_2"])
    assert.equal(lastUpstreamUrl().searchParams.get("cursor"),
      cursor({ directory: "/srv/repo", anchor: { id: "ses_owned_global_1", time: 1, direction: "next" } }))
    assert.match(page2Body.cursor.previous, /^cn_sl_[a-f0-9]{32}$/)
    const terminal = await app.inject({
      url: `/workspaces/workspace/instance/api/session?cursor=${page2Body.cursor.next}`,
      headers: { "x-test-session-pages": "1" },
    })
    assert.deepEqual(terminal.json(), { data: [], cursor: { previous: null, next: null } })

    // Plain directory listing is not filtered to global and keeps native cursors unwrapped.
    const plainDir = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?directory=%2Frepo&limit=2",
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(plainDir.statusCode, 200)
    const plainDirBody = JSON.parse(plainDir.body) as { data: Array<{ id: string }>; cursor: { next: string | null } }
    assert.deepEqual(plainDirBody.data.map(row => row.id), ["ses_owned_global_1", "ses_owned_project_1"])
    assert.equal(plainDirBody.cursor.next,
      cursor({ directory: "/srv/repo", anchor: { id: "ses_owned_project_1", time: 1, direction: "next" } }))

    // Project-scoped pages and continuations filter out foreign-clone rows sharing the native project ID.
    const projPage1 = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?project=owned-project&limit=2",
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(projPage1.statusCode, 200)
    const projPage1Body = JSON.parse(projPage1.body) as { data: Array<{ id: string }>; cursor: { next: string | null } }
    assert.deepEqual(projPage1Body.data.map(row => row.id), ["ses_owned_project_1"])
    assert.match(projPage1Body.cursor.next!, /^cn_sl_[a-f0-9]{32}$/)
    const otherWorkspace = await app.inject({ url: `/workspaces/other/instance/api/session?cursor=${projPage1Body.cursor.next}` })
    assert.equal(otherWorkspace.statusCode, 403)

    const projPage2 = await app.inject({
      method: "GET",
      url: `/workspaces/workspace/instance/api/session?cursor=${projPage1Body.cursor.next}&limit=2`,
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(projPage2.statusCode, 200)
    assert.equal(lastUpstreamUrl().searchParams.get("cursor"),
      cursor({ project: "owned-project", anchor: { id: "ses_foreign_clone_1", time: 1, direction: "next" } }))
    const projPage2Body = projPage2.json<{ data: Array<{ id: string }>; cursor: { previous: string } }>()
    assert.deepEqual(projPage2Body.data.map(row => row.id), ["ses_owned_project_2"])
    const previous = await app.inject({
      url: `/workspaces/workspace/instance/api/session?cursor=${projPage2Body.cursor.previous}&limit=1`,
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(previous.statusCode, 200)
    assert.deepEqual(previous.json().data, [])
    assert.match(previous.json().cursor.previous, /^cn_sl_[a-f0-9]{32}$/)

    const mixed = await app.inject({
      url: "/workspaces/workspace/instance/api/session?project=owned-project&directory=%2Frepo&limit=1",
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(mixed.statusCode, 200)
    assert.deepEqual(mixed.json().data.map((row: { id: string }) => row.id), ["ses_owned_project_1"])
    const mixedNext = await app.inject({
      url: `/workspaces/workspace/instance/api/session?cursor=${mixed.json().cursor.next}`,
      headers: { "x-test-session-pages": "1" },
    })
    assert.equal(mixedNext.statusCode, 200)
    assert.deepEqual(mixedNext.json().data, [])

    // Simulate real resolveDirectoryPath trimming to verify trailing-space cursor aliases are still rejected.
    const baseOwnsLocation = manager.ownsLocation.bind(manager)
    const baseGetServiceDir = manager.getServiceDirectoryForPath!.bind(manager)
    manager.ownsLocation = (id, location, c, opts) => baseOwnsLocation(id, { ...location, directory: location.directory.trim() }, c, opts)
    manager.getServiceDirectoryForPath = (id, dir) => baseGetServiceDir(id, dir.trim())

    const allowedBeforeRejections = requestCount()

    for (const [url, expected] of [
      ["/workspaces/workspace/instance/api/session?project=global", 403],
      ["/workspaces/workspace/instance/api/session?project=global&location%5Bdirectory%5D=%2Frepo", 403],
      ["/workspaces/workspace/instance/api/session?project=global&subpath=repo", 403],
      ["/workspaces/workspace/instance/api/session?project=global&directory=%2Fother", 403],
      ["/workspaces/workspace/instance/api/session?project=global&directory=%2Frepo&subpath=sub", 403],
      ["/workspaces/workspace/instance/api/session?project=foreign-project&directory=%2Frepo", 403],
      ["/workspaces/workspace/instance/api/session?location%5Bdirectory%5D=%2Frepo", 400],
      ["/workspaces/workspace/instance/api/session?project=global&project=global&directory=%2Frepo", 400],
      ["/workspaces/workspace/instance/api/session?project=global&directory=%2Frepo&directory=%2Frepo", 400],
      ["/workspaces/workspace/instance/api/session?project=global&directory=%20", 400],
      // Project-only global cursors and prefixed non-directory cursors are rejected.
      [`/workspaces/workspace/instance/api/session?cursor=${cursor({ project: "global", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 403],
      [`/workspaces/workspace/instance/api/session?cursor=${cursor({ project: "global", subpath: "repo", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 403],
      [`/workspaces/workspace/instance/api/session?cursor=cn_global_${cursor({ project: "owned-project", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 400],
      // Untranslated host paths and trimmed trailing-space aliases cannot pass cursor authorization.
      [`/workspaces/workspace/instance/api/session?cursor=${cursor({ directory: "/repo", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 403],
      [`/workspaces/workspace/instance/api/session?cursor=${cursor({ project: "global", directory: "/repo/worktree", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 403],
      [`/workspaces/workspace/instance/api/session?cursor=${cursor({ project: "global", directory: "/other", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 403],
      [`/workspaces/workspace/instance/api/session?cursor=${cursor({ project: "global", directory: "/srv/repo ", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 403],
      [`/workspaces/workspace/instance/api/session?cursor=${cursor({ directory: "/srv/repo ", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 403],
      [`/workspaces/workspace/instance/api/session?cursor=${cursor({ project: "owned-project", directory: "/srv/repo", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 400],
      [`/workspaces/workspace/instance/api/session?cursor=${cursor({ project: "global", directory: "/srv/repo", subpath: "sub", anchor: { id: "session-1", time: 1, direction: "next" } })}`, 400],
    ] as const) {
      assert.equal((await app.inject({ method: "GET", url })).statusCode, expected, url)
    }
    assert.equal(requestCount(), allowedBeforeRejections)

    // Losing Git after worktree warmup revokes cached non-root and project cursors/selectors
    // while preserving exact root (including resolved path aliases) and project-only narrowing.
    gitAvailable = false
    for (const url of [
      "/workspaces/workspace/instance/api/session?project=global&directory=%2Frepo%2Fworktree",
      "/workspaces/workspace/instance/api/session?directory=%2Frepo%2Fworktree",
      "/workspaces/workspace/instance/api/session?project=owned-project&directory=%2Frepo%2Fworktree",
      `/workspaces/workspace/instance/api/session?cursor=${cursor({ project: "owned-project", anchor: { id: "session-1", time: 1, direction: "next" } })}`,
      `/workspaces/workspace/instance/api/session?cursor=${serviceWorktreeCursor}`,
      `/workspaces/workspace/instance/api/session?cursor=${cursor({ directory: "/srv/worktree", anchor: { id: "session-1", time: 1, direction: "next" } })}`,
    ]) {
      assert.equal((await app.inject({ method: "GET", url })).statusCode, 403, url)
    }
    assert.equal(requestCount(), allowedBeforeRejections)

    const narrowedProject = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?project=owned-project",
    })
    assert.equal(narrowedProject.statusCode, 200)
    const narrowedUrl = new URL(JSON.parse(narrowedProject.body).url, "http://127.0.0.1")
    assert.equal(narrowedUrl.searchParams.get("project"), null)
    assert.equal(narrowedUrl.searchParams.get("directory"), "/srv/repo")

    assert.equal((await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?project=global&directory=%2Frepo-alias",
      headers: { "x-test-session-pages": "1" },
    })).statusCode, 200)
    const serviceRootCursor = cursor({ project: "global", directory: "/srv/repo", anchor: { id: "session-1", time: 1, direction: "next" } })
    assert.equal((await app.inject({
      method: "GET",
      url: `/workspaces/workspace/instance/api/session?cursor=${serviceRootCursor}`,
      headers: { "x-test-session-pages": "1" },
    })).statusCode, 200)
    assert.equal(requestCount(), allowedBeforeRejections + 3)
  })

  it("sanitizes malformed and error responses from a scoped session list", async () => {
    const { app, invalidationCount } = await harness()
    const url = "/workspaces/workspace/instance/api/session?project=global&directory=%2Frepo"
    for (const shape of ["text", "malformed", "array", "no-cursor", "bad-cursor", "error"]) {
      const response = await app.inject({ url, headers: { "x-test-session-pages": shape } })
      assert.equal(response.statusCode, 502, shape)
      assert.deepEqual(response.json(), { error: "Invalid upstream session list response" })
    }
    const nativeError = await app.inject({ url, headers: { "x-test-session-pages": "native-error" } })
    assert.equal(nativeError.statusCode, 400)
    assert.deepEqual(nativeError.json(), { _tag: "InvalidCursorError", message: "Invalid session list cursor" })
    assert.equal(invalidationCount(), 0)
  })

  it("keeps the stored directory of an owned project session opened through an alias", async () => {
    const { app } = await harness(
      "/repo/worktree", {}, {}, "/repo", "/repo", {}, {}, {}, { "/checkout-alias": "/repo/worktree" }, {},
      async () => ({ available: true }),
    )
    const response = await app.inject({
      url: "/workspaces/workspace/instance/api/session?project=owned-project",
      headers: { "x-test-session-pages": "alias" },
    })
    assert.equal(response.statusCode, 200)
    assert.deepEqual(response.json().data, [
      { id: "owned-alias", projectID: "owned-project", location: { directory: "/checkout-alias" } },
    ])
  })

  it("uses the cursor scope and rejects malformed or forged session-list cursors", async () => {
    const { app, requestCount } = await harness()
    const ownedCursor = cursor({ directory: "/repo/worktree", anchor: { id: "session-1", time: 1, direction: "next" } })
    const response = await app.inject({
      method: "GET",
      url: `/workspaces/workspace/instance/api/session?cursor=${ownedCursor}&directory=%2Fother`,
    })
    assert.equal(response.statusCode, 200)
    const upstreamUrl = JSON.parse(response.body).url as string
    assert.match(upstreamUrl, new RegExp(`cursor=${ownedCursor}`))
    assert.doesNotMatch(upstreamUrl, /directory=/)
    assert.doesNotMatch(upstreamUrl, /workspace=/)

    const forgedCursor = cursor({ directory: "/other", anchor: { id: "session-1", time: 1, direction: "next" } })
    assert.equal((await app.inject({
      method: "GET",
      url: `/workspaces/workspace/instance/api/session?cursor=${forgedCursor}&directory=%2Frepo`,
    })).statusCode, 403)
    assert.equal((await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session?cursor=not-json",
    })).statusCode, 400)
    assert.equal((await app.inject({
      method: "GET",
      url: `/workspaces/workspace/instance/api/session?cursor=${cursor({ directory: "/repo" })}`,
    })).statusCode, 400)
    assert.equal((await app.inject({
      method: "GET",
      url: `/workspaces/workspace/instance/api/session?cursor=${cursor({ workspace: "foreign-location", directory: "/repo", anchor: { id: "session-1", time: 1, direction: "next" } })}`,
    })).statusCode, 400)
    assert.equal((await app.inject({
      method: "GET",
      url: `/workspaces/workspace/instance/api/session?cursor=${cursor({ workspace: "owned-location", anchor: { id: "session-1", time: 1, direction: "next" } })}`,
    })).statusCode, 400)
    assert.equal(requestCount(), 1)
  })

  it("filters PTYs and rejects foreign PTY access", async () => {
    const { app, requestCount } = await harness("/repo/worktree", {}, {}, "/repo", "/repo", {}, {
      owned: "/repo/worktree",
      foreign: "/other",
    })

    const listed = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/pty?location%5Bdirectory%5D=%2Frepo%2Fworktree",
    })
    assert.equal(listed.statusCode, 200)
    assert.deepEqual(JSON.parse(listed.body).data.map((pty: { id: string }) => pty.id), ["owned"])
    assert.equal((await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/pty?location%5Bdirectory%5D=%2Fother",
    })).statusCode, 403)

    assert.equal((await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/pty/foreign/?location%5Bdirectory%5D=%2Frepo%2Fworktree",
    })).statusCode, 403)
    assert.equal(requestCount(), 0)
  })

  it("strips browser session and hop-by-hop headers in both directions", async () => {
    const { app, invalidationCount } = await harness()
    const response = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session",
      headers: {
        authorization: "Bearer browser-secret",
        connection: "keep-alive, x-remove-me",
        cookie: "codenomad_session=browser-secret; other=value",
        "x-forwarded-for": "203.0.113.1",
        "x-opencode-directory": "/other",
        "x-opencode-workspace": "foreign-workspace",
        "x-opencode-routing-test": "foreign-route",
        "x-remove-me": "secret",
      },
    })
    const headers = JSON.parse(response.body).headers
    assert.equal(headers.authorization, "Basic internal-secret")
    assert.equal(headers.cookie, undefined)
    assert.doesNotMatch(headers.connection ?? "", /x-remove-me/i)
    assert.equal(headers["x-forwarded-for"], undefined)
    assert.equal(headers["x-opencode-directory"], undefined)
    assert.equal(headers["x-opencode-workspace"], undefined)
    assert.equal(headers["x-opencode-routing-test"], undefined)
    assert.equal(headers["x-remove-me"], undefined)
    assert.equal(response.headers["set-cookie"], undefined)
    assert.equal(response.headers["www-authenticate"], undefined)
    assert.equal(response.headers["proxy-authenticate"], undefined)

    const challenge = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session",
      headers: { "x-test-challenge": "1" },
    })
    assert.equal(challenge.statusCode, 401)
    assert.equal(invalidationCount(), 1)
    assert.equal(challenge.headers["www-authenticate"], undefined)
    assert.equal(challenge.headers["proxy-authenticate"], undefined)
  })

  it("rejects sessions owned by another workspace", async () => {
    const { app, requestCount } = await harness("/other")
    const response = await app.inject({ method: "DELETE", url: "/workspaces/workspace/instance/api/session/session-2" })
    assert.equal(response.statusCode, 403)
    assert.equal(requestCount(), 0)
    assert.doesNotMatch(response.body, /internal-secret/)
  })

  it("lists owned shells and rejects foreign shell access", async () => {
    const { app, requestCount } = await harness("/repo/worktree", {}, {}, "/repo", "/repo", {}, {}, {
      owned: "/repo/worktree",
      foreign: "/other",
    })

    const listed = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/shell?location%5Bdirectory%5D=%2Frepo%2Fworktree",
    })
    assert.equal(listed.statusCode, 200)
    assert.deepEqual(JSON.parse(listed.body).data.map((shell: { id: string }) => shell.id), ["owned"])
    for (const [method, path] of [["DELETE", "foreign/"], ["GET", "foreign/output/"]] as const) {
      assert.equal((await app.inject({
        method,
        url: `/workspaces/workspace/instance/api/shell/${path}?location%5Bdirectory%5D=%2Frepo%2Fworktree`,
      })).statusCode, 403)
    }
    assert.equal(requestCount(), 0)
  })

  it("reads and removes an owned session's shell even when its cwd is outside the project", async () => {
    const { app, requestCount } = await harness("/repo/worktree", {}, { foreign: "/other" }, "/repo", "/repo", {}, {},
      { own: "/tmp/build", foreign: "/repo" }, {}, { own: "session-own", foreign: "foreign" })
    for (const [method, path] of [["GET", "own/output"], ["DELETE", "own"]] as const) {
      const response = await app.inject({ method, url: `/workspaces/workspace/instance/api/shell/${path}?location%5Bdirectory%5D=%2Frepo%2Fworktree` })
      assert.equal(response.statusCode, 200, response.body)
    }
    assert.equal(requestCount(), 2)
    assert.equal((await app.inject({ method: "DELETE", url: "/workspaces/workspace/instance/api/shell/foreign" })).statusCode, 403)
    assert.equal(requestCount(), 2)
  })

  it("permits only native global Forms actions without session hydration", async () => {
    const { app, sessionGets, requestCount } = await harness("/other")
    for (const [method, suffix] of [["POST", "/reply"], ["DELETE", ""]] as const) {
      const response = await app.inject({
        method,
        url: `/workspaces/workspace/instance/api/session/global/form/form-1${suffix}`,
        ...(method === "POST" ? { payload: { answer: {} } } : {}),
      })
      assert.equal(response.statusCode, 200)
      assert.equal(JSON.parse(response.body).url, `/api/session/global/form/form-1${suffix}?location%5Bdirectory%5D=%2Frepo`)
    }
    assert.deepEqual(sessionGets, [])
    assert.equal(requestCount(), 2)

    assert.equal((await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/global/prompt",
      payload: { text: "no" },
    })).statusCode, 403)
    assert.deepEqual(sessionGets, ["global"])
  })

  it("forwards a validated global Form root directory", async () => {
    const { app } = await harness("/repo/worktree", {}, {}, "/repo", "/srv/repo")
    const response = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/global/form/form-1/reply",
      headers: {
        "x-opencode-directory": encodeURIComponent("/repo"),
      },
      payload: { answers: {} },
    })

    assert.equal(response.statusCode, 200)
    const upstream = JSON.parse(response.body)
    assert.equal(upstream.headers["x-opencode-directory"], encodeURIComponent("/srv/repo"))
    assert.equal(upstream.headers["x-opencode-workspace"], undefined)
  })

  it("translates and forwards a validated global Form worktree location", async () => {
    const { app } = await harness(
      "/repo/worktree", {}, {}, "/repo", "/srv/repo", {}, {}, {},
      { "/repo/worktree": "/srv/worktree" },
    )
    const response = await app.inject({
      method: "DELETE",
      url: "/workspaces/workspace/instance/api/session/global/form/form-1",
      headers: { "x-opencode-directory": encodeURIComponent("/repo/worktree") },
      payload: {},
    })

    assert.equal(response.statusCode, 200)
    assert.equal(JSON.parse(response.body).headers["x-opencode-directory"], encodeURIComponent("/srv/worktree"))
  })

  it("rejects a foreign global Form location before proxying", async () => {
    const { app, requestCount } = await harness()
    const response = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/global/form/form-1/reply",
      headers: { "x-opencode-directory": encodeURIComponent("/other") },
      payload: { answers: {} },
    })

    assert.equal(response.statusCode, 403)
    assert.equal((await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/global/form/form-1/reply",
      headers: { "x-opencode-directory": "%ZZ" },
      payload: { answers: {} },
    })).statusCode, 400)
    assert.equal((await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/global/form/form-1/reply",
      headers: {
        "x-opencode-directory": encodeURIComponent("/repo"),
        "x-opencode-workspace": "foreign-location",
      },
      payload: { answers: {} },
    })).statusCode, 400)
    assert.equal(requestCount(), 0)
  })

  it("decodes, translates, and re-encodes Unicode global Form locations", async () => {
    const directory = "/工作/100% ready"
    const serviceDirectory = "/服务/工作 100%"
    const { app } = await harness(directory, {}, {}, directory, serviceDirectory)
    const response = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/global/form/form-1/reply",
      headers: { "x-opencode-directory": encodeURIComponent(directory) },
      payload: { answers: {} },
    })

    assert.equal(response.statusCode, 200)
    assert.equal(JSON.parse(response.body).headers["x-opencode-directory"], encodeURIComponent(serviceDirectory))
  })

  it("rejects deletion through a double-encoded alias of a foreign session", async () => {
    const { app, sessionGets, requestCount } = await harness("/repo/worktree", {}, {
      "foreign%25session": "/other",
    })
    const response = await app.inject({
      method: "DELETE",
      url: "/workspaces/workspace/instance/api/session/foreign%2525session",
    })
    assert.equal(response.statusCode, 403)
    assert.deepEqual(sessionGets, ["foreign%25session"])
    assert.equal(requestCount(), 0)
  })

  it("returns a client error when a double-encoded session ID is invalid upstream", async () => {
    const invalid = Object.assign(new Error("invalid session ID"), { _tag: "InvalidRequestError" })
    const { app, sessionGets, requestCount } = await harness("/repo/worktree", {}, {
      "foreign%25session": invalid,
    })
    const response = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/session/foreign%2525session",
    })

    assert.equal(response.statusCode, 400)
    assert.deepEqual(sessionGets, ["foreign%25session"])
    assert.equal(requestCount(), 0)
  })

  it("preserves the missing-session contract without exposing upstream error details or forwarding", async () => {
    const missing = Object.assign(new Error("private upstream details"), {
      _tag: "SessionNotFoundError", sessionID: "untrusted-upstream-id", internal: "private",
    })
    const { app, sessionGets, requestCount } = await harness("/repo/worktree", {}, { missing })
    for (const [method, suffix] of [["GET", ""], ["GET", "/message"], ["DELETE", ""]] as const) {
      const response = await app.inject({ method, url: `/workspaces/workspace/instance/api/session/missing${suffix}` })
      assert.equal(response.statusCode, 404)
      assert.deepEqual(response.json(), {
        _tag: "SessionNotFoundError", sessionID: "missing", message: "Session not found",
      })
    }
    assert.deepEqual(sessionGets, ["missing", "missing", "missing"])
    assert.equal(requestCount(), 0)

    // Exercise decoding with the real browser SDK, not just its tag guard.
    const client = OpenCode.make({ baseUrl: "http://fixture/workspaces/workspace/instance", fetch: async (input, init) => {
      const request = new Request(input, init)
      const response = await app.inject({ method: "GET", url: new URL(request.url).pathname })
      return new Response(response.body, { status: response.statusCode, headers: { "content-type": "application/json" } })
    } })
    await assert.rejects(client.session.get({ sessionID: "missing" }), error => {
      assert.ok(error instanceof Error)
      assert.ok(isSessionNotFoundError(error))
      assert.equal(error.sessionID, "missing")
      assert.equal(error.message, "Session not found")
      return true
    })
    assert.equal(requestCount(), 0)
  })

  it("does not classify foreign sessions or unrelated lookup failures as missing sessions", async () => {
    const { app, requestCount } = await harness("/repo/worktree", {}, {
      foreign: "/other", unavailable: new Error("temporary lookup failure"),
    })
    const foreign = await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/session/foreign" })
    assert.equal(foreign.statusCode, 403)
    assert.equal(isSessionNotFoundError(foreign.json()), false)
    const unavailable = await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/session/unavailable" })
    assert.equal(unavailable.statusCode, 500)
    assert.equal(isSessionNotFoundError(unavailable.json()), false)
    assert.equal(requestCount(), 0)
  })

  it("filters active sessions to the workspace without failing on stale ids", async () => {
    const active = { owned: { type: "running" as const }, foreign: { type: "running" as const }, stale: { type: "running" as const } }
    const { app, sessionGets, requestCount } = await harness("/repo/worktree", active, {
      foreign: "/other",
      stale: new Error("missing"),
    })
    const response = await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/session/active" })
    assert.equal(response.statusCode, 200)
    assert.deepEqual(JSON.parse(response.body), { data: { owned: { type: "running" } } })
    assert.deepEqual(sessionGets.sort(), ["foreign", "owned", "stale"])
    assert.equal(requestCount(), 0)
  })

  it("blocks global routes through a workspace", async () => {
    const { app, requestCount } = await harness()
    for (const route of ["global/dispose", "global/config", "global/upgrade"]) {
      const response = await app.inject({ method: "POST", url: `/workspaces/workspace/instance/${route}` })
      assert.equal(response.statusCode, 403)
    }
    for (const route of ["event", "debug/location"]) {
      const response = await app.inject({ method: "GET", url: `/workspaces/workspace/instance/api/${route}` })
      assert.equal(response.statusCode, 403)
    }
    assert.equal((await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/service/stop",
      payload: { instanceID: "instance-1" },
    })).statusCode, 403)
    assert.equal((await app.inject({ method: "GET", url: "/workspaces/workspace/instance/api/permission/saved" })).statusCode, 403)
    assert.equal((await app.inject({ method: "DELETE", url: "/workspaces/workspace/instance/api/permission/saved/global-rule" })).statusCode, 403)
    for (const route of ["plugin/install", "plugin/remove", "rpc/plugin/method"]) {
      assert.equal((await app.inject({ method: "POST", url: `/workspaces/workspace/instance/api/${route}` })).statusCode, 403)
    }
    assert.equal(requestCount(), 0)
  })

  it("allows native pending-state management for owned sessions", async () => {
    const { app } = await harness()
    const requests = [
      ["GET", "/workspaces/workspace/instance/api/session/owned/inbox"],
      ["GET", "/workspaces/workspace/instance/api/session/owned/permission"],
      ["GET", "/workspaces/workspace/instance/api/session/owned/form"],
      ["POST", "/workspaces/workspace/instance/api/session/owned/background"],
      ["DELETE", "/workspaces/workspace/instance/api/session/owned/revert"],
      ["GET", "/workspaces/workspace/instance/api/skill"],
      ["GET", "/workspaces/workspace/instance/api/reference"],
      ["GET", "/workspaces/workspace/instance/api/mcp/resource"],
      ["GET", "/workspaces/workspace/instance/api/websearch/provider"],
      ["DELETE", "/workspaces/workspace/instance/api/session/owned/inbox/prompt-1"],
      ["PATCH", "/workspaces/workspace/instance/api/session/owned/inbox/prompt-1"],
    ] as const

    for (const [method, url] of requests) {
      assert.equal((await app.inject({ method, url })).statusCode, 200, `${method} ${url}`)
    }
  })

  it("rejects literal and encoded dot-segment aliases before authorization", async () => {
    const { app, sessionGets, requestCount } = await harness("/other")
    for (const route of [
      "api/session/owned/%2e%2e/foreign",
      "api/session/owned/%252e%252e/%252e%252e/event",
      "api/session/owned/../../debug/location",
    ]) {
      const response = await app.inject({ method: "GET", url: `/workspaces/workspace/instance/${route}` })
      assert.ok([400, 403, 404].includes(response.statusCode), `${route}: ${response.statusCode}`)
    }
    assert.deepEqual(sessionGets, ["foreign"])
    assert.equal(requestCount(), 0)
  })

  it("allows native plugin package actions only for owned locations", async () => {
    const { app, requestCount } = await harness()
    for (const action of ["check", "update"]) {
      const payload = action === "check" ? { target: "fixture@latest" } : { targets: ["fixture@latest"] }
      assert.equal((await app.inject({ method: "POST", url: `/workspaces/workspace/instance/api/plugin/${action}`, payload })).statusCode, 200)
      assert.equal((await app.inject({ method: "POST", url: `/workspaces/workspace/instance/api/plugin/${action}?location[directory]=/other`, payload })).statusCode, 403)
      // The generated client may carry the location in the body instead of the query.
      assert.equal((await app.inject({ method: "POST", url: `/workspaces/workspace/instance/api/plugin/${action}`,
        payload: { ...payload, location: { directory: "/other" } } })).statusCode, 403)
    }
    assert.equal(requestCount(), 2)
  })

  it("allows only native credential rename, activate and remove operations with directory ownership", async () => {
    const { app, requestCount } = await harness()
    for (const [method, suffix, payload] of [
      ["PATCH", "account", { label: "Renamed" }], ["POST", "account/activate", undefined], ["DELETE", "account", undefined],
    ] as const) {
      assert.equal((await app.inject({ method, url: `/workspaces/workspace/instance/api/credential/${suffix}`, payload })).statusCode, 200)
      assert.equal((await app.inject({ method, url: `/workspaces/workspace/instance/api/credential/${suffix}?location[directory]=/other`, payload })).statusCode, 403)
    }
    assert.equal(requestCount(), 3)
    assert.equal((await app.inject({ method: "POST", url: "/workspaces/workspace/instance/api/credential/account/export" })).statusCode, 403)
  })

  it("validates prompt file ownership before translating root, worktree, and Windows URIs", async () => {
    const mappings = {
      "/repo/notes.txt": "/home/dev/repo/notes.txt",
      "/repo/worktree/notes.txt": "/home/dev/worktree/notes.txt",
      "C:/repo/notes.txt": "/mnt/c/repo/notes.txt",
    }
    const { app, servicePathCalls, requestCount } = await harness("/repo/worktree", {}, {}, "/repo", "/repo", mappings)
    const malformed = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/session-1/prompt",
      payload: { text: "read this", files: [{ uri: "file:///%ZZ" }] },
    })
    assert.equal(malformed.statusCode, 400)

    const foreign = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/session-1/prompt",
      payload: { text: "read this", files: [{ uri: "file:///other/secret.txt" }] },
    })
    assert.equal(foreign.statusCode, 403)
    const traversed = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/session-1/prompt",
      payload: { text: "read this", files: [{ uri: "file:///repo/worktree/../../other/secret.txt" }] },
    })
    assert.equal(traversed.statusCode, 403)
    assert.equal(requestCount(), 0)
    assert.deepEqual(servicePathCalls, [])

    const owned = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/session-1/prompt",
      payload: { text: "read this", files: [
        { uri: "file:///repo/notes.txt" },
        { uri: "file:///repo/worktree/notes.txt" },
        { uri: "file:///C:/repo/notes.txt" },
      ] },
    })
    assert.equal(owned.statusCode, 200)
    assert.deepEqual(JSON.parse(owned.body).body.files.map((file: { uri: string }) => file.uri), [
      "file:///home/dev/repo/notes.txt",
      "file:///home/dev/worktree/notes.txt",
      "file:///mnt/c/repo/notes.txt",
    ])
    assert.deepEqual(servicePathCalls, Object.keys(mappings))
    assert.equal(requestCount(), 1)
  })

  it("forwards the supported inline-file limit and rejects larger prompt files before upstream", async () => {
    const { app, requestCount } = await harness()
    const acceptedUri = `data:application/octet-stream;base64,${Buffer.alloc(
      PROMPT_INLINE_FILE_LIMITS.maxFileBytes,
    ).toString("base64")}`
    const accepted = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/session-1/prompt",
      payload: { text: "inspect", files: [{ name: "accepted.bin", uri: acceptedUri }] },
    })
    assert.equal(accepted.statusCode, 200)
    assert.equal(JSON.parse(accepted.body).body.files[0].uri.length, acceptedUri.length)
    assert.equal(requestCount(), 1)

    const rejected = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/session-1/prompt",
      payload: {
        text: "inspect",
        files: [{
          name: "rejected.bin",
          uri: `data:application/octet-stream;base64,${Buffer.alloc(
            PROMPT_INLINE_FILE_LIMITS.maxFileBytes + 1,
          ).toString("base64")}`,
        }],
      },
    })
    assert.equal(rejected.statusCode, 413)
    assert.equal(requestCount(), 1)
  })

  it("keeps the larger parser budget scoped to prompt requests", async () => {
    const { app, requestCount } = await harness()
    const response = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/session/session-1/command",
      payload: { name: "fixture", text: "x".repeat(1024 * 1024) },
    })
    assert.equal(response.statusCode, 413)
    assert.equal(requestCount(), 0)
  })

  it("bounds filesystem list targets to owned worktrees before translating them", async () => {
    const mappings = {
      "/repo/sibling": "/home/dev/repo/sibling",
      "/repo/worktree/src": "/home/dev/worktree/src",
    }
    const { app, servicePathCalls, requestCount } = await harness(
      "/repo/worktree",
      {},
      {},
      "/repo",
      "/repo",
      mappings,
    )

    const owned = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/fs/list?location%5Bdirectory%5D=%2Frepo%2Fworktree&path=src",
    })
    assert.equal(owned.statusCode, 200)
    const upstreamUrl = new URL(JSON.parse(owned.body).url, "http://upstream")
    assert.equal(upstreamUrl.pathname, "/api/fs/list")
    assert.equal(upstreamUrl.searchParams.get("location[directory]"), "/repo/worktree")
    assert.equal(upstreamUrl.searchParams.get("path"), "/home/dev/worktree/src")
    assert.deepEqual(servicePathCalls, ["/repo/worktree/src"])
    assert.equal(requestCount(), 1)

    const sibling = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/fs/list?location%5Bdirectory%5D=%2Frepo%2Fworktree&path=..%2Fsibling",
    })
    assert.equal(sibling.statusCode, 200)
    assert.equal(new URL(JSON.parse(sibling.body).url, "http://upstream").searchParams.get("path"), "/home/dev/repo/sibling")

    for (const pathValue of ["../../../other", "/other"]) {
      const foreign = await app.inject({
        method: "GET",
        url: `/workspaces/workspace/instance/api/fs/list?path=${encodeURIComponent(pathValue)}`,
      })
      assert.equal(foreign.statusCode, 403)
    }
    const duplicate = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/fs/list?path=src&path=test",
    })
    assert.equal(duplicate.statusCode, 400)
    const nul = await app.inject({
      method: "GET",
      url: "/workspaces/workspace/instance/api/fs/list?path=src%00secret",
    })
    assert.equal(nul.statusCode, 400)
    assert.equal(requestCount(), 2)
  })

  it("defaults and validates only schema-defined imported session locations", async () => {
    const { app, requestCount } = await harness()
    const accepted = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/experimental/session/import",
      payload: {
        info: { id: "session-1", metadata: { location: { directory: "/other" } } },
        messages: [{
          type: "location-switched",
          location: { directory: "/repo/worktree" },
          previous: { location: null },
          metadata: { location: { directory: "/other" } },
          content: [{ type: "tool", state: { input: { location: "/other" } } }],
        }],
      },
    })
    assert.equal(accepted.statusCode, 200)
    const body = JSON.parse(accepted.body).body
    assert.deepEqual(body.location, { directory: "/repo" })
    assert.deepEqual(body.info.location, { directory: "/repo" })
    assert.deepEqual(body.messages[0].previous.location, { directory: "/repo" })
    assert.deepEqual(body.messages[0].metadata.location, { directory: "/other" })
    assert.equal(body.messages[0].content[0].state.input.location, "/other")

    const obsolete = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/experimental/session/import",
      payload: {
        info: { id: "old-selector", location: { directory: "/repo", workspaceID: "owned-location" } },
        messages: [],
      },
    })
    assert.equal(obsolete.statusCode, 400)

    const rejected = await app.inject({
      method: "POST",
      url: "/workspaces/workspace/instance/api/experimental/session/import",
      payload: {
        info: { id: "session-2", location: { directory: "/repo" } },
        messages: [{ type: "location-switched", location: { directory: "/repo/worktree" }, previous: { location: { directory: "/other" } } }],
      },
    })
    assert.equal(rejected.statusCode, 403)
    assert.equal(requestCount(), 1)
  })

  it("never sends workspace credentials to an encoded or backslash foreign origin", async () => {
    const foreign = Fastify()
    apps.push(foreign)
    const credentials: unknown[] = []
    foreign.all("/*", async (request) => credentials.push(request.headers.authorization))
    await foreign.listen({ host: "127.0.0.1", port: 0 })
    const address = foreign.server.address()
    assert.ok(address && typeof address === "object")

    const { app, requestCount } = await harness()
    for (const prefix of ["%2F%2F", "%5C%5C"]) {
      const proxyResponse: Awaited<ReturnType<typeof app.inject>> = await app.inject({
        method: "GET",
        url: `/workspaces/workspace/instance/${prefix}127.0.0.1:${address.port}/steal`,
      })
      assert.equal(proxyResponse.statusCode, 400)
      assert.doesNotMatch(proxyResponse.body, /internal-secret/)
    }
    assert.equal(requestCount(), 0)
    assert.deepEqual(credentials, [])
  })
})

it("redacts secret-bearing fields recursively", () => {
  assert.deepEqual(redactSecrets({
    authorization: "Basic internal-secret",
    apiKey: "key-value",
    nested: { authorizationCode: "code-value", password: "password-value", safe: "visible", retries: 2 },
    items: [{ accessToken: "token-value" }, { clientSecret: "secret-value" }],
  }), {
    authorization: "<redacted>",
    apiKey: "<redacted>",
    nested: { authorizationCode: "<redacted>", password: "<redacted>", safe: "visible", retries: 2 },
    items: [{ accessToken: "<redacted>" }, { clientSecret: "<redacted>" }],
  })
})
