import { AgentSessionDispatcher, OpenCodeAgentAdapter } from "../lib/agent-session-dispatch.js"
import type { AuthManager } from "../auth/manager.js"
import { BackgroundProcessManager } from "../background-processes/manager.js"
import { ClientConnectionManager } from "../clients/connection-manager.js"
import { EventBus } from "../events/bus.js"
import Fastify from "fastify"
import type { FastifyInstance, FastifyRequest } from "fastify"
import { FileSystemBrowser } from "../filesystem/browser.js"
import { InstanceStore } from "../storage/instance-store.js"
import type { Logger } from "../logger.js"
import { ModelThrottle } from "../model-throttle.js"
import { NotifyRegistry } from "../notify/registry.js"
import { PluginChannelManager } from "../plugins/channel.js"
import type { PreviewManager } from "../previews/manager.js"
import type { RemoteProxySessionManager } from "./remote-proxy.js"
import { ServerMeta } from "../api-types.js"
import type { SettingsService } from "../settings/service.js"
import type { SideCarManager } from "../sidecars/manager.js"
import type { SpeechService } from "../speech/service.js"
import type { StarGuardJwtHandler } from "../auth/starguard-jwt.js"
import { VoiceModeManager } from "../plugins/voice-mode.js"
import { WorkspaceManager } from "../workspaces/manager.js"
import cors from "@fastify/cors"
import fs from "fs"
import { getAllTokidappSockets } from "./ws-socket-registry.js"
import { getTokidappDb } from "../lib/db.js"
import { injectUiRuntimeConfig, proxyToDevServer, setupDevProxy, setupStaticUi } from "./http-static-ui.js"
import { isGitGraphPath, registerGitGraphRoutes } from "./routes/git-graph.js"
import { isMultiUserChatPath, isOwnerIdentity } from "../auth/owner-allowlist.js"
import { isUnderstandDashboardPath, registerUnderstandDashboardRoutes } from "./routes/understand-dashboard.js"
import path from "path"
import { registerAgentSessionRoutes } from "./routes/agent-sessions.js"
import { registerAuthRoutes } from "./routes/auth.js"
import { registerBackgroundProcessRoutes } from "./routes/background-processes.js"
import { registerChoiceRoutes } from "./routes/choices.js"
import { registerConfigFileRoutes } from "./routes/config-files.js"
import { registerEventRoutes } from "./routes/events.js"
import { registerFileUploadRoutes, registerRecordingRoutes, registerTokidappRoutes, registerTokidappWebSocket, registerVoiceRealtimeWebSocket } from "./routes/tokidapp.js"
import { registerFilesystemRoutes } from "./routes/filesystem.js"
import { registerInstanceProxyRoutes } from "./http-proxy-instance.js"
import { registerLeaseRoutes } from "./routes/leases.js"
import { registerLocalEngineRoutes } from "./routes/local-engine.js"
import { registerLocalLlmRoutes } from "./routes/local-llm.js"
import { registerMetaRoutes } from "./routes/meta.js"
import { registerModelSyncRoutes } from "./routes/model-sync.js"
import { registerNotificationRoutes } from "./routes/notifications.js"
import { registerPluginRoutes } from "./routes/plugin.js"
import { registerPreviewProxyRoutes, setupPreviewWebSocketProxy } from "./http-proxy-preview.js"
import { registerPreviewRoutes } from "./routes/previews.js"
import { registerRefreshModelsRoutes } from "./routes/refresh-models.js"
import { registerRemoteProxyRoutes } from "./routes/remote-proxy.js"
import { registerRemoteServerRoutes } from "./routes/remote-servers.js"
import { registerSettingsRoutes } from "./routes/settings.js"
import { registerSideCarProxyRoutes, setupSideCarWebSocketProxy } from "./http-proxy-sidecar.js"
import { registerSideCarRoutes } from "./routes/sidecars.js"
import { registerSidecarProxyMiddleware } from "./routes/sidecar-proxy-middleware.js"
import { registerSpeechRoutes } from "./routes/speech.js"
import { registerStorageRoutes } from "./routes/storage.js"
import { registerTokidappDirectRoutes } from "./routes/tokidapp-direct.js"
import { registerTunnelRecoveryRoutes } from "./routes/tunnel-recovery.js"
import { registerUnderstandAnythingRoutes } from "./routes/understand-anything.js"
import { registerWikiLintRoutes } from "./routes/wiki-lint.js"
import { registerWorkspaceRoutes } from "./routes/workspaces.js"
import { registerWorktreeRoutes } from "./routes/worktrees.js"
import { registerChannelMonitorRoutes } from "./routes/channel-monitor.js"
import { ChannelMonitorService } from "../monitor/service.js"
import { LocalEngineStore } from "../local-engine/store.js"
import { activeRuns } from "./routes/local-engine-process.js"
import replyFrom from "@fastify/reply-from"
import { sendUnauthorized, wantsHtml } from "../auth/http-auth.js"
import { tryBootstrapCloudflareAccessSession } from "../auth/auth-provider.js"
import { validateNomadWorksPMAConfig } from "../plugins/tokidapp/concierge/nomadworks-pma-realtime.js"

// reply-from treats timeout 0 as unset and defaults to 10s — too short for LLM routes (summarize, command).
const INSTANCE_PROXY_HTTP_TIMEOUT_MS = 600_000

interface HttpServerDeps {
  bindHost: string
  bindPort: number
  /** When bindPort is 0, try this first. */
  defaultPort: number
  protocol: "http" | "https"
  httpsOptions?: { key: string | Buffer; cert: string | Buffer; ca?: string | Buffer }
  workspaceManager: WorkspaceManager
  settings: SettingsService
  fileSystemBrowser: FileSystemBrowser
  eventBus: EventBus
  serverMeta: ServerMeta
  instanceStore: InstanceStore
  speechService: SpeechService
  sidecarManager: SideCarManager
  previewManager: PreviewManager
  authManager: AuthManager
  starGuardJwtHandler?: StarGuardJwtHandler
  clientConnectionManager: ClientConnectionManager
  pluginChannel: PluginChannelManager
  voiceModeManager: VoiceModeManager
  remoteProxySessionManager: RemoteProxySessionManager
  uiStaticDir: string
  uiDevServerUrl?: string
  logger: Logger
}

interface HttpServerStartResult {
  port: number
  url: string
  displayHost: string
}

export function createHttpServer(deps: HttpServerDeps) {
  // Fastify's type-level RawServer inference gets noisy when toggling HTTP vs HTTPS.
  // We keep the runtime behavior correct and cast the instance to a generic FastifyInstance.
  const app = Fastify(
    ({
      logger: false,
      trustProxy: true,
      ...(deps.protocol === "https" && deps.httpsOptions ? { https: deps.httpsOptions } : {}),
    } as unknown) as any,
  ) as unknown as FastifyInstance
  const proxyLogger = deps.logger.child({ component: "proxy" })
  const apiLogger = deps.logger.child({ component: "http" })
  const sseLogger = deps.logger.child({ component: "sse" })
  const modelThrottle = new ModelThrottle()
  const agentSessionDispatcher = new AgentSessionDispatcher(
    new OpenCodeAgentAdapter(deps.workspaceManager),
    undefined,
    deps.logger.child({ component: "agent-sessions" }),
  )

  async function checkStarGuardJwt(request: FastifyRequest, pathname: string): Promise<boolean> {
    const handler = deps.starGuardJwtHandler
    if (!handler?.isEnabled()) return false

    let token: string | null = null
    const authHeader = Array.isArray(request.headers.authorization)
      ? request.headers.authorization[0]
      : request.headers.authorization
    if (authHeader?.startsWith("Bearer ")) {
      token = authHeader.slice("Bearer ".length).trim()
    }

    if (!token) {
      const query = request.query as { token?: string; starguard_token?: string } | undefined
      token = query?.starguard_token?.trim() || query?.token?.trim() || null
    }

    if (!token) return false
    const payload = await handler.verify(token)
    if (!payload) return false
    // StarWorld chat is multi-user; everything else is the instance owner's CodeNomad.
    return isMultiUserChatPath(pathname) || isOwnerIdentity(payload)
  }

  const sseClients = new Set<() => void>()
  const registerSseClient = (cleanup: () => void) => {
    sseClients.add(cleanup)
    return () => sseClients.delete(cleanup)
  }
  const closeSseClients = () => {
    for (const cleanup of Array.from(sseClients)) {
      cleanup()
    }
    sseClients.clear()
  }

  app.addHook("onRequest", (request, _reply, done) => {
    ;(request as FastifyRequest & { __logMeta?: { start: bigint } }).__logMeta = {
      start: process.hrtime.bigint(),
    }
    done()
  })

  app.addHook("onResponse", (request, reply, done) => {
    const meta = (request as FastifyRequest & { __logMeta?: { start: bigint } }).__logMeta
    const durationMs = meta ? Number((process.hrtime.bigint() - meta.start) / BigInt(1_000_000)) : undefined
    const base = {
      method: request.method,
      url: request.url,
      status: reply.statusCode,
      durationMs,
    }
    apiLogger.debug(base, "HTTP request completed")
    if (apiLogger.isLevelEnabled("trace")) {
      const pathOnly = (request.raw.url ?? request.url).split("?")[0] ?? ""
      if (pathOnly === "/api/agent-sessions" || pathOnly.startsWith("/api/agent-sessions/")) {
        apiLogger.trace({ ...base, params: request.params, query: request.query, body: "<redacted>" }, "HTTP request payload")
      } else {
        apiLogger.trace({ ...base, params: request.params, query: request.query, body: request.body }, "HTTP request payload")
      }
    }
    done()
  })

  const allowedDevOrigins = new Set(["http://localhost:3000", "http://127.0.0.1:3000"])
  const isLoopbackHost = (host: string) => host === "127.0.0.1" || host === "::1" || host.startsWith("127.")

  const getStarGuardOrigins = (): Set<string> => {
    const origins = new Set<string>()
    const candidates = [
      process.env.STARGUARD_PUBLIC_URL,
      process.env.STARGUARD_BASE_URL,
      process.env.NEXT_PUBLIC_APP_URL,
      "https://tokenizin.com",
      "https://chat.tokenizin.com",
    ]
    for (const candidate of candidates) {
      if (!candidate?.trim()) continue
      try {
        const raw = candidate.trim()
        const withScheme = raw.startsWith("http://") || raw.startsWith("https://") ? raw : `https://${raw}`
        origins.add(new URL(withScheme).origin)
      } catch {
        // ignore malformed URLs
      }
    }
    return origins
  }

  const getSelfOrigins = (): Set<string> => {
    const origins = new Set<string>()
    const candidates: Array<string | undefined> = [deps.serverMeta.localUrl, deps.serverMeta.remoteUrl]
    for (const candidate of candidates) {
      if (!candidate) continue
      try {
        origins.add(new URL(candidate).origin)
      } catch {
        // ignore
      }
    }
    for (const addr of deps.serverMeta.addresses ?? []) {
      try {
        origins.add(new URL(addr.remoteUrl).origin)
      } catch {
        // ignore
      }
    }
    return origins
  }

  app.register(cors, {
    origin: (origin, cb) => {
      if (!origin) {
        cb(null, true)
        return
      }

      const selfOrigins = getSelfOrigins()
      if (selfOrigins.has(origin)) {
        cb(null, true)
        return
      }

       if (allowedDevOrigins.has(origin)) {
         cb(null, true)
         return
       }

       const starGuardOrigins = getStarGuardOrigins()
       if (starGuardOrigins.has(origin)) {
         cb(null, true)
         return
       }

       // When we bind to a non-loopback host (e.g., 0.0.0.0 or LAN IP), allow cross-origin UI access.
       if (deps.bindHost === "0.0.0.0" || !isLoopbackHost(deps.bindHost)) {
         cb(null, true)
         return
       }


      cb(null, false)
    },
    credentials: true,
  })

  // Prefer Node http for localhost OpenCode proxy (avoids Bun/undici pool quirks on loopback).
  app.register(replyFrom, {
    contentTypesToEncode: [],
    undici: false as any,
    http: {
      requestOptions: {
        timeout: INSTANCE_PROXY_HTTP_TIMEOUT_MS,
      },
    },
  })

  const backgroundProcessManager = new BackgroundProcessManager({
    workspaceManager: deps.workspaceManager,
    eventBus: deps.eventBus,
    logger: deps.logger.child({ component: "background-processes" }),
  })

  const notifyRegistry = new NotifyRegistry()
  // One store shared by the local-engine routes and the monitor: it caches sessions.json in memory.
  const localEngineStore = new LocalEngineStore(deps.settings.getDataDir())
  const channelMonitor = new ChannelMonitorService({
    eventBus: deps.eventBus,
    notifyRegistry,
    logger: deps.logger.child({ component: "channel-monitor" }),
    codenomad: { store: localEngineStore, isRunning: (id) => activeRuns.has(id) },
    opencode: {
      listWorkspaces: () => deps.workspaceManager.list(),
      getPort: (id) => deps.workspaceManager.getInstancePort(id),
      getAuthorization: (id) => deps.workspaceManager.getInstanceAuthorizationHeader(id),
    },
  })
  channelMonitor.start()

  notifyRegistry.setBroadcast((envelope) => {
    // Broadcast to all connected tokidapp WS sockets
    for (const [, socket] of getAllTokidappSockets()) {
      try {
        socket.send(JSON.stringify(envelope))
      } catch {
        // Socket may have disconnected; unregister will clean up
      }
    }
  })

  registerAuthRoutes(app, { authManager: deps.authManager, starGuardJwtHandler: deps.starGuardJwtHandler })

  app.addHook("preHandler", async (request, reply) => {
    if (request.method === "OPTIONS") {
      return
    }

    const rawUrl = request.raw.url ?? request.url
    const pathname = (rawUrl.split("?")[0] ?? "").trim()

    const publicApiPaths = new Set(["/api/auth/login", "/api/auth/quick-login", "/api/auth/token", "/api/auth/status", "/api/auth/logout", "/api/build-stamp", "/api/tokidapp/status", "/api/tokidapp/files/proxy", "/api/client-connections/pong"])
    const publicApiPrefixes = ["/api/tokidapp/files/local/", "/api/tokidapp/files/generated/"]
    const publicPagePaths = new Set(["/login", "/auth/starguard", "/constellation"])
    if (deps.authManager.isTokenBootstrapEnabled()) {
      publicPagePaths.add("/auth/token")
    }

    const isLoopbackRemoteProxyDelete =
      request.method === "DELETE" &&
      pathname.startsWith("/api/remote-proxy/sessions/") &&
      deps.authManager.isLoopbackRequest(request)

    if (publicApiPaths.has(pathname) || publicPagePaths.has(pathname) || isLoopbackRemoteProxyDelete) {
      return
    }

    // Check dynamic public API path prefixes (routes with path params)
    for (const prefix of publicApiPrefixes) {
      if (pathname.startsWith(prefix)) {
        return
      }
    }

    // Machine-dispatch routes perform their complete API-key gate in the route
    // so rejected/malformed requests also produce exactly one audit event.
    // Human cookies are intentionally not accepted by that route.
    if (pathname === "/api/agent-sessions" || pathname.startsWith("/api/agent-sessions/")) {
      return
    }

    let session = deps.authManager.getSessionFromRequest(request)
    if (!session) {
      tryBootstrapCloudflareAccessSession(request, reply, deps.authManager)
      session = deps.authManager.getSessionFromRequest(request)
    }

    // The Understand-Anything dashboard page and the data files it fetches from the site root live
    // outside /api/ but expose project data, so they need a session like API routes do.
    const isUnderstandAnythingPath = isUnderstandDashboardPath(pathname)
    // The Git Graph drawer pages/assets live outside /api/ but read repo data — same gate.
    const requiresAuthForApi = pathname.startsWith("/api/") || pathname.startsWith("/workspaces/") || pathname.startsWith("/sidecars/") || pathname.startsWith("/previews/") || isUnderstandAnythingPath || isGitGraphPath(pathname)
    if (requiresAuthForApi && !session) {
      // Allow StarGuard JWT (Authorization: Bearer <token>).
      if (await checkStarGuardJwt(request, pathname)) {
        return
      }

      // Allow OpenCode plugin -> CodeNomad calls with per-instance basic auth.
      const pluginMatch = pathname.match(/^\/workspaces\/([^/]+)\/plugin(?:\/|$)/)
      if (pluginMatch) {
        const workspaceId = pluginMatch[1]
        const expected = deps.workspaceManager.getInstanceAuthorizationHeader(workspaceId)
        const provided = Array.isArray(request.headers.authorization)
          ? request.headers.authorization[0]
          : request.headers.authorization

        if (expected && provided && provided === expected) {
          return
        }
      }

      sendUnauthorized(request, reply)
      return
    }

    if (!session && wantsHtml(request)) {
      reply.redirect("/login")
      return
    }
  })

  app.get("/", async (request, reply) => {
    let session = deps.authManager.getSessionFromRequest(request)
    if (!session && tryBootstrapCloudflareAccessSession(request, reply, deps.authManager)) {
      session = deps.authManager.getSessionFromRequest(request)
    }
    if (!session) {
      reply.redirect("/login")
      return
    }

    if (deps.uiDevServerUrl) {
      await proxyToDevServer(request, reply, deps.uiDevServerUrl)
      return
    }

    const uiDir = deps.uiStaticDir
    const indexPath = path.join(uiDir, "index.html")
    if (uiDir && fs.existsSync(indexPath)) {
      reply.type("text/html").send(injectUiRuntimeConfig(fs.readFileSync(indexPath, "utf-8")))
      return
    }

    reply.code(404).send({ message: "UI bundle missing" })
  })

  // ── Constellation Convergence — 3D particle animation prototype ───────
  // Public route (no auth gate) serving the standalone HTML prototype.
  // The file lives in the UI's public dir and is copied to dist by Vite.
  // Accessible at /constellation on the tunnel (codenomad.tokenizin.com/constellation).
  app.get("/constellation", async (request, reply) => {
    const uiDir = deps.uiStaticDir
    const htmlPath = path.join(uiDir, "constellation-convergence.html")
    if (uiDir && fs.existsSync(htmlPath)) {
      reply.type("text/html").send(fs.readFileSync(htmlPath, "utf-8"))
      return
    }
    reply.code(404).send({ message: "Constellation prototype not found in UI bundle" })
  })

  registerWorkspaceRoutes(app, { workspaceManager: deps.workspaceManager })
  registerSettingsRoutes(app, { settings: deps.settings, logger: apiLogger })
  registerFilesystemRoutes(app, { fileSystemBrowser: deps.fileSystemBrowser })
  registerConfigFileRoutes(app)
  registerMetaRoutes(app, { serverMeta: deps.serverMeta })
  registerTunnelRecoveryRoutes(app)
  registerEventRoutes(app, {
    eventBus: deps.eventBus,
    registerClient: registerSseClient,
    logger: sseLogger,
    connectionManager: deps.clientConnectionManager,
  })
  registerWorktreeRoutes(app, { workspaceManager: deps.workspaceManager })
  registerLeaseRoutes(app, { getLeaseManager: () => deps.workspaceManager.getLeaseManager(), logger: apiLogger })
  registerStorageRoutes(app, {
    instanceStore: deps.instanceStore,
    eventBus: deps.eventBus,
    workspaceManager: deps.workspaceManager,
  })
  registerRemoteServerRoutes(app, { logger: apiLogger })
  registerRemoteProxyRoutes(app, { logger: proxyLogger, sessionManager: deps.remoteProxySessionManager })
  registerSpeechRoutes(app, { speechService: deps.speechService })
  registerLocalLlmRoutes(app)
  registerSideCarRoutes(app, { sidecarManager: deps.sidecarManager })
  registerPreviewRoutes(app, { previewManager: deps.previewManager })
  registerSideCarProxyRoutes(app, {
    sidecarManager: deps.sidecarManager,
    authManager: deps.authManager,
    starGuardJwtHandler: deps.starGuardJwtHandler,
    logger: proxyLogger,
  })
  registerPreviewProxyRoutes(app, { previewManager: deps.previewManager, logger: proxyLogger })
  setupSideCarWebSocketProxy(app, {
    sidecarManager: deps.sidecarManager,
    authManager: deps.authManager,
    starGuardJwtHandler: deps.starGuardJwtHandler,
    logger: proxyLogger,
  })
  setupPreviewWebSocketProxy(app, {
    previewManager: deps.previewManager,
    authManager: deps.authManager,
    logger: proxyLogger,
  })
  registerTokidappWebSocket(app, deps.starGuardJwtHandler)
  registerVoiceRealtimeWebSocket(app, deps.starGuardJwtHandler, deps.authManager)
  registerPluginRoutes(app, {
    workspaceManager: deps.workspaceManager,
    eventBus: deps.eventBus,
    logger: proxyLogger,
    channel: deps.pluginChannel,
    voiceModeManager: deps.voiceModeManager,
  })
  registerBackgroundProcessRoutes(app, { backgroundProcessManager })
  registerNotificationRoutes(app, { notifyRegistry })
  registerChannelMonitorRoutes(app, { channelMonitor })
  registerChoiceRoutes(app, { eventBus: deps.eventBus })
  registerWikiLintRoutes(app)
  registerRefreshModelsRoutes(app)
  registerUnderstandAnythingRoutes(app)
  registerUnderstandDashboardRoutes(app)
  registerGitGraphRoutes(app, { workspaceManager: deps.workspaceManager, logger: deps.logger.child({ component: "gitgraph" }) })
  registerModelSyncRoutes(app)
  registerAgentSessionRoutes(app, { dispatcher: agentSessionDispatcher, logger: deps.logger.child({ component: "agent-sessions" }) })
  registerLocalEngineRoutes(app, { settings: deps.settings, workspaceManager: deps.workspaceManager, starGuardJwtHandler: deps.starGuardJwtHandler, store: localEngineStore })
  registerInstanceProxyRoutes(app, { workspaceManager: deps.workspaceManager, logger: proxyLogger, modelThrottle })
  app.get("/api/model-throttle/metrics", async (_request, reply) => {
    reply.send({ config: modelThrottle.getConfig(), metrics: modelThrottle.getMetrics() })
  })
  registerTokidappRoutes(app, deps.starGuardJwtHandler)
  registerRecordingRoutes(app)
  registerFileUploadRoutes(app)
  // Direct DB-backed routes (registered BEFORE sidecar proxy to take precedence)
  registerTokidappDirectRoutes(app, deps.starGuardJwtHandler)
  registerSidecarProxyMiddleware(app)

  if (deps.uiDevServerUrl) {
    setupDevProxy(app, deps.uiDevServerUrl, deps.authManager, deps.previewManager, proxyLogger)
  } else {
    setupStaticUi(app, deps.uiStaticDir, deps.authManager, deps.previewManager, proxyLogger)
  }

  // Initialize DB connection pool on server start
  if (process.env.DATABASE_URL) {
    try {
      getTokidappDb()
      console.log('[http-server] DB connection pool initialized')
    } catch (err) {
      console.warn('[http-server] Failed to initialize DB pool:', err)
      console.warn('[http-server] TokiDAPP persistence will be degraded')
    }
  } else {
    console.log('[http-server] No DATABASE_URL — TokiDAPP persistence via proxy')
  }

  return {
    instance: app,
    start: async (): Promise<HttpServerStartResult> => {
      const pmaValidation = validateNomadWorksPMAConfig()
      if (!pmaValidation.ok) {
        const logger = deps.logger.child({ component: "nomadworks-pma" })
        pmaValidation.errors.forEach((err) => logger.warn(err))
      }

      const attemptListen = async (requestedPort: number) => {
        const addressInfo = await app.listen({ port: requestedPort, host: deps.bindHost })
        return { addressInfo, requestedPort }
      }

      const autoPortRequested = deps.bindPort === 0
      const primaryPort = autoPortRequested ? deps.defaultPort : deps.bindPort

      const shouldRetryWithEphemeral = (error: unknown) => {
        if (!autoPortRequested) return false
        const err = error as NodeJS.ErrnoException | undefined
        return Boolean(err && err.code === "EADDRINUSE")
      }

      let listenResult

      try {
        listenResult = await attemptListen(primaryPort)
      } catch (error) {
        if (!shouldRetryWithEphemeral(error)) {
          throw error
        }
        deps.logger.warn({ err: error, port: primaryPort }, "Preferred port unavailable, retrying on ephemeral port")
        listenResult = await attemptListen(0)
      }

      let actualPort = listenResult.requestedPort

      if (typeof listenResult.addressInfo === "string") {
        try {
          const parsed = new URL(listenResult.addressInfo)
          actualPort = Number(parsed.port) || listenResult.requestedPort
        } catch {
          actualPort = listenResult.requestedPort
        }
      } else {
        const address = app.server.address()
        if (typeof address === "object" && address) {
          actualPort = address.port
        }
      }

      const displayHost = deps.bindHost === "127.0.0.1" ? "localhost" : deps.bindHost
      const serverUrl = `${deps.protocol}://${displayHost}:${actualPort}`

      deps.logger.info({ port: actualPort, host: deps.bindHost, protocol: deps.protocol }, "HTTP server listening")

      return { port: actualPort, url: serverUrl, displayHost }
    },
    stop: () => {
      closeSseClients()
      return app.close()
    },
  }
}
