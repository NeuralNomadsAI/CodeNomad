import "./process-output"
import { app, BrowserWindow, dialog, ipcMain, nativeImage, screen, session } from "electron"
import http from "node:http"
import https from "node:https"
import { randomUUID } from "node:crypto"
import { existsSync, mkdirSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import { appendNodeOption, DeveloperMode } from "./developer-mode"
import { developerNativeIdentity, developerRelaunchOptions, pinElectronRelaunch, readDeveloperRelaunch, readElectronEntry, verifyElectronRelaunch, type DeveloperRelaunch, type ElectronRelaunchArtifact } from "./developer-relaunch"
import { BrowserController, handleNativeBrowserRequest } from "./browser-controller"
import { isBrowserUrlAllowed, secureBrowserWebview } from "./browser-webview-security"
import { protectBrowserGuest, isBrowserAuxiliaryWindow, configureBrowserGuests } from "./browser-guests"
import { configureBrowserDownloads } from "./browser-downloads"
import { configureBrowserPromptSession } from "./browser-prompt"
import { ClientStateManager } from "./client-state"
import { setupClientStateIPC } from "./client-state-ipc"
import { ClientStateNavigationController } from "./client-state-navigation"
import { abandonLaunchWindow, acknowledgeLaunchConnection, CONNECT_LAUNCH_TIMEOUT_MS, type ConnectLaunchHost } from "./connect-launch"
import { setupCliIPC } from "./ipc"
import { DeviceSpeech, DeviceSpeechPreference } from "./device-speech"
import { createHexSpeechDriver } from "./device-speech-hex"
import { setupDeviceSpeechIPC } from "./device-speech-ipc"
import { setupRemoteDictationIPC } from "./remote-dictation-ipc"
import { notificationBadgeBitmap, setupNotificationBadgeIPC } from "./notification-badge"
import { LocalWindowRegistry, type LocalWindowRecord } from "./local-window-registry"
import { clearWorkspaceMenuWindow, createApplicationMenu, setWorkspaceMenuEnabled } from "./menu"
import { resolveApplicationTarget, resolveFocusedLocalTarget, resolveWindowTarget } from "./menu-target"
import { MultiwindowLifecycle } from "./multiwindow-lifecycle"
import { decideNavigation, requireHttpUrl } from "./navigation-security"
import { configureBrowserPermissionHandlers, configureMediaPermissionHandlers, isAllowedRendererOrigin } from "./permissions"
import { setupPreferencesIPC } from "./preferences-ipc"
import { runMemoryCleanupInWindow } from "./memory-cleanup"
import { selectServerInWindow } from "./server-selection"
import { createPreferencesUrl, PreferencesWindowRegistry, type PreferencesRequest } from "./preferences-window"
import { CliProcessManager, setBackendProfileScope } from "./process-manager"
import { loadNewRemoteWindow, navigateRemoteWindow, RemoteWindowRegistry } from "./remote-window-registry"
import { resolveConfiguredRendererOrigins } from "./renderer-origin"
import { SerializedLifecycle } from "./serialized-lifecycle"
import { allocateLocalWindowIdentity, BackendBootstrapCoordinator, createLaunchIntentQueue, DeferredRestore, forwardedLaunchData, isConnectOnlyLaunch, isPinnedLaunch, isRemoteCertificateAllowed, normalizeConfigIdentity, parseLaunchIntent, prepareForwardedLaunch, readForwardedLaunchIntent, resolveLaunchProfile, resolveRemoteSessionPartition, resolveSelectedConfig, resolveStorageScope, startPrimaryInstance, type LaunchIntent, type LaunchProfile, type StorageScope } from "./startup"
import { InvalidProfileError } from "./data-profile"
import { stripPrivateRelaunchEnvironment, sweepSelectionFolders } from "./profile-selection-cleanup"
import { clampWindowBounds, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, MIN_WINDOW_WIDTH, installWindowSizeConstraints, installWindowZoomInput, setWindowZoomLevel, zoomedWindowMinimum, restoreWindowState, WindowStateTracker } from "./window-state"
import { flushRendererClientStateBeforeShutdown } from "./renderer-client-state-flush"
import { forwardOpenerStartupState, runStartupStateCommandInWindow, startupStateTargetId } from "./opener-startup-state"
import { resolveProfileRoots } from "./data-profile-cleanup"
import { setupDataProfileCleanupIPC } from "./data-profile-cleanup-ipc"
import { openExternalWithFeedback } from "./open-external"
import { RemoteRecoveryPages, showRemoteUnavailable } from "./remote-recovery"

const mainPath = fileURLToPath(import.meta.url)
const mainDirname = dirname(mainPath)
const isMac = process.platform === "darwin"
// For a direct-file launch getAppPath() is the directory, not the CLI entry.
const devEntry = process.defaultApp ? readElectronEntry(process.argv) : undefined
const relaunchArgs = (app.commandLine.hasSwitch("no-sandbox") && !devEntry?.args.includes("--no-sandbox"))
  ? ["--no-sandbox", ...(devEntry?.args ?? [])] : devEntry?.args ?? []
const launchArgs = process.argv.slice(devEntry?.nextIndex ?? 1)
// The UI draws local application and Preferences title bars. On macOS the native
// traffic lights keep their standard place at its left and the menus stay in the
// global menu bar; elsewhere windows are frameless.
const applicationWindowChrome = isMac ? { titleBarStyle: "hidden" as const } : { frame: false }

function resolveStoragePaths(baseUserDataPath: string, profileKey: string, originalConfig: string | undefined, expectedIdentity?: string) {
  const scope = resolveStorageScope({
    profileKey, cliConfig: originalConfig, cwd: process.cwd(), baseUserDataPath, packaged: app.isPackaged,
  })
  const artifact = pinElectronRelaunch(process.execPath, app.getAppPath(), relaunchArgs, mainPath)
  const nativeIdentity = developerNativeIdentity(scope.profile, scope.configIdentity, originalConfig, artifact, baseUserDataPath)
  if (expectedIdentity !== undefined && expectedIdentity !== nativeIdentity) throw new Error("CodeNomad automation relaunch scope changed")
  // The backend must use the exact desktop data profile for paused Mission metadata. It is
  // handed to the backend command only: in this host CODENOMAD_UPDATE_CHANNEL is a legacy
  // profile alias that a relaunch would read back as an explicit profile.
  setBackendProfileScope({ profile: scope.profile, configIdentity: scope.configIdentity })
  if (originalConfig) process.env.CLI_CONFIG = originalConfig
  else delete process.env.CLI_CONFIG
  const browserDataPath = join(scope.userDataPath, "developer-mode-browser-v2")
  const sessionDataPath = join(browserDataPath, "session-data")
  mkdirSync(scope.userDataPath, { recursive: true })
  app.setPath("userData", scope.userDataPath)
  return { scope, browserDataPath, sessionDataPath, nativeIdentity, artifact }
}

function resolveInitialProfile(baseUserDataPath: string): LaunchProfile | undefined {
  try {
    return resolveLaunchProfile({
      environment: process.env, packaged: app.isPackaged, cliConfig: process.env.CLI_CONFIG,
      cwd: process.cwd(), baseUserDataPath,
    })
  } catch (error) {
    // An invalid explicit profile must never silently open another profile.
    const message = error instanceof InvalidProfileError ? error.message : `Unable to select the CodeNomad data profile: ${error instanceof Error ? error.message : String(error)}`
    console.error(`[electron-startup] ${message}`)
    dialog.showErrorBox("CodeNomad cannot start", message)
    app.exit(1)
    return undefined
  }
}

function configureBrowserStorage(browserDataPath: string, sessionDataPath: string) {
  mkdirSync(browserDataPath, { recursive: true })
  mkdirSync(sessionDataPath, { recursive: true })
  app.setPath("userData", browserDataPath)
  app.setPath("sessionData", sessionDataPath)
  rmSync(join(browserDataPath, "DevToolsActivePort"), { force: true })
  rmSync(join(sessionDataPath, "DevToolsActivePort"), { force: true })
  app.commandLine.appendSwitch("user-data-dir", browserDataPath)
}

function cleanupPackagedChromiumStorage() {
  if (!app.isPackaged) return
  for (const root of [app.getPath("sessionData"), app.getPath("userData"), join(app.getPath("userData"), "session-data")]) {
    for (const name of ["Service Worker", "QuotaManager", "QuotaManager-journal"]) {
      const candidate = join(root, name)
      if (!existsSync(candidate)) continue
      try { rmSync(candidate, { recursive: true, force: true }) } catch (error) { console.warn("[electron-startup] failed to remove stale Chromium storage", candidate, error) }
    }
  }
}

app.commandLine.appendSwitch("remote-debugging-address", "127.0.0.1")
app.commandLine.appendSwitch("remote-debugging-port", "0")
app.commandLine.appendSwitch("enable-logging")
process.env.NODE_OPTIONS = appendNodeOption(process.env.NODE_OPTIONS, "--enable-source-maps")
process.setSourceMapsEnabled?.(true)
let baseUserDataPath = app.isPackaged ? app.getPath("userData") : join(app.getPath("appData"), "CodeNomad")
if (!app.isPackaged) app.setName("CodeNomad")
let storageScope!: StorageScope
let profilePinned = false
let sessionDataPath!: string
// An older build's profile question may have relaunched into this one: drop its private hand-offs
// before anything inherits them, and sweep its leftover question folders.
stripPrivateRelaunchEnvironment(process.env)
sweepSelectionFolders({ temporaryRoot: tmpdir() })
try {
  if (process.defaultApp && !devEntry) throw new Error("Unable to identify the Electron app entry")
  const relaunch = readDeveloperRelaunch(launchArgs)
  if (relaunch) {
    baseUserDataPath = relaunch.storageRoot ?? baseUserDataPath
    startProfile(relaunch.profile, relaunch.pinned, relaunch)
  } else {
    const launchProfile = resolveInitialProfile(baseUserDataPath)
    if (launchProfile) startProfile(launchProfile.key, isPinnedLaunch(launchProfile))
  }
} catch (error) {
  console.error("[electron-startup] failed to relaunch the inspected scope", error)
  app.exit(1)
}

function startProfile(profileKey: string, pinned: boolean, relaunch?: DeveloperRelaunch) {
  const config = relaunch ? relaunch.config ?? undefined : resolveSelectedConfig(process.env.CLI_CONFIG, process.cwd())
  const { scope, browserDataPath, sessionDataPath: profileSessionDataPath, nativeIdentity, artifact } =
    resolveStoragePaths(baseUserDataPath, profileKey, config, relaunch?.restart.nativeIdentity)
  storageScope = scope
  profilePinned = pinned
  sessionDataPath = profileSessionDataPath
  const initialIntent = parseLaunchIntent(relaunch ? [] : launchArgs, process.cwd())
  // The parsed intent travels with the singleton request: Chromium reorders the forwarded argv.
  startPrimaryInstance(() => app.requestSingleInstanceLock(relaunch ? { automationRelaunch: true } : forwardedLaunchData(initialIntent)), () => app.quit(), () => {
    configureBrowserStorage(browserDataPath, sessionDataPath)
    runPrimary(initialIntent, nativeIdentity, artifact, config ?? null, relaunch?.restart)
  })
}

function runPrimary(firstIntent: LaunchIntent, nativeIdentity: string, artifact: ElectronRelaunchArtifact, config: string | null, previousRestart?: DeveloperRelaunch["restart"]) {
  cleanupPackagedChromiumStorage()
  const clientState = new ClientStateManager(storageScope.userDataPath, undefined, storageScope.clientStateElectionDirectory
    ? { crossHostElectionDirectory: storageScope.clientStateElectionDirectory }
    : undefined)
  const registry = new LocalWindowRegistry(async (id) => { await clientState.setActiveWindow(id) })
  let lifecycle: MultiwindowLifecycle
  const developerMode = new DeveloperMode({
    devtoolsDataPath: sessionDataPath,
    nativeIdentity,
    previousRestart,
    windows: () => registry.automationWindows(BrowserWindow.getFocusedWindow())
      .filter(({ windowId }) => !lifecycle.isWindowClosing(registry.get(windowId)!.window)),
    hasWindow: (id) => {
      const record = registry.get(id)
      return !!record && !record.connectOnly && !record.window.isDestroyed() && !record.window.webContents.isDestroyed()
        && !lifecycle.isWindowClosing(record.window)
    },
    relaunchScopeGeneration: () => lifecycle.relaunchScopeGeneration(),
    verifyRelaunch: () => verifyElectronRelaunch(artifact),
    requestRelaunch: restart => lifecycle.requestRelaunch(developerRelaunchOptions({
      profile: storageScope.profile, pinned: profilePinned, config, storageRoot: baseUserDataPath, restart,
    }, artifact)),
  })
  const browserController = new BrowserController(() => registry.browserOpenCandidates(BrowserWindow.getFocusedWindow())
    .filter(contents => {
      const owner = registry.resolve(contents)
      return owner && !lifecycle.isWindowClosing(owner.window)
    }))
  app.on("web-contents-created", (_event, contents) => browserController.guestCreated(contents))
  const cli = new CliProcessManager((method, params, deadline, checkAdmission) => method.startsWith("browser.")
    ? handleNativeBrowserRequest(browserController, method, params, deadline, checkAdmission)
    : developerMode.handleNativeRequest(method, params, checkAdmission))
  const remoteOrigins = new Map<number, Set<string>>()
  const insecureOrigins = new Map<number, Set<string>>()
  const navigationLifecycle = new SerializedLifecycle()
  const securedBrowserSessions = new WeakSet<Electron.Session>()
  let backendUrl: string | null = null
  let backendTargetUrl: string | null = null
  const remoteWindows = new RemoteWindowRegistry((sessionId) => {
    if (!backendUrl) return
    const target = new URL(`/api/remote-proxy/sessions/${encodeURIComponent(sessionId)}`, backendUrl)
    const request = (target.protocol === "https:" ? https : http).request(target, { method: "DELETE" }, (response) => response.resume())
    request.on("error", (error) => console.warn("[electron] failed to clean up remote proxy session", sessionId, error))
    request.end()
  })
  // The unavailable-server documents the host loads in remote windows whose server could not be loaded.
  const remoteRecovery = new RemoteRecoveryPages()
  const preferencesWindows = new PreferencesWindowRegistry()
  // A connect-only launch restores the saved Preferences window only if it falls back to a normal start.
  const preferencesRestore = new DeferredRestore(clientState.preferences, isConnectOnlyLaunch(firstIntent))
  const restorePendingPreferences = () => {
    const request = preferencesRestore.take()
    if (!request) return
    void openPreferences(request).catch((error) => {
      preferencesRestore.retry(request)
      console.warn("[electron] failed to restore Preferences", error)
    })
  }
  let preferencesNavigation: ClientStateNavigationController | null = null
  let preferencesTracker: WindowStateTracker | null = null
  let preferencesTransition: { id: number; key: string; run: () => void } | undefined
  let preferencesTransitionId = 0

  const getAllowedOrigins = (window?: BrowserWindow | null): string[] => {
    const origins = new Set(remoteOrigins.get(window?.id ?? -1) ?? [])
    for (const origin of resolveConfiguredRendererOrigins(backendUrl, app.isPackaged, [process.env.VITE_DEV_SERVER_URL, process.env.ELECTRON_RENDERER_URL])) origins.add(origin)
    return [...origins]
  }
  const bindNotificationBadge = setupNotificationBadgeIPC(ipcMain,
    sender => registry.resolve(sender)?.window ?? remoteWindows.resolve(sender), getAllowedOrigins,
    (count, windows) => {
      if (process.platform !== "win32") { app.setBadgeCount(count); return }
      const icon = count ? nativeImage.createFromBitmap(notificationBadgeBitmap(count), { width: 32, height: 32 }) : null
      for (const window of windows) window.setOverlayIcon(icon, count ? String(count) : "")
    })
  // Hidden windows a `--connect-server` launch owns (its local window, a remote window still loading).
  const launchWindows = new WeakSet<BrowserWindow>()
  lifecycle = new MultiwindowLifecycle({
    app, clientStateManager: clientState, cliManager: cli,
    getLocalWindows: () => registry.all(), getAllWindows: () => BrowserWindow.getAllWindows(),
    isSupportWindow: (window) => preferencesWindows.current() === window || remoteDictation.window() === window || isBrowserAuxiliaryWindow(window),
    isRemoteWindow: (window) => !window.isDestroyed() && remoteWindows.resolve(window.webContents) === window,
    isLaunchWindow: (window) => launchWindows.has(window),
    flushSupportWindows: async () => {
      const window = preferencesWindows.current()
      if (window && preferencesWindows.isReady(window)) {
        await flushRendererClientStateBeforeShutdown(window, clientState.isPrimary, url => isAllowedRendererOrigin(url, getAllowedOrigins(window)))
      }
      await preferencesTracker?.flush()
    },
    removeWindowState: (id) => clientState.removeWindow(id), getAllowedRendererOrigins: getAllowedOrigins,
    isTrustedRendererOrigin: isAllowedRendererOrigin,
    navigationLifecycle,
    ...(previousRestart && { defaultRelaunchOptions: { execPath: artifact.execPath, args: artifact.appArgs } }),
    stopSpeech: () => { remoteDictation.revoke(); return deviceSpeech.revokeAll() },
  })
  const bindClientState = setupClientStateIPC(ipcMain, clientState, (sender) => registry.resolve(sender), getAllowedOrigins)

  const loadingTarget = (): { url?: string; file?: string } => {
    if (!app.isPackaged) {
      const base = process.env.VITE_DEV_SERVER_URL || process.env.ELECTRON_RENDERER_URL
      if (base) return { url: new URL("loading.html", base.endsWith("/") ? base : `${base}/`).toString() }
    }
    const candidates = [join(app.getAppPath(), "dist/renderer/loading.html"), join(process.resourcesPath, "dist/renderer/loading.html"), join(mainDirname, "../dist/renderer/loading.html")]
    return { file: candidates.find(existsSync) ?? candidates[0] }
  }
  const getLoadingUrl = () => {
    const target = loadingTarget()
    return target.url ?? pathToFileURL(target.file!).toString()
  }
  const loadLoading = async (record: LocalWindowRecord, force = false) => {
    if (record.window.isDestroyed() || (record.loading && !force)) return
    record.loading = true
    const target = loadingTarget()
    await record.navigation.navigate(async (window, generation) => {
      if (!record.navigation.isCurrent(generation)) return
      await (target.url ? window.loadURL(target.url) : window.loadFile(target.file!))
      if (!record.navigation.isCurrent(generation)) return
      record.backendUrl = null
      remoteOrigins.delete(record.window.id)
    }).catch((error) => {
      if (!isIgnorableNavigationError(error)) console.error("[cli] failed to load loading screen", error)
    })
  }
  const navigateBackend = async (record: LocalWindowRecord, url: string) => {
    if (record.window.isDestroyed() || (!record.loading && record.backendUrl === url)) return
    let origin: string
    try { origin = new URL(url).origin } catch { return }
    await record.navigation.navigate(async (window, generation) => {
      if (!record.navigation.isCurrent(generation)) return
      const previous = remoteOrigins.get(record.window.id)
      remoteOrigins.set(record.window.id, new Set([...(previous ?? []), origin]))
      try { await window.loadURL(url) } catch (error) {
        if (record.navigation.isCurrent(generation)) {
          if (previous) remoteOrigins.set(record.window.id, previous); else remoteOrigins.delete(record.window.id)
        }
        throw error
      }
      if (!record.navigation.isCurrent(generation)) return
      record.loading = false
      record.backendUrl = url
      remoteOrigins.set(record.window.id, new Set([origin]))
    }).catch((error) => {
      if (!isIgnorableNavigationError(error)) console.error("[cli] failed to load backend", error)
    })
  }
  const bootstrap = new BackendBootstrapCoordinator(
    (url, token) => exchangeBootstrapToken(url, token, cli),
    (url) => {
      backendTargetUrl = url
      for (const record of registry.all()) void navigateBackend(record, url)
      const preferences = preferencesWindows.current()
      if (preferences) void navigatePreferences(preferences, url)
      else restorePendingPreferences()
    },
    (error) => console.error("[cli] bootstrap token exchange failed", error),
  )

  configureBrowserGuests()
  const createWindow = (windowId: string, persisted = true, connectOnly = false): LocalWindowRecord => {
    const automationInstance = randomUUID()
    const saved = persisted ? clientState.getWindowState(windowId) : undefined
    const minimum = zoomedWindowMinimum(saved?.zoomFactor ?? 1)
    const bounds = saved ? clampWindowBounds(saved.bounds, screen.getAllDisplays().map((display) => ({ ...display.workArea, scaleFactor: display.scaleFactor })), minimum) : undefined
    const window = new BrowserWindow({
      width: bounds?.width ?? DEFAULT_WINDOW_WIDTH, height: bounds?.height ?? DEFAULT_WINDOW_HEIGHT,
      ...(bounds ? { x: bounds.x, y: bounds.y } : {}), useContentSize: true, minWidth: minimum.width, minHeight: minimum.height,
      ...applicationWindowChrome, autoHideMenuBar: true, backgroundColor: "#1a1a1a", icon: getIconPath(),
      // A launch connection runs hidden; it only becomes visible as the last-resort fallback.
      ...(connectOnly ? { show: false } : {}),
      webPreferences: {
        preload: getPreloadPath(), contextIsolation: true, nodeIntegration: false, spellcheck: !isMac, webviewTag: true,
        ...(connectOnly ? { backgroundThrottling: false } : {}),
        ...(saved ? { zoomFactor: saved.zoomFactor } : {}),
        additionalArguments: ["--codenomad-window-context=local", `--codenomad-window-id=${windowId}`,
          `--codenomad-window-instance=${automationInstance}`],
      },
    })
    if (!isMac) window.setMenuBarVisibility(false)
    if (connectOnly) launchWindows.add(window)
    const nativeWindowId = window.id
    const webContentsId = window.webContents.id
    const navigation = new ClientStateNavigationController(window, {
      clientStateManager: persisted ? clientState : { isPrimary: false },
      isTrustedOrigin: (url) => isAllowedRendererOrigin(url, getAllowedOrigins(window)),
      reportFlushError: (error) => console.warn("[client-state] renderer pre-navigation flush failed", error),
      lifecycle: navigationLifecycle,
    })
    const tracker = persisted && clientState.isPrimary ? new WindowStateTracker(window, clientState, saved, windowId) : null
    installWindowSizeConstraints(window, () => screen.getDisplayMatching(window.getBounds()).workArea, saved?.zoomFactor ?? 1)
    if (persisted && clientState.isPrimary) restoreWindowState(window, saved, bounds)
    const record: LocalWindowRecord = { id: windowId, automationInstance, persisted, window, navigation, tracker, loading: false, backendUrl: null, pendingFolders: [], ...(connectOnly ? { connectOnly } : {}) }
    registry.add(record)
    bindNotificationBadge(window)
    bindClientState(window)
    lifecycle.attach(record)
    installWindowZoomInput(window, (level) => tracker ? tracker.setZoomLevel(level) : setWindowZoomLevel(window, level))
    setupNavigationGuards(window, navigation, getAllowedOrigins, getLoadingUrl)
    window.webContents.on("will-attach-webview", (event, webPreferences, params) => {
      if (!secureBrowserWebview(webPreferences, params, () => browserController.permitOpenAttachment(window.webContents, params))) {
        event.preventDefault()
        return
      }
      const browserSession = session.fromPartition(params.partition)
      configureBrowserPromptSession(browserSession, join(mainDirname, "../preload/browser-prompt.js"))
      if (!securedBrowserSessions.has(browserSession)) {
        securedBrowserSessions.add(browserSession)
        configureBrowserPermissionHandlers(browserSession)
        configureBrowserDownloads(browserSession, app.getPath("downloads"))
      }
    })
    window.webContents.on("did-attach-webview", (_event, guest) => {
      browserController.observeGuest(window.webContents, guest)
      protectBrowserGuest(window, guest)
    })
    window.webContents.on("did-start-navigation", (_event, _url, _isInPlace, isMainFrame) => {
      if (isMainFrame) setWorkspaceMenuEnabled(window, false)
    })
    window.on("focus", () => registry.markFocused(windowId))
    window.on("closed", () => {
      registry.remove(windowId)
      clearWorkspaceMenuWindow(webContentsId)
      remoteOrigins.delete(nativeWindowId)
      insecureOrigins.delete(webContentsId)
    })
    browserController.observeOwner(window)
    if (isMac) window.webContents.session.setSpellCheckerEnabled(false)
    if (process.env.NODE_ENV === "development") window.webContents.openDevTools({ mode: "detach" })
    void (backendTargetUrl ? navigateBackend(record, backendTargetUrl) : loadLoading(record))
    return record
  }

  const ensureLocalWindow = () => {
    const existing = registry.mruRecord()
    if (existing) return existing
    const persistedId = clientState.windowIds.find((id) => !registry.get(id))
    return persistedId ? createWindow(persistedId) : undefined
  }
  const createNewWindow = async () => {
    const identity = await allocateLocalWindowIdentity(
      clientState.windowIds,
      (id) => Boolean(registry.get(id)),
      () => clientState.addWindow(),
      (error) => console.warn("[client-state] failed to persist a new window; using an ephemeral window", error),
    )
    return createWindow(identity.id, identity.persisted)
  }
  const handleIntent = async (intent: LaunchIntent) => {
    if (isConnectOnlyLaunch(intent) && !registry.mruRecord()) {
      // Nothing to run the connection in: a hidden, unpersisted window runs it and closes once it settles.
      const record = createWindow(randomUUID(), false, true)
      registry.queueConnection(record.id, { target: intent.connectServer! })
      const timeout = setTimeout(() => { void abandonLaunchWindow(connectLaunchHost, record.id).catch(reportLaunchConnectionError) }, CONNECT_LAUNCH_TIMEOUT_MS)
      record.window.on("closed", () => clearTimeout(timeout))
      return
    }
    const record = intent.newWindow ? await createNewWindow() : registry.focusMru() ?? ensureLocalWindow() ?? await createNewWindow()
    for (const folder of intent.folders) registry.queueFolder(record.id, folder)
    if (intent.connectServer !== undefined) registry.queueConnection(record.id, { target: intent.connectServer })
    registry.focus(record.id)
  }
  const restoreNormalStart = async () => {
    for (const id of clientState.windowIds) if (!registry.get(id)) createWindow(id)
    preferencesRestore.release()
    if (backendTargetUrl && !preferencesWindows.current()) restorePendingPreferences()
    return registry.focus(clientState.activeWindowId)
      ?? registry.all().find((record) => !record.connectOnly && !record.window.isDestroyed())
      ?? await createNewWindow()
  }
  const connectLaunchHost: ConnectLaunchHost = {
    registry,
    restoreNormalStart,
    close: (record) => { if (!record.window.isDestroyed()) record.window.close() },
    show: (record) => { launchWindows.delete(record.window); registry.focus(record.id) },
  }
  const reportLaunchConnectionError = (error: unknown) => console.error("[electron-startup] launch connection failed", error)
  const abandonLaunchWindows = () => {
    for (const record of registry.all()) if (record.connectOnly) void abandonLaunchWindow(connectLaunchHost, record.id).catch(reportLaunchConnectionError)
  }
  const intentQueue = createLaunchIntentQueue(handleIntent, (error) => console.error("[electron-startup] launch intent failed", error))
  const firstLaunch = intentQueue.enqueue(firstIntent)
  void firstLaunch.catch(() => {})

  const speechPreference = new DeviceSpeechPreference(join(baseUserDataPath, "device-speech", "choice.json"))
  const deviceSpeech = new DeviceSpeech(
    speechPreference,
    createHexSpeechDriver(join(
      process.platform === "win32" && process.env.LOCALAPPDATA ? join(process.env.LOCALAPPDATA, "CodeNomad") : baseUserDataPath,
      "device-speech",
    ), () => {
      try { return speechPreference.read().engine === "hex" } catch { return false }
    }),
  )
  const remoteDictation = setupRemoteDictationIPC(ipcMain, {
    resolveRemote: sender => remoteWindows.resolve(sender),
    localUrl: () => backendTargetUrl === backendUrl ? backendTargetUrl : null,
    readChoice: () => speechPreference.read().engine,
    createDialog: opener => new BrowserWindow({
      width: 560, height: 420, parent: opener, modal: true, show: false, minimizable: false, maximizable: false,
      autoHideMenuBar: true, backgroundColor: "#1a1a1a", icon: getIconPath(), title: "CodeNomad",
      webPreferences: {
        session: session.defaultSession, preload: getPreloadPath(), contextIsolation: true, nodeIntegration: false,
        sandbox: true, additionalArguments: ["--codenomad-window-context=dictation"],
      },
    }),
    revokeSpeech: (owner, documentGone) => deviceSpeech.revoke(owner, documentGone),
    rendererMicrophone: deviceSpeech,
    openSpeechPreferences: () => openPreferences({ section: "speech" }),
    isShuttingDown: () => navigationLifecycle.stopped,
  })
  setupDeviceSpeechIPC(ipcMain, deviceSpeech, {
    resolveLocal: (sender) => registry.resolve(sender)?.window,
    resolvePreferences: (sender) => preferencesWindows.resolve(sender),
    resolveDictation: remoteDictation.requireDialog,
    getAllowedOrigins,
    isShuttingDown: () => navigationLifecycle.stopped,
  })
  setupCliIPC(cli, {
    resolveLocal: (sender) => registry.resolve(sender), resolvePreferences: (sender) => preferencesWindows.resolve(sender), getAllowedOrigins,
    getLoadingUrl,
    resolveRemote: (sender) => remoteWindows.resolve(sender), resolveDictation: remoteDictation.requireDialog,
    openRemoteWindow, newWindow: () => intentQueue.enqueue({ newWindow: true, folders: [] }),
    // Only the unavailable-server document the host loaded may ask for these: the server's own pages never can.
    resolveRemoteRecovery: (event, token) => remoteWindows.resolve(event.sender) ? remoteRecovery.authorize(event, token) : undefined,
    openLocalWindow: () => intentQueue.enqueue({ newWindow: false, folders: [] }),
    nextFolder: (id) => registry.nextFolder(id), acknowledgeFolder: (id, folder, opened) => registry.acknowledgeFolder(id, folder, opened),
    nextConnection: (id) => registry.nextConnection(id),
    acknowledgeConnection: (id, target, failure, handOff) => {
      void acknowledgeLaunchConnection(connectLaunchHost, id, target, failure, handOff).catch(reportLaunchConnectionError)
    },
    browserController,
  })
  const profileRoots = resolveProfileRoots(baseUserDataPath)
  setupDataProfileCleanupIPC(ipcMain, {
    resolveWindow: (sender) => registry.resolve(sender)?.window ?? preferencesWindows.resolve(sender),
    getAllowedOrigins,
    roots: () => profileRoots,
    current: () => ({ key: storageScope.profile, configIdentity: storageScope.configIdentity, defaultIdentity: normalizeConfigIdentity(undefined, process.cwd()), pinned: profilePinned }),
    relaunch: () => lifecycle.requestRelaunch(),
  })
  setupPreferencesIPC(ipcMain, {
    resolveLocal: (sender) => registry.resolve(sender),
    resolvePreferences: (sender) => preferencesWindows.resolve(sender),
    getAllowedOrigins,
    openPreferences,
    getRequest: (window) => preferencesWindows.request(window),
    selectServer: async (window, intent, action) => {
      const opener = preferencesWindows.opener(window)
      const target = opener?.id ? registry.get(opener.id)?.window : undefined
      await selectServerInWindow(target, intent, url => isAllowedRendererOrigin(url, getAllowedOrigins(target ?? null)), action)
      target?.show()
      target?.focus()
    },
    memoryCleanup: async (window, request) => {
      const opener = preferencesWindows.opener(window)
      const target = opener?.id ? registry.get(opener.id)?.window : undefined
      await runMemoryCleanupInWindow(target, request, url => isAllowedRendererOrigin(url, getAllowedOrigins(target ?? null)))
      target?.show()
      target?.focus()
    },
    openerStartupState: async (window, command, epoch) => {
      let opener = preferencesWindows.opener(window)
      if (!opener) throw new Error("Preferences window is no longer current")
      const live = (id: string) => { const target = registry.get(id)?.window; return Boolean(target && !target.isDestroyed()) }
      const id = startupStateTargetId(opener.id, live, registry.mruRecord()?.id)
      if (id && id !== opener.id) opener = preferencesWindows.adoptOpener(window, id) ?? opener
      return forwardOpenerStartupState(opener, command, epoch, (targetId, effective) => {
        const target = registry.get(targetId)?.window
        return runStartupStateCommandInWindow(target, effective, (url) => isAllowedRendererOrigin(url, getAllowedOrigins(target ?? null)))
      })
    },
    markReady: (window) => preferencesWindows.markReady(window),
    acceptRequest: async (window, request) => {
      await clientState.setPreferences(request)
      preferencesWindows.acceptRequest(window, request)
    },
    resolveTransition: (window, id, approved) => {
      if (preferencesWindows.current() !== window || preferencesTransition?.id !== id) return
      const transition = preferencesTransition
      preferencesTransition = undefined
      if (approved) {
        preferencesWindows.prepareNavigation(window)
        transition.run()
      }
    },
    approveClose: async (window) => {
      await clientState.setPreferences(undefined)
      preferencesWindows.approveClose(window)
    },
  })
  lifecycle.registerAppEvents()
  app.on("second-instance", (_event, argv, workingDirectory, additionalData) => {
    if ((additionalData as { automationRelaunch?: unknown } | undefined)?.automationRelaunch === true) return
    const args = argv.slice(process.defaultApp ? readElectronEntry(argv)?.nextIndex ?? 2 : 1)
    const cwd = workingDirectory || process.cwd()
    // Folder checks and the config read stay off the native event loop.
    void intentQueue.enqueue(() => prepareForwardedLaunch(
      (isDirectory) => readForwardedLaunchIntent(additionalData, isDirectory) ?? parseLaunchIntent(args, cwd, isDirectory),
      storageScope.configIdentity,
    )).catch(() => {})
  })
  app.on("open-file", (event, path) => {
    event.preventDefault()
    const cwd = process.cwd()
    void intentQueue.enqueue(() => prepareForwardedLaunch((isDirectory) => {
      const intent = parseLaunchIntent([path], cwd, isDirectory)
      return intent.folders.length ? intent : undefined
    })).catch(() => {})
  })
  app.on("certificate-error", (event, contents, url, error, _certificate, callback) => {
    if (contents && isRemoteCertificateAllowed(contents.id, url, insecureOrigins)) {
      event.preventDefault(); console.warn("[cli] allowing insecure remote certificate", url, error); callback(true)
    } else callback(false)
  })

  cli.on("bootstrapToken", (token) => bootstrap.setToken(token))
  cli.on("ready", (status) => {
    if (!status.url) return
    backendUrl = status.url
    bootstrap.setReady(status.url)
    registry.fanout("cli:ready", status)
  })
  cli.on("status", (status) => {
    registry.fanout("cli:status", status)
    preferencesWindows.current()?.webContents.send("cli:status", status)
    if (status.state !== "ready") {
      remoteDictation.revoke()
      bootstrap.reset()
      backendUrl = null
      backendTargetUrl = null
      for (const record of registry.all()) void loadLoading(record, true)
      const preferences = preferencesWindows.current()
      if (preferences) void loadPreferencesLoading(preferences)
    }
  })
  cli.on("error", (error) => {
    // A hidden launch window cannot show the backend failure: a normal start does.
    abandonLaunchWindows()
    const payload = { message: error.message }
    registry.fanout("cli:error", payload)
    preferencesWindows.current()?.webContents.send("cli:error", payload)
  })

  app.whenReady().then(async () => {
    try { app.setAppUserModelId("ai.neuralnomads.codenomad.client") } catch {}
    if (isMac) {
      session.defaultSession.setSpellCheckerEnabled(false)
      configureMediaPermissionHandlers(getAllowedOrigins, session.defaultSession, remoteDictation.mediaOrigins)
      if (app.dock) { const icon = nativeImage.createFromPath(getIconPath()); if (!icon.isEmpty()) app.dock.setIcon(icon) }
    }
    createApplicationMenu({
      getLocalTarget: () => {
        const focused = BrowserWindow.getFocusedWindow()
        const mru = registry.mruRecord()?.window ?? null
        return resolveFocusedLocalTarget(focused, mru, (window) => Boolean(registry.resolve(window.webContents)))
      },
      getApplicationTarget: () => resolveApplicationTarget(BrowserWindow.getFocusedWindow(), registry.mruRecord()?.window ?? null,
        (window) => Boolean(registry.resolve(window.webContents))),
      getWindowTarget: () => resolveWindowTarget(BrowserWindow.getFocusedWindow(), registry.mruRecord()?.window ?? null),
      newWindow: () => { void intentQueue.enqueue({ newWindow: true, folders: [] }).catch(() => {}) },
      reload: (window) => { const record = registry.resolve(window.webContents); if (record) void record.navigation.navigate((target) => target.webContents.reload()); else window.webContents.reload() },
      forceReload: (window) => { const record = registry.resolve(window.webContents); if (record) void record.navigation.navigate((target) => target.webContents.reloadIgnoringCache()); else window.webContents.reloadIgnoringCache() },
    })
    // A launch that only connects to a server restores the local windows only if the connection fails.
    if (!isConnectOnlyLaunch(firstIntent)) {
      for (const id of clientState.windowIds) createWindow(id)
      registry.focus(clientState.activeWindowId)
    }
    intentQueue.start()
    await firstLaunch.catch(() => {})
    void cli.start({ dev: !app.isPackaged }).catch((error) => registry.fanout("cli:error", { message: error instanceof Error ? error.message : String(error) }))
    app.on("activate", () => { if (registry.all().length === 0) void intentQueue.enqueue({ newWindow: false, folders: [] }).catch(() => {}) })
  })

  function getIconPath() {
    return app.isPackaged ? join(process.resourcesPath, "icon.png") : join(mainDirname, "../resources/icon.png")
  }
  function getPreloadPath() {
    const candidates = [join(process.resourcesPath, "preload/index.js"), join(mainDirname, "../preload/index.js"), join(mainDirname, "../preload/index.cjs"), join(mainDirname, "../../electron/preload/index.cjs"), join(app.getAppPath(), "electron/preload/index.cjs")]
    return candidates.find(existsSync) ?? candidates[0]
  }
  async function openRemoteWindow(payload: { id: string; name: string; baseUrl: string; entryUrl?: string; proxySessionId?: string; skipTlsVerify: boolean; requireLoad?: boolean }) {
    return remoteWindows.serialize(payload.id, async () => {
      const base = requireHttpUrl(payload.baseUrl, "baseUrl")
      const target = requireHttpUrl(payload.entryUrl ?? payload.baseUrl, "entryUrl")
      const title = `${payload.name} - ${payload.baseUrl}`
      const existing = remoteWindows.reuse(payload.id, payload.proxySessionId)
      if (existing) {
        const allowedOrigins = new Set([base.origin, target.origin])
        existing.setTitle(title)
        const restoreDictationTarget = remoteDictation.setRemoteTarget(existing, target, base)
        try {
          await navigateRemoteWindow(existing, target, allowedOrigins, remoteOrigins, insecureOrigins, payload.skipTlsVerify)
        } catch (error) {
          restoreDictationTarget()
          throw error
        }
        return
      }
      const remoteSession = session.fromPartition(resolveRemoteSessionPartition(payload.id, payload.proxySessionId))
      const window = new BrowserWindow({
        width: 1400, height: 900, minWidth: MIN_WINDOW_WIDTH, minHeight: 600, backgroundColor: "#1a1a1a", icon: getIconPath(), title,
        // A launch connection shows the window only once its page has loaded.
        ...(payload.requireLoad ? { show: false } : {}),
        webPreferences: { session: remoteSession, preload: getPreloadPath(), contextIsolation: true, nodeIntegration: false, spellcheck: !isMac, additionalArguments: ["--codenomad-window-context=remote"] },
      })
      if (payload.requireLoad) launchWindows.add(window)
      const nativeWindowId = window.id
      const webContentsId = window.webContents.id
      const allowedOrigins = new Set([base.origin, target.origin])
      installWindowSizeConstraints(window, () => screen.getDisplayMatching(window.getBounds()).workArea)
      installWindowZoomInput(window, (level) => setWindowZoomLevel(window, level))
      remoteWindows.register(payload.id, window, payload.proxySessionId)
      remoteDictation.observeRemote(window)
      remoteDictation.setRemoteTarget(window, target, base)
      bindNotificationBadge(window)
      configureMediaPermissionHandlers(() => BrowserWindow.getAllWindows()
        .filter((candidate) => candidate.webContents.session === remoteSession)
        .flatMap((candidate) => [...(remoteOrigins.get(candidate.id) ?? [])]), remoteSession, undefined,
        contents => deviceSpeech.authorizeRendererMicrophone(contents.id))
      window.setTitle(title)
      window.webContents.on("page-title-updated", (event) => { event.preventDefault(); window.setTitle(title) })
      setupNavigationGuards(window, undefined, getAllowedOrigins, getLoadingUrl)
      lifecycle.attach({ id: "", window, tracker: null, persisted: false })
      window.once("session-end", remoteDictation.revoke)
      window.on("closed", () => { remoteOrigins.delete(nativeWindowId); insecureOrigins.delete(webContentsId) })
      const navigate = () => navigateRemoteWindow(window, target, allowedOrigins, remoteOrigins, insecureOrigins, payload.skipTlsVerify)
      const showUnavailable = () => showRemoteUnavailable(remoteRecovery, window, loadingTarget(), navigate)
      await loadNewRemoteWindow(window, navigate, showUnavailable, payload.requireLoad === true)
      launchWindows.delete(window)
      if (!window.isDestroyed() && !window.isVisible()) window.show()
    })
  }

  async function openPreferences(request: PreferencesRequest, toggle = false, resume = false, openerId?: string): Promise<void> {
    if (resume && clientState.lastPreferences) request = { ...request, section: clientState.lastPreferences.section, scrollTop: clientState.lastPreferences.scrollTop }
    if (toggle && preferencesWindows.current()) {
      preferencesWindows.current()?.close()
      return
    }
    const reused = preferencesWindows.reuse(request, openerId)
    if (reused) {
      if (!preferencesWindows.isReady(reused)) await clientState.setPreferences(request)
      return
    }
    if (!backendTargetUrl) throw new Error("Local CodeNomad server is unavailable")
    const saved = clientState.preferencesWindow
    const bounds = saved ? clampWindowBounds(saved.bounds, screen.getAllDisplays().map(display => ({ ...display.workArea, scaleFactor: display.scaleFactor })), { width: 760, height: 560 }) : undefined
    const window = new BrowserWindow({
      width: bounds?.width ?? 1100, height: bounds?.height ?? 760, minWidth: 760, minHeight: 560,
      ...(bounds ? { x: bounds.x, y: bounds.y } : {}), show: false,
      useContentSize: true, ...applicationWindowChrome, autoHideMenuBar: true, backgroundColor: "#1a1a1a", icon: getIconPath(), title: "Preferences",
      webPreferences: {
        preload: getPreloadPath(), contextIsolation: true, nodeIntegration: false, spellcheck: !isMac,
        additionalArguments: ["--codenomad-window-context=preferences"],
      },
    })
    const nativeWindowId = window.id
    const webContentsId = window.webContents.id
    if (!isMac) window.setMenuBarVisibility(false)
    preferencesWindows.register(window, request, openerId)
    const tracker = new WindowStateTracker(window, {
      activeWindowId: "preferences",
      saveWindowState: state => clientState.savePreferencesWindow(state),
      flush: () => clientState.flush(),
    }, saved && bounds ? { ...saved, bounds } : saved)
    preferencesTracker = tracker
    window.on("closed", () => { if (preferencesTracker === tracker) preferencesTracker = null })
    restoreWindowState(window, saved, bounds)
    installWindowZoomInput(window, level => tracker.setZoomLevel(level))
    window.show()
    preferencesNavigation = new ClientStateNavigationController(window, {
      clientStateManager: { isPrimary: false },
      isTrustedOrigin: (url) => isAllowedRendererOrigin(url, getAllowedOrigins(window)),
      reportFlushError: () => {},
      lifecycle: navigationLifecycle,
    })
    setupNavigationGuards(window, preferencesNavigation, getAllowedOrigins, getLoadingUrl)
    lifecycle.attachSupportWindow(window)
    window.webContents.on("page-title-updated", (event) => { event.preventDefault(); window.setTitle("Preferences") })
    window.on("closed", () => {
      remoteOrigins.delete(nativeWindowId)
      insecureOrigins.delete(webContentsId)
      preferencesNavigation = null
      preferencesTransition = undefined
      if (!lifecycle.isExitAllowed()) {
        void clientState.setPreferences(undefined).catch((error) => console.warn("[client-state] failed to close Preferences", error))
      }
    })
    if (isMac) window.webContents.session.setSpellCheckerEnabled(false)
    await navigatePreferences(window, backendTargetUrl)
    if (window.isDestroyed() || preferencesWindows.current() !== window) return
    await clientState.setPreferences(request)
  }

  async function navigatePreferences(window: BrowserWindow, url: string): Promise<void> {
    if (preferencesWindows.isReady(window)) {
      requestPreferencesTransition(window, `backend:${url}`, () => void navigatePreferencesNow(window, url))
      return
    }
    await navigatePreferencesNow(window, url)
  }

  async function navigatePreferencesNow(window: BrowserWindow, url: string): Promise<void> {
    const navigation = preferencesNavigation
    const request = preferencesWindows.request(window)
    if (!navigation || !request) return
    const target = createPreferencesUrl(url, request.section)
    await navigation.navigate(async (current, generation) => {
      if (!navigation.isCurrent(generation)) return
      await navigateRemoteWindow(current, target, new Set([target.origin]), remoteOrigins, insecureOrigins, false)
    }).catch(async (error) => {
      if (!isIgnorableNavigationError(error)) console.warn("[electron] failed to load Preferences; showing loading screen", error)
      await loadPreferencesLoadingNow(window)
    })
  }

  async function loadPreferencesLoading(window: BrowserWindow): Promise<void> {
    if (preferencesWindows.isReady(window)) {
      requestPreferencesTransition(window, "loading", () => void loadPreferencesLoadingNow(window))
      return
    }
    await loadPreferencesLoadingNow(window)
  }

  function requestPreferencesTransition(window: BrowserWindow, key: string, run: () => void): void {
    if (preferencesTransition?.key === key) return
    const id = ++preferencesTransitionId
    preferencesTransition = { id, key, run }
    window.webContents.send("preferences:transition-requested", { id })
  }

  async function loadPreferencesLoadingNow(window: BrowserWindow): Promise<void> {
    const navigation = preferencesNavigation
    if (!navigation || preferencesWindows.current() !== window) return
    preferencesWindows.suspendGuard(window)
    const target = loadingTarget()
    await navigation.navigate(async (current, generation) => {
      if (!navigation.isCurrent(generation)) return
      await (target.url ? current.loadURL(target.url) : current.loadFile(target.file!))
      if (navigation.isCurrent(generation)) remoteOrigins.delete(current.id)
    }).catch((error) => {
      preferencesWindows.cancelNavigation(window)
      if (!isIgnorableNavigationError(error)) console.error("[electron] failed to load Preferences loading screen", error)
    })
  }
}

function setupNavigationGuards(
  window: BrowserWindow,
  navigation: ClientStateNavigationController | undefined,
  allowedOrigins: (window: BrowserWindow) => string[],
  loadingUrl: () => string,
) {
  const external = openExternalWithFeedback
  const decide = (url: string) => decideNavigation(url, allowedOrigins(window), loadingUrl())
  window.webContents.setWindowOpenHandler(({ url }) => {
    if (decide(url) === "external") void external(url)
    return { action: "deny" }
  })
  window.webContents.on("will-navigate", (event, url) => {
    const decision = decide(url)
    if (decision !== "allow") { event.preventDefault(); if (decision === "external") void external(url) }
    else if (navigation) { event.preventDefault(); void navigation.navigate((target) => target.loadURL(url)) }
  })
  window.webContents.on("will-redirect", (event, url) => {
    const decision = decide(url)
    if (decision !== "allow") { event.preventDefault(); if (decision === "external") void external(url) }
  })
}

function isIgnorableNavigationError(error: unknown): boolean {
  const text = error instanceof Error ? `${(error as Error & { code?: string }).code ?? ""} ${error.message}` : String(error)
  return text.includes("ERR_ABORTED") || text.includes("ERR_FAILED")
}

async function exchangeBootstrapToken(baseUrl: string, token: string, cli: CliProcessManager): Promise<boolean> {
  const target = new URL("/api/auth/token", baseUrl)
  const body = JSON.stringify({ token })
  const transport = target.protocol === "https:" ? https : http
  const result = await new Promise<{ status: number; cookie?: string }>((resolve, reject) => {
    const request = transport.request(target, { method: "POST", headers: { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body) } }, (response) => {
      response.resume()
      resolve({ status: response.statusCode ?? 0, cookie: response.headers["set-cookie"]?.[0] })
    })
    request.on("error", reject); request.end(body)
  })
  if (result.status !== 200 || !result.cookie) return false
  const first = result.cookie.split(";", 1)[0] ?? ""
  const separator = first.indexOf("=")
  if (first.slice(0, separator).trim() !== cli.getAuthCookieName()) return false
  await session.defaultSession.cookies.set({ url: baseUrl, name: cli.getAuthCookieName(), value: decodeURIComponent(first.slice(separator + 1).trim()), httpOnly: true, path: "/", sameSite: "lax" })
  return true
}

if (isMac) app.commandLine.appendSwitch("disable-spell-checking")
