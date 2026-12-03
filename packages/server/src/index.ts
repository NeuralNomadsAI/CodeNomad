/**
 * CLI entry point.
 * For now this only wires the typed modules together; actual command handling comes later.
 */
import { Command, InvalidArgumentError, Option } from "commander"
import type { IncomingMessage, ServerResponse } from "http"
import path from "path"
import { fileURLToPath } from "url"
import { createRequire } from "module"
import { createHttpServer } from "./server/http-server"
import { parseAllowedOrigins } from "./server/direct-origin"
import { verifiedHttpsOrigins } from "./remote-control/direct-https"
import { sessionTimeoutMs } from "./auth/session-manager"
import { PanelExtensionStore } from "./panel-extensions/store"
import { WorkspaceManager } from "./workspaces/manager"
import { resolveConfigLocation } from "./config/location"
import { TemporaryFolderRegistry } from "./workspaces/temporary-workspaces"
import { SettingsService } from "./settings/service"
import { BinaryResolver } from "./settings/binaries"
import { prepareForeignProbe } from "./opencode-update/shared-installation"
import { FileSystemBrowser } from "./filesystem/browser"
import { EventBus } from "./events/bus"
import { ServerMeta } from "./api-types"
import { CODENOMAD_API_CONTRACT, CODENOMAD_CAPABILITIES } from "./meta-contract"
import { InstanceStore } from "./storage/instance-store"
import { InstanceEventBridge } from "./workspaces/instance-events"
import { createLogger } from "./logger"
import { serverLogFile } from "./log-file"
import { launchInBrowser } from "./launcher"
import { resolveUi } from "./ui/remote-ui"
import { AuthManager, BOOTSTRAP_TOKEN_STDOUT_PREFIX, DEFAULT_AUTH_COOKIE_NAME, DEFAULT_AUTH_USERNAME } from "./auth/manager"
import { handleManagedSessionControl } from "./auth/managed-session-control"
import { resolveHttpsOptions } from "./server/tls"
import { RemoteProxySessionManager } from "./server/remote-proxy"
import { RemoteServerBrowseManager } from "./codenomad-servers/browse-manager"
import { LiveVoiceGateway } from "./speech/live-voice-gateway"
import { resolveNetworkAddresses, resolveRemoteAddresses } from "./server/network-addresses"
import { nativeServiceStarter } from "./workspaces/native-service-start"
import { acceptsIpv4Loopback, resolveAutomationBridgeUrl, resolvePluginBaseUrl, resolvePreferredRemoteListener } from "./server/listener-base-url"
import { formatHostForUrl, hasIPv6Zone, isLoopbackHost, isWildcardHost, normalizeNetworkHost } from "./server/network-host"
import { resolveUpdateFeed, startPreviewReleaseMonitor } from "./releases/dev-release-monitor"
import { SpeechService } from "./speech/service"
import { SideCarManager } from "./sidecars/manager"
import { PreviewManager } from "./previews/manager"
import { ClientConnectionManager } from "./clients/connection-manager"
import { runCliUpgrade } from "./cli-upgrade"
import { createServerShutdownHandler, guardIncompleteStartup, installShutdownSignalHandlers, installShutdownStdinHandler, orchestrateServerShutdown } from "./shutdown"
import { PermissionReceipts } from "./permissions/receipts"
import { PermissionReceiptStore } from "./permissions/receipt-store"
import { SessionPermissionModes } from "./permissions/session-mode"
import { connectSessionPermissionRefresh } from "./server/routes/session-permission-refresh"
import { SessionCleanupFence } from "./server/session-cleanup-fence"
import { NativeParent } from "./native-parent"
import { PruningLifecycle } from "./opencode/pruning-lifecycle"
import { DesktopPluginLifecycle, prepareDesktopPluginPresence } from "./opencode/desktop-plugin-lifecycle"
import { designRequestRefresher } from "./opencode/design/demand"
import { followMemoryPreference } from "./opencode/memory/preference"
import { resolveDesktopPluginPaths } from "./opencode/desktop-plugin-paths"
import { provisionDesktopPlugins } from "./opencode/desktop-plugin-provisioning"
import { AUTOMATION_BRIDGE_PATH, createAutomationBridgeRegistration, publishAutomationBridge } from "./opencode/automation-plugin"
import { RemoteDeviceRegistry } from "./remote-control/devices"
import { RemoteControlManager } from "./remote-control/manager"
import { readNetworkPolicy, type NetworkPolicy } from "./server/network-policy"
import { RemoteControlOwnerLease } from "./remote-control/owner-lease"
import { WorktreeDeletionFence } from "./workspaces/worktree-session-evacuation"
import { IntegrationCatalogSource } from "./opencode/integrations/catalog"
import { MemoryStore } from "./memory/store"

const require = createRequire(import.meta.url)

const packageJson = require("../package.json") as { version: string }
const __filename = fileURLToPath(import.meta.url)
const __dirname = path.dirname(__filename)
const DEFAULT_UI_STATIC_DIR = path.resolve(__dirname, "../public")

interface CliOptions {
  host: string
  https: boolean
  http: boolean
  httpsPort: number
  httpPort: number
  tlsKeyPath?: string
  tlsCertPath?: string
  tlsCaPath?: string
  tlsSANs?: string
  rootDir: string
  configPath: string
  unrestrictedRoot: boolean
  logLevel?: string
  logDestination?: string
  uiStaticDir: string
  uiDevServer?: string
  uiAutoUpdate: boolean
  uiNoUpdate: boolean
  uiManifestUrl?: string
  launch: boolean
  authUsername: string
  authPassword?: string
  authCookieName: string
  generateToken: boolean
  dangerouslySkipAuth: boolean
  upgrade?: string | boolean
  /** Administrator policy (`network-policy.ts`): the host comes from CODENOMAD_LOCKED_HOST. */
  hostLocked: boolean
  remoteControlDisabled: boolean
}

const DEFAULT_HOST = "127.0.0.1"
const DEFAULT_CONFIG_PATH = "~/.config/codenomad/config.json"
const DEFAULT_HTTPS_PORT = 9898
const DEFAULT_HTTP_PORT = 9899
export function parseBooleanSwitchEnv(name: string, value: string | undefined = process.env[name]): boolean {
  const normalized = (value ?? "").trim().toLowerCase()
  if (["1", "true", "yes", "on"].includes(normalized)) return true
  if (["0", "false", "no", "off", ""].includes(normalized)) return false
  throw new InvalidArgumentError(`${name} must be 1, true, yes, on, 0, false, no, off, or empty (case-insensitive)`)
}

export function parseCliOptions(argv: string[]): CliOptions {
  const program = new Command()
    .name("codenomad")
    .description("CodeNomad CLI server")
    .version(packageJson.version, "-v, --version", "Show the CLI version")
    .addOption(new Option("--host <host>", "Host interface to bind").env("CLI_HOST").default(DEFAULT_HOST))
    .addOption(new Option("--https <enabled>", "Enable HTTPS listener (true|false)").env("CLI_HTTPS").default("true"))
    .addOption(new Option("--http <enabled>", "Enable HTTP listener (true|false)").env("CLI_HTTP").default("false"))
    .addOption(new Option("--https-port <number>", "HTTPS port (0 for auto)").env("CLI_HTTPS_PORT").default(DEFAULT_HTTPS_PORT).argParser(parsePort))
    .addOption(new Option("--http-port <number>", "HTTP port (0 for auto)").env("CLI_HTTP_PORT").default(DEFAULT_HTTP_PORT).argParser(parsePort))
    .addOption(new Option("--tls-key <path>", "TLS private key (PEM)").env("CLI_TLS_KEY"))
    .addOption(new Option("--tls-cert <path>", "TLS certificate (PEM)").env("CLI_TLS_CERT"))
    .addOption(new Option("--tls-ca <path>", "TLS CA chain (PEM)").env("CLI_TLS_CA"))
    .addOption(new Option("--tlsSANs <list>", "Additional TLS SANs (comma-separated)").env("CLI_TLS_SANS"))
    .addOption(
      new Option("--workspace-root <path>", "Restricts root path where workspaces can be opened").env("CLI_WORKSPACE_ROOT").default(process.cwd()),
    )
    .addOption(new Option("--root <path>").env("CLI_ROOT").hideHelp(true))
    .addOption(new Option("--unrestricted-root", "Allow browsing the full filesystem (env: CLI_UNRESTRICTED_ROOT)").default(false))
    .addOption(new Option("--config <path>", "Path to the config file").env("CLI_CONFIG").default(DEFAULT_CONFIG_PATH))
    .addOption(new Option("--log-level <level>", "Log level (trace|debug|info|warn|error)").env("CLI_LOG_LEVEL"))
    .addOption(new Option("--log-destination <path>", "Log destination file (defaults to stdout)").env("CLI_LOG_DESTINATION"))
    .addOption(
      new Option("--ui-dir <path>", "Directory containing the built UI bundle").env("CLI_UI_DIR").default(DEFAULT_UI_STATIC_DIR),
    )
    .addOption(new Option("--ui-dev-server <url>", "Proxy UI requests to a running dev server").env("CLI_UI_DEV_SERVER"))
    .addOption(new Option("--ui-no-update", "Disable remote UI updates (env: CLI_UI_NO_UPDATE)").default(false))
    .addOption(new Option("--ui-auto-update <enabled>", "Enable remote UI updates (true|false)").env("CLI_UI_AUTO_UPDATE").default("true"))
    .addOption(new Option("--ui-manifest-url <url>", "Remote UI manifest URL").env("CLI_UI_MANIFEST_URL"))
    .addOption(new Option("--launch", "Launch the UI in a browser after start (env: CLI_LAUNCH)").default(false))
    .addOption(
      new Option("--username <username>", "Username for server authentication")
        .env("CODENOMAD_SERVER_USERNAME")
        .default(DEFAULT_AUTH_USERNAME),
    )
    .addOption(new Option("--password <password>", "Password for server authentication").env("CODENOMAD_SERVER_PASSWORD"))
    .addOption(
      new Option("--auth-cookie-name <name>", "Cookie name for server authentication")
        .env("CODENOMAD_AUTH_COOKIE_NAME")
        .default(DEFAULT_AUTH_COOKIE_NAME),
    )
    .addOption(
      new Option("--generate-token", "Emit a one-time bootstrap token for desktop (env: CODENOMAD_GENERATE_TOKEN)")
        .default(false),
    )
    .addOption(
      new Option(
        "--dangerously-skip-auth",
        "Disable CodeNomad's internal auth. Use only behind a trusted perimeter (SSO/VPN/etc). (env: CODENOMAD_SKIP_AUTH)",
      )
        .default(false),
    )
    .addOption(new Option("--upgrade [version]", "Upgrade the global CodeNomad CLI server package and exit"))
    .addHelpText("after", "\nArgument-less switch env values: 1/true/yes/on enable; 0/false/no/off/empty disable (case-insensitive, trimmed; unset defaults off). Other values are errors; CLI flags override valid off values.")

  program.parse(argv, { from: "user" })
  const parsed = program.opts<{
    host: string
    https?: string
    http?: string
    httpsPort: number
    httpPort: number
    tlsKey?: string
    tlsCert?: string
    tlsCa?: string
    tlsSANs?: string
    workspaceRoot?: string
    root?: string
    unrestrictedRoot?: boolean
    config: string
    logLevel?: string
    logDestination?: string
    uiDir: string
    uiDevServer?: string
    uiNoUpdate?: boolean
    uiAutoUpdate?: string
    uiManifestUrl?: string
    launch?: boolean
    username: string
    password?: string
    authCookieName: string
    generateToken?: boolean
    dangerouslySkipAuth?: boolean
    upgrade?: string | boolean
  }>()

  const upgrade = parsed.upgrade
  const parseBooleanEnv = (value: string | undefined): boolean => {
    const normalized = (value ?? "").trim().toLowerCase()
    return normalized === "1" || normalized === "true" || normalized === "yes" || normalized === "y" || normalized === "on"
  }

  const resolvedRoot = parsed.workspaceRoot ?? parsed.root ?? process.cwd()

  let policy: NetworkPolicy
  try { policy = readNetworkPolicy() } catch (error) { throw new InvalidArgumentError((error as Error).message) }
  // The administrator's address wins over --host, CLI_HOST and the desktop listening switch.
  const normalizedHost = resolveHost(policy.lockedHost ?? parsed.host, policy.lockedHost ? "CODENOMAD_LOCKED_HOST" : "--host")

  const autoUpdateString = (parsed.uiAutoUpdate ?? "true").trim().toLowerCase()
  const uiAutoUpdate = autoUpdateString === "1" || autoUpdateString === "true" || autoUpdateString === "yes"

  const httpsEnabled = parseBooleanEnv(parsed.https)
  const httpEnabled = parseBooleanEnv(parsed.http)

  if (upgrade === undefined && !httpsEnabled && !httpEnabled) {
    throw new InvalidArgumentError("At least one listener must be enabled (--https or --http)")
  }

  return {
    host: normalizedHost,
    https: httpsEnabled,
    http: httpEnabled,
    httpsPort: parsed.httpsPort,
    httpPort: parsed.httpPort,
    tlsKeyPath: parsed.tlsKey,
    tlsCertPath: parsed.tlsCert,
    tlsCaPath: parsed.tlsCa,
    tlsSANs: parsed.tlsSANs,
    rootDir: resolvedRoot,
    configPath: parsed.config,
    unrestrictedRoot: parseBooleanSwitchEnv("CLI_UNRESTRICTED_ROOT") || Boolean(parsed.unrestrictedRoot),
    logLevel: parsed.logLevel,
    logDestination: parsed.logDestination,
    uiStaticDir: parsed.uiDir,
    uiDevServer: parsed.uiDevServer,
    uiAutoUpdate,
    uiNoUpdate: parseBooleanSwitchEnv("CLI_UI_NO_UPDATE") || Boolean(parsed.uiNoUpdate),
    uiManifestUrl: parsed.uiManifestUrl,
    launch: parseBooleanSwitchEnv("CLI_LAUNCH") || Boolean(parsed.launch),
    authUsername: parsed.username,
    authPassword: parsed.password,
    authCookieName: parsed.authCookieName,
    generateToken: parseBooleanSwitchEnv("CODENOMAD_GENERATE_TOKEN") || Boolean(parsed.generateToken),
    dangerouslySkipAuth: parseBooleanSwitchEnv("CODENOMAD_SKIP_AUTH") || Boolean(parsed.dangerouslySkipAuth),
    upgrade,
    hostLocked: policy.lockedHost !== undefined,
    remoteControlDisabled: policy.remoteControlDisabled,
  }
}

function parsePort(input: string): number {
  const value = Number(input)
  if (!Number.isInteger(value) || value < 0 || value > 65535) {
    throw new InvalidArgumentError("Port must be an integer between 0 and 65535")
  }
  return value
}

export function resolveHost(input: string | undefined, source = "--host"): string {
  const trimmed = input?.trim()
  if (!trimmed) return DEFAULT_HOST

  if (hasIPv6Zone(trimmed)) {
    throw new InvalidArgumentError(`IPv6 zone identifiers are not supported in ${source}`)
  }

  const normalized = normalizeNetworkHost(trimmed)
  if (normalized === "localhost") {
    return DEFAULT_HOST
  }

  return normalized
}

export function programHasArg(argv: string[], flag: string): boolean {
  return argv.some((argument) => argument === flag || argument.startsWith(`${flag}=`))
}

/** The server's own log file, once `main` has resolved it. */
let logFile: string | undefined

async function main() {
  const options = parseCliOptions(process.argv.slice(2))
  if (options.upgrade !== undefined) {
    const version = typeof options.upgrade === "string" ? options.upgrade : undefined
    process.exitCode = await runCliUpgrade(version)
    return
  }

  const configLocation = resolveConfigLocation(options.configPath)
  // An explicit destination replaces stdout and this file alike.
  if (!options.logDestination) logFile = serverLogFile(configLocation.baseDir)
  const logger = createLogger({ level: options.logLevel, destination: options.logDestination, component: "app", file: logFile })
  const workspaceLogger = logger.child({ component: "workspace" })
  const configLogger = logger.child({ component: "config" })
  const eventLogger = logger.child({ component: "events" })
  // The phase names the await a drained event loop interrupted.
  let startupPhase = "preparing configuration"
  const finishStartupGuard = guardIncompleteStartup(process, logger, () => startupPhase)

  const logOptions = {
    ...options,
    authPassword: options.authPassword ? "[REDACTED]" : undefined,
  }

  logger.info({ options: logOptions }, "Starting CodeNomad CLI server")

  if (options.dangerouslySkipAuth) {
    logger.warn(
      "DANGEROUS: internal authentication is disabled (--dangerously-skip-auth / CODENOMAD_SKIP_AUTH).",
    )
  }

  const eventBus = new EventBus(eventLogger)

  const configDir = configLocation.baseDir
  const memoryStore = new MemoryStore(configLocation.baseDir)

  if ((options.tlsKeyPath && !options.tlsCertPath) || (!options.tlsKeyPath && options.tlsCertPath)) {
    throw new InvalidArgumentError("--tls-key and --tls-cert must be provided together")
  }

  const serverMeta: ServerMeta = {
    localUrl: "http://localhost:0",
    remoteUrl: undefined,
    eventsUrl: `/api/events`,
    host: options.host,
    listeningMode: isLoopbackHost(options.host) ? "local" : "all",
    ...(options.hostLocked ? { listeningLocked: true } : {}),
    localPort: 0,
    remotePort: undefined,
    hostLabel: options.host,
    workspaceRoot: options.rootDir,
    addresses: [],
  }

  const authManager = new AuthManager(
    {
      configPath: configLocation.configYamlPath,
      username: options.authUsername,
      password: options.authPassword,
      cookieName: options.authCookieName,
      sessionIdleMs: sessionTimeoutMs(process.env.CODENOMAD_SESSION_IDLE_SECONDS, "CODENOMAD_SESSION_IDLE_SECONDS"),
      sessionAbsoluteMs: sessionTimeoutMs(process.env.CODENOMAD_SESSION_ABSOLUTE_SECONDS, "CODENOMAD_SESSION_ABSOLUTE_SECONDS"),
      generateToken: options.generateToken,
      managedLocal: process.env.CODENOMAD_NATIVE_PARENT === "1",
      dangerouslySkipAuth: options.dangerouslySkipAuth,
    },
    logger.child({ component: "auth" }),
  )

  if (options.generateToken && !options.dangerouslySkipAuth) {
    const token = authManager.issueBootstrapToken()
    if (token) {
      console.log(`${BOOTSTRAP_TOKEN_STDOUT_PREFIX}${token}`)
    }
  }

  const tlsResolution = resolveHttpsOptions({
    enabled: options.https,
    configDir,
    host: options.host,
    tlsKeyPath: options.tlsKeyPath,
    tlsCertPath: options.tlsCertPath,
    tlsCaPath: options.tlsCaPath,
    tlsSANs: options.tlsSANs,
    logger: logger.child({ component: "tls" }),
  })

  const settings = new SettingsService(configLocation, eventBus, configLogger)
  serverMeta.serverId = settings.getServerId()
  serverMeta.apiContract = CODENOMAD_API_CONTRACT
  serverMeta.capabilities = [...CODENOMAD_CAPABILITIES]
  const binaryResolver = new BinaryResolver(settings)
  // Warm the bounded, asynchronous version probe of a foreign PATH OpenCode so
  // synchronous resolution can prefer a managed OpenCode 2 without spawning.
  void prepareForeignProbe().catch(() => {})
  const pruningLifecycle = new PruningLifecycle()
  const nativeParent = new NativeParent()
  const automationLifecycle = new DesktopPluginLifecycle("automation")
  const missionsLifecycle = new DesktopPluginLifecycle("missions")
  const memoryLifecycle = new DesktopPluginLifecycle("memory")
  // Before any lease is created: the native memory tool follows the preference.
  followMemoryPreference(settings, eventBus, memoryLifecycle,
    error => logger.warn({ err: error }, "Failed to publish the memory preference to native plugins"))
  // Missions dispatch through the loopback bridge of the owning backend, desktop or
  // standalone; window/browser automation needs a desktop host. Settles once
  // publication has been attempted, so early connections never skip Missions.
  let missionBridge: "pending" | "published" | "failed" = "pending"
  let settleMissionBridge!: (published: boolean) => void
  const missionBridgeSettled = new Promise<boolean>(resolve => { settleMissionBridge = resolve })
  const reportedProvisioningFailures = new Set<string>()
  const prepareDesktopPlugins: NonNullable<ConstructorParameters<typeof WorkspaceManager>[0]["prepareDesktopPlugins"]> = (launch, connection, deadlineAt) =>
    provisionDesktopPlugins({
      connection,
      logger,
      reported: reportedProvisioningFailures,
      resolvePaths: () => resolveDesktopPluginPaths(connection, launch, deadlineAt),
      install: async paths => {
        const missions = await missionBridgeSettled
        await prepareDesktopPluginPresence(paths, connection.assertCurrent, {
          pruning: pruningLifecycle,
          automation: nativeParent.available ? automationLifecycle : undefined,
          missions: missions ? missionsLifecycle : undefined,
          memory: missions ? memoryLifecycle : undefined,
        }, connection)
      },
    })
  const temporaryFolders = await TemporaryFolderRegistry.open(
    path.join(configDir, "temporary-workspaces"),
    path.join(configDir, "temporary-workspaces.json"),
  ).catch((error) => {
    logger.warn({ err: error }, "Temporary workspaces are unavailable")
    return undefined
  })
  const workspaceManager = new WorkspaceManager({
    rootDir: options.rootDir,
    temporaryFolders,
    settings,
    binaryResolver,
    eventBus,
    logger: workspaceLogger,
    prepareDesktopPlugins,
    desktopPluginsReady: target => pruningLifecycle.ready(target),
    startServiceCommand: nativeServiceStarter(nativeParent),
  })
  const automationBridge = createAutomationBridgeRegistration("http://127.0.0.1")
  const fileSystemBrowser = new FileSystemBrowser({
    rootDir: options.rootDir,
    unrestricted: options.unrestrictedRoot,
  })
  const instanceStore = new InstanceStore(configLocation.instancesDir)
  const speechService = new SpeechService(settings, logger.child({ component: "speech" }))
  const sidecarManager = new SideCarManager({
    settings,
    eventBus,
    logger: logger.child({ component: "sidecars" }),
  })
  const previewManager = new PreviewManager()
  const permissionReceipts = new PermissionReceipts(
    new PermissionReceiptStore(path.join(configLocation.baseDir, "permission-receipts")), workspaceManager, eventBus,
    logger.child({ component: "permission-receipts" }),
  )
  permissionReceipts.start()
  const instanceEventBridge = new InstanceEventBridge({
    workspaceManager,
    eventBus,
    logger: logger.child({ component: "instance-events" }),
  })

  const uiDirEnvOverride = Boolean(process.env.CLI_UI_DIR)
  const uiDirCliOverride = programHasArg(process.argv.slice(2), "--ui-dir")
  const uiOverrideIsExplicit = uiDirEnvOverride || uiDirCliOverride
  const uiDirOverride = uiOverrideIsExplicit ? options.uiStaticDir : undefined

  const autoUpdateEnabled = options.uiAutoUpdate && !options.uiNoUpdate

  startupPhase = "resolving UI"
  const uiResolution = await resolveUi({
    serverVersion: packageJson.version,
    bundledUiDir: DEFAULT_UI_STATIC_DIR,
    autoUpdate: autoUpdateEnabled,
    overrideUiDir: uiDirOverride,
    uiDevServerUrl: options.uiDevServer,
    manifestUrl: options.uiManifestUrl,
    logger: logger.child({ component: "ui" }),
  })

  serverMeta.serverVersion = packageJson.version
  serverMeta.ui = {
    version: uiResolution.uiVersion,
    source: uiResolution.source,
  }
  serverMeta.support = {
    supported: uiResolution.supported,
    message: uiResolution.message,
    latestServerVersion: uiResolution.latestServerVersion,
    latestServerUrl: uiResolution.latestServerUrl,
    minServerVersion: uiResolution.minServerVersion,
  }

  // The feed is a saved server preference, independent of the desktop data
  // profile and of CODENOMAD_UPDATE_CHANNEL, which hosts read only as a deprecated profile alias.
  const githubRepo = (process.env.CODENOMAD_GITHUB_REPO ?? "NeuralNomadsAI/CodeNomad").trim()
  const readUpdateFeed = () => resolveUpdateFeed(settings.getOwner("config", "server")?.updateFeed, packageJson.version)
  serverMeta.updateFeed = readUpdateFeed()
  const devReleaseMonitor = startPreviewReleaseMonitor({
    currentVersion: packageJson.version,
    repo: githubRepo,
    logger: logger.child({ component: "updates" }),
    feed: () => serverMeta.updateFeed ?? "stable",
    onUpdate: (release) => {
      serverMeta.update = release
    },
  })
  eventBus.on("storage.configChanged", (event: { owner?: string }) => {
    if (event.owner !== "server" && event.owner !== "*") return
    const feed = readUpdateFeed()
    if (feed === serverMeta.updateFeed) return
    serverMeta.updateFeed = feed
    devReleaseMonitor.refresh()
  })

  const clientConnectionManager = new ClientConnectionManager(logger.child({ component: "client-connections" }))
  const remoteProxySessionManager = new RemoteProxySessionManager({
    authManager,
    logger: logger.child({ component: "remote-proxy" }),
    httpsOptions: tlsResolution?.httpsOptions,
  })
  // Decrypted Remote Control requests enter the same application as local ones.
  let remoteControlRouter: ((request: IncomingMessage, response: ServerResponse) => void) | null = null
  let remoteControlPreviewUpgrade: ReturnType<typeof createHttpServer>["previewUpgrade"] | null = null
  let remoteControlServesRemotePreview: (token: string) => boolean = () => false
  const allowedOrigins = parseAllowedOrigins(process.env.CODENOMAD_ALLOWED_ORIGINS)
  let remoteControlVoiceUpgrade: ReturnType<typeof createHttpServer>["remoteVoiceUpgrade"] | null = null
  const remoteControlManager = new RemoteControlManager({
    directHttpsOrigins: () => verifiedHttpsOrigins(serverMeta, allowedOrigins),
    registry: new RemoteDeviceRegistry(path.join(configDir, "remote-control-devices.json")),
    lease: new RemoteControlOwnerLease(path.join(configDir, "remote-control.owner")),
    router: () => remoteControlRouter,
    previewUpgrade: () => remoteControlPreviewUpgrade,
    voiceUpgrade: () => remoteControlVoiceUpgrade,
    hasPreview: (token) => previewManager.get(token) !== undefined || remoteControlServesRemotePreview(token),
    tunnelApi: process.env.CODENOMAD_REMOTE_CONTROL_API?.trim() || undefined,
    disabledByAdministrator: options.remoteControlDisabled,
    logger: logger.child({ component: "remote-control" }),
  })
  const httpsPortExplicit = programHasArg(process.argv.slice(2), "--https-port") || Boolean(process.env.CLI_HTTPS_PORT)
  const httpPortExplicit = programHasArg(process.argv.slice(2), "--http-port") || Boolean(process.env.CLI_HTTP_PORT)

  const httpsBindPort = httpsPortExplicit ? options.httpsPort : 0
  // An HTTP listener nobody asked for is private: any free loopback port.
  const httpBindPort = options.http && httpPortExplicit ? options.httpPort : 0

  // Listener binding rules:
  // - Native desktop HTTP, dual-listener HTTP and the private HTTP listener stay on loopback.
  // - HTTPS and non-native HTTP-only modes respect --host.
  const httpsBindHost = options.host
  const httpBindHost = nativeParent.available ? "127.0.0.1" : options.http ? (options.https ? "127.0.0.1" : options.host) : "127.0.0.1"

  const servers: Array<ReturnType<typeof createHttpServer>> = []
  const panelExtensions = new PanelExtensionStore(path.join(configDir, "panel-extensions"), () => {
    eventBus.publish({ type: "storage.stateChanged", owner: "panelExtensions", value: {} })
    void refreshDesignRequest()
  }, id => eventBus.publish({ type: "panelExtensions.notesChanged", id }))
  // This backend's Design request, carried by each of its session-pruning leases.
  const refreshDesignRequest = designRequestRefresher(panelExtensions, pruningLifecycle)
  void refreshDesignRequest()
  // Every listener admits the same worktrees: one fence (and its mission holds),
  // so a deletion through HTTPS drains a mission admitted through the bridge.
  const worktreeDeletionFence = new WorktreeDeletionFence()
  const sessionPermissions = { modes: new SessionPermissionModes(settings), cleanup: new SessionCleanupFence() }
  const stopPermissionRefresh = connectSessionPermissionRefresh(eventBus, workspaceManager, sessionPermissions.modes,
    worktreeDeletionFence, sessionPermissions.cleanup, logger)
  const missionsHost = () => missionBridge !== "failed"
  const remoteServerBrowseManager = new RemoteServerBrowseManager(settings)
  const reconcileBackends = () => remoteServerBrowseManager.reconcile()
  eventBus.on("storage.stateChanged", reconcileBackends)

  // The same application behind every listener of this backend.
  const listenerDeps = {
    allowedOrigins,
    memoryStore,
    workspaceManager,
    settings,
    remoteServerBrowseManager,
    fileSystemBrowser,
    eventBus,
    serverMeta,
    instanceStore,
    speechService,
    liveVoice: new LiveVoiceGateway(speechService),
    sidecarManager,
    previewManager,
    authManager,
    clientConnectionManager,
    remoteProxySessionManager,
    remoteControlManager,
    permissionReceipts,
    sessionPermissions,
    panelExtensions,
    uiStaticDir: uiResolution.uiStaticDir ?? DEFAULT_UI_STATIC_DIR,
    logger,
    nativeParent,
    automationBridgeToken: automationBridge.token,
    worktreeDeletionFence,
    missionsHost,
    integrationCatalog: new IntegrationCatalogSource({ stateFile: path.join(configDir, "integrations-catalog.json"), logger }),
  }

  // HTTP always starts: besides an explicit --http it carries the loopback bridge
  // that the bundled plugins call (desktop automation, Missions dispatch).
  const httpServer = createHttpServer({
    ...listenerDeps,
    bindHost: httpBindHost,
    bindPort: httpBindPort,
    defaultPort: options.http ? options.httpPort : 0,
    protocol: "http",
    uiDevServerUrl: uiResolution.uiDevServerUrl,
  })

  const httpsServer = options.https
    ? createHttpServer({
        ...listenerDeps,
        bindHost: httpsBindHost,
        bindPort: httpsBindPort,
        defaultPort: options.httpsPort,
        protocol: "https",
        httpsOptions: tlsResolution?.httpsOptions,
        uiDevServerUrl: undefined,
      })
    : null

  // Bridge registrations name http://127.0.0.1 only. A requested HTTP-only listener
  // on another address (IPv6 such as ::1, or a LAN interface) cannot serve them, so
  // the bridge then gets its own private, unannounced IPv4 loopback listener.
  const bridgeServer = acceptsIpv4Loopback(httpBindHost)
    ? httpServer
    : createHttpServer({
        ...listenerDeps,
        bindHost: "127.0.0.1",
        bindPort: 0,
        defaultPort: 0,
        protocol: "http",
        uiDevServerUrl: uiResolution.uiDevServerUrl,
      })

  servers.push(httpServer)
  if (httpsServer) servers.push(httpsServer)
  if (bridgeServer !== httpServer) servers.push(bridgeServer)
  // Remote Control enters the application users reach: a private listener is not it.
  const routingServer = options.http || nativeParent.available || !httpsServer ? httpServer : httpsServer
  remoteControlRouter = (request, response) => routingServer.instance.routing(request, response)
  remoteControlPreviewUpgrade = routingServer.previewUpgrade
  remoteControlServesRemotePreview = routingServer.servesRemotePreview
  remoteControlVoiceUpgrade = routingServer.remoteVoiceUpgrade

  startupPhase = "starting listeners"
  const [httpStart, httpsStart, bridgeStart] = await Promise.all([
    httpServer.start(),
    httpsServer ? httpsServer.start() : Promise.resolve(null),
    bridgeServer === httpServer ? Promise.resolve(null) : bridgeServer.start(),
  ])

  const visibleHttpStart = options.http ? httpStart : null
  const localStart = visibleHttpStart ?? httpsStart
  if (!localStart) {
    throw new Error("No listeners started")
  }

  const httpListener = visibleHttpStart ? { protocol: "http" as const, bindHost: httpBindHost, port: visibleHttpStart.port } : null
  const httpsListener = httpsStart ? { protocol: "https" as const, bindHost: httpsBindHost, port: httpsStart.port } : null
  const remoteListener = resolvePreferredRemoteListener({ httpStart: httpListener, httpsStart: httpsListener })

  let remoteUrl: string | undefined
  let remoteAddresses = [] as ReturnType<typeof resolveNetworkAddresses>
  if (remoteListener) {
    let remoteHost = remoteListener.bindHost
    if (isWildcardHost(remoteListener.bindHost)) {
      const resolved = resolveRemoteAddresses({ host: remoteListener.bindHost, protocol: remoteListener.protocol, port: remoteListener.port })
      remoteAddresses = resolved.userVisible
      const loopbackHost = remoteListener.bindHost === "0.0.0.0" ? "127.0.0.1" : "::1"
      remoteUrl = resolved.primaryRemoteUrl ?? `${remoteListener.protocol}://${formatHostForUrl(loopbackHost)}:${remoteListener.port}`
    } else if (remoteListener.bindHost === "127.0.0.1") {
      remoteHost = "localhost"
    }
    if (!remoteUrl) {
      remoteUrl = `${remoteListener.protocol}://${formatHostForUrl(remoteHost)}:${remoteListener.port}`
    }
  }

  // Prefer an explicit IPv4 loopback address only when one of the bound listeners
  // accepts loopback. Concrete LAN bindings do not, so plugins need the reachable
  // bound/listener URL instead of an unreachable 127.0.0.1 URL.
  const localUrl = resolvePluginBaseUrl({
    httpStart: options.http ? httpListener : null,
    httpsStart: httpsListener,
    remoteUrl,
  })

  serverMeta.localUrl = localUrl
  serverMeta.localPort = localStart.port
  serverMeta.remoteUrl = remoteUrl
  serverMeta.remotePort = remoteListener?.port
  serverMeta.host = remoteListener?.bindHost ?? options.host
  serverMeta.listeningMode = isWildcardHost(serverMeta.host) || !isLoopbackHost(serverMeta.host) ? "all" : "local"

  let removeAutomationBridge: (() => Promise<void>) | undefined
  try {
    const automationUrl = resolveAutomationBridgeUrl(bridgeStart
      ? { protocol: "http", bindHost: "127.0.0.1", port: bridgeStart.port }
      : { protocol: "http", bindHost: httpBindHost, port: httpStart.port })
    startupPhase = "publishing the automation bridge"
    removeAutomationBridge = await publishAutomationBridge({
      ...automationBridge,
      url: new URL(AUTOMATION_BRIDGE_PATH, automationUrl).href,
    })
    missionBridge = "published"
  } catch (error) {
    missionBridge = "failed"
    logger.warn({ err: error }, "Failed to publish the local automation bridge; Missions are unavailable")
  } finally {
    settleMissionBridge(missionBridge === "published")
  }

  if (serverMeta.remotePort && remoteUrl) {
    serverMeta.addresses = remoteAddresses.length
      ? remoteAddresses
      : resolveNetworkAddresses({ host: serverMeta.host, protocol: remoteListener?.protocol ?? "http", port: serverMeta.remotePort })
  } else {
    serverMeta.addresses = []
  }

  console.log(`Local Connection URL : ${serverMeta.localUrl}`)
  if (serverMeta.remoteUrl) {
    console.log(`Remote Connection URL : ${serverMeta.remoteUrl}`)
    const additionalRemoteUrls = serverMeta.addresses
      .map((addr) => addr.remoteUrl)
      .filter((url) => url !== serverMeta.remoteUrl)

    if (additionalRemoteUrls.length > 0) {
      console.log("Other Accessible URLs:")
      for (const url of additionalRemoteUrls) {
        console.log(`  - ${url}`)
      }
    }
  }

  // Started earlier by the user and not stopped since; runs in the background.
  void remoteControlManager.resume()

  if (options.launch) {
    startupPhase = "opening the browser"
    await launchInBrowser(serverMeta.localUrl, logger.child({ component: "launcher" }))
  }

  let shuttingDown = false
  const shutdown = createServerShutdownHandler({
    logger,
    holdAfterFailure: () => new Promise<void>(() => { setInterval(() => undefined, 60_000) }),
    setExitCode: (code) => {
      process.stdin.destroy()
      process.exitCode = code
    },
    shutdown: () => {
      shuttingDown = true
      return orchestrateServerShutdown(
        {
          stopInstanceEventBridge: async () => {
            instanceEventBridge.shutdown()
            await Promise.all([permissionReceipts.stop(), stopPermissionRefresh()])
          },
          stopSidecars: () => sidecarManager.shutdown(),
          stopClientConnections: () => clientConnectionManager.shutdown(),
          stopRemoteProxySessions: () => remoteProxySessionManager.shutdown(),
          stopRemoteControl: () => remoteControlManager.shutdown(),
          stopWorkspaces: async () => {
            // Accepted HTTP mutations can confirm receipts after observers stop.
            await permissionReceipts.stop()
            const results = await Promise.allSettled([
              workspaceManager.shutdown(), pruningLifecycle.stop(), automationLifecycle.stop(), missionsLifecycle.stop(), memoryLifecycle.stop(),
              removeAutomationBridge?.(),
            ])
            nativeParent.close()
            const failures = results.flatMap((result) => result.status === "rejected" ? [result.reason] : [])
            if (failures.length) throw new AggregateError(failures, "Workspace and plugin cleanup failed")
          },
          stopHttpServers: async () => {
            eventBus.off("storage.stateChanged", reconcileBackends)
            remoteServerBrowseManager.close()
            const results = await Promise.allSettled(servers.map((srv) => srv.stop()))
            const failures = results.flatMap((result) => (result.status === "rejected" ? [result.reason] : []))
            if (failures.length > 0) {
              const error = new Error("One or more HTTP servers failed to stop") as Error & { failures: unknown[] }
              error.failures = failures
              throw error
            }
            logger.info("HTTP server(s) stopped")
          },
          stopReleaseMonitor: () => devReleaseMonitor?.stop(),
        },
        logger,
      )
    },
  })

  installShutdownSignalHandlers(process, shutdown)
  installShutdownStdinHandler(process.stdin, shutdown, (line) => nativeParent.handleLine(line)
    || (!shuttingDown && nativeParent.available && handleManagedSessionControl(line, authManager, value => process.stdout.write(`${value}\n`))))
  finishStartupGuard()
}

if (path.resolve(process.argv[1] ?? "") === __filename) {
  main().catch((error) => {
    const logger = createLogger({ component: "app", file: logFile })
    logger.error({ err: error }, "CLI server crashed")
    process.exit(1)
  })
}
