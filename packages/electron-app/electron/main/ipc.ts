import { Notification, dialog, ipcMain, powerSaveBlocker, shell, type BrowserWindow, type IpcMainInvokeEvent } from "electron"
import fs from "node:fs"
import { setupDialogIPC } from "./dialog-ipc"
import { requestMicrophoneAccess } from "./permissions"
import type { CliProcessManager } from "./process-manager"
import { openLocalPath, openWorkspaceTarget, type LocalPathResult, type WorkspaceEditor, type WorkspaceOpenTarget } from "./workspace-open"
import { popupTitlebarMenu, setWorkspaceMenuEnabled, type TitlebarMenu } from "./menu"
import { requireHttpUrl } from "./navigation-security"
import { validateMainFrame } from "./ipc-security"
import { setupNotificationIPC } from "./notification-ipc"
import type { BrowserController } from "./browser-controller"

interface LocalSender {
  id: string
  window: BrowserWindow
}

interface CliIPCDependencies {
  resolveLocal(sender: IpcMainInvokeEvent["sender"]): LocalSender | undefined
  resolvePreferences?(sender: IpcMainInvokeEvent["sender"]): BrowserWindow | undefined
  resolveRemote(sender: IpcMainInvokeEvent["sender"]): BrowserWindow | undefined
  resolveDictation?(event: IpcMainInvokeEvent): BrowserWindow | undefined
  getAllowedOrigins(window: BrowserWindow): string[]
  getLoadingUrl(): string
  openRemoteWindow(payload: { id: string; name: string; baseUrl: string; entryUrl?: string; proxySessionId?: string; skipTlsVerify: boolean; requireLoad?: boolean }): Promise<void>
  newWindow(): Promise<unknown>
  /**
   * The retry of the unavailable-server document the host loaded in a remote window, when `token` and
   * the sender's committed main frame are exactly that document's; undefined for any other request.
   */
  resolveRemoteRecovery(event: IpcMainInvokeEvent, token: unknown): (() => Promise<void>) | undefined
  openLocalWindow(): Promise<unknown>
  nextFolder(windowId: string): string | null
  acknowledgeFolder(windowId: string, folder: string, opened: boolean): void
  nextConnection(windowId: string): { target: string; failure?: string; hidden: boolean } | null
  acknowledgeConnection(windowId: string, target: string, failure: string | null, handOff: boolean): void
  browserController: BrowserController
}

async function resolveLocalWorkspaceFolder(window: BrowserWindow, cliManager: CliProcessManager, instanceId: string, worktreeSlug: string): Promise<string> {
  const baseUrl = cliManager.getStatus().url
  if (!baseUrl) throw new Error("Local CodeNomad server is unavailable")
  const cookieName = cliManager.getAuthCookieName()
  const cookie = (await window.webContents.session.cookies.get({ url: baseUrl, name: cookieName }))[0]
  const headers = cookie ? { Cookie: `${cookie.name}=${cookie.value}` } : undefined
  const workspaceResponse = await fetch(`${baseUrl.replace(/\/$/, "")}/api/workspaces/${encodeURIComponent(instanceId)}`, { headers, signal: AbortSignal.timeout(5_000) })
  if (!workspaceResponse.ok) throw new Error("Workspace is not active")
  const workspace = await workspaceResponse.json() as { path?: unknown }
  if (typeof workspace.path !== "string") throw new Error("Workspace path is unavailable")
  if (worktreeSlug === "root") return workspace.path
  const response = await fetch(`${baseUrl.replace(/\/$/, "")}/api/workspaces/${encodeURIComponent(instanceId)}/worktrees`, { headers, signal: AbortSignal.timeout(5_000) })
  if (!response.ok) throw new Error("Workspace worktrees are unavailable")
  const payload = await response.json() as { worktrees?: Array<{ slug?: unknown; directory?: unknown }> }
  const worktree = payload.worktrees?.find((candidate) => candidate.slug === worktreeSlug)
  if (!worktree || typeof worktree.directory !== "string") throw new Error("Selected worktree is unavailable")
  return worktree.directory
}

export function setupCliIPC(cliManager: CliProcessManager, dependencies: CliIPCDependencies) {
  let wakeLockId: number | null = null
  let managedRenewal: Promise<boolean> | undefined
  const wakeLockWindows = new Set<number>()
  const wakeCleanupInstalled = new Set<number>()
  const local = (event: IpcMainInvokeEvent): LocalSender => {
    const record = dependencies.resolveLocal(event.sender)
    if (!record) throw new Error("Native operation is limited to local windows")
    validateMainFrame(event, record.window, dependencies.getAllowedOrigins(record.window))
    return record
  }
  const settings = (event: IpcMainInvokeEvent, allowedFileUrl?: string): BrowserWindow => {
    const record = dependencies.resolveLocal(event.sender)
    const window = record?.window ?? dependencies.resolvePreferences?.(event.sender)
    if (!window) throw new Error("Native settings operation requires a local application window")
    validateMainFrame(event, window, dependencies.getAllowedOrigins(window), allowedFileUrl)
    return window
  }
  const anyTrusted = (event: IpcMainInvokeEvent): BrowserWindow => {
    const window = dependencies.resolveLocal(event.sender)?.window ?? dependencies.resolvePreferences?.(event.sender) ?? dependencies.resolveRemote(event.sender)
    if (!window) throw new Error("Native operation requires a window")
    validateMainFrame(event, window, dependencies.getAllowedOrigins(window))
    return window
  }
  const remoteRecovery = (event: IpcMainInvokeEvent, token: unknown): (() => Promise<void>) => {
    const retry = dependencies.resolveRemoteRecovery(event, token)
    if (!retry) throw new Error("Remote recovery is limited to the unavailable-server page")
    return retry
  }
  const updateWakeLock = (): boolean => {
    if (wakeLockWindows.size > 0) {
      if (wakeLockId === null || !powerSaveBlocker.isStarted(wakeLockId)) wakeLockId = powerSaveBlocker.start("prevent-app-suspension")
      return true
    }
    if (wakeLockId !== null && powerSaveBlocker.isStarted(wakeLockId)) powerSaveBlocker.stop(wakeLockId)
    wakeLockId = null
    return false
  }

  ipcMain.handle("cli:getStatus", async (event) => { settings(event, dependencies.getLoadingUrl()); return cliManager.getStatus() })
  ipcMain.handle("cli:restart", async (event) => { settings(event); return cliManager.restart({ dev: process.env.NODE_ENV === "development" }) })
  ipcMain.handle("cli:renewManagedSession", async (event) => {
    const window = settings(event)
    const jar = window.webContents.session.cookies
    managedRenewal ??= cliManager.renewManagedSession((url, value) => jar.set({
      url, value, name: cliManager.getAuthCookieName(), httpOnly: true, path: "/", sameSite: "lax",
    })).catch(() => false).finally(() => { managedRenewal = undefined })
    return managedRenewal
  })
  ipcMain.handle("window:new", async (event) => { local(event); await dependencies.newWindow(); return { ok: true } })
  ipcMain.handle("window:nextFolder", async (event) => dependencies.nextFolder(local(event).id))
  ipcMain.handle("window:ackFolder", async (event, folder: unknown, opened: unknown) => {
    const { id } = local(event)
    if (typeof folder !== "string" || typeof opened !== "boolean") throw new Error("Invalid folder acknowledgement")
    dependencies.acknowledgeFolder(id, folder, opened)
    return { ok: true }
  })
  ipcMain.handle("window:nextConnection", async (event) => dependencies.nextConnection(local(event).id))
  ipcMain.handle("window:ackConnection", async (event, target: unknown, failure: unknown, handOff: unknown) => {
    const { id } = local(event)
    if (typeof target !== "string" || (failure !== null && typeof failure !== "string") || typeof handOff !== "boolean") throw new Error("Invalid connection acknowledgement")
    dependencies.acknowledgeConnection(id, target, failure, handOff)
    return { ok: true }
  })
  ipcMain.handle("menu:popup", async (event, menu: unknown, x: unknown, y: unknown) => {
    const { window } = local(event)
    if ((menu !== "file" && menu !== "edit" && menu !== "view" && menu !== "window" && menu !== "help")
      || typeof x !== "number" || typeof y !== "number") throw new Error("Invalid titlebar menu request")
    popupTitlebarMenu(window, menu as TitlebarMenu, x, y)
  })
  ipcMain.handle("browser-target:register", async (event, payload: { sessionId?: unknown; registrationId?: unknown; guestWebContentsId?: unknown }) => {
    const { window } = local(event)
    dependencies.browserController.register(window.webContents, payload as {
      sessionId: string
      registrationId: string
      guestWebContentsId: number
      instanceId?: string
    })
    return { ok: true }
  })
  ipcMain.handle("browser-target:emulate", async (event, registrationId: unknown, preset: unknown) => {
    const { window } = local(event)
    await dependencies.browserController.emulate(window.webContents, registrationId, preset)
  })
  ipcMain.handle("browser-target:history", async (event, guestId: unknown, entryId: unknown) => {
    const { window } = local(event)
    return dependencies.browserController.history(window.webContents, guestId, entryId)
  })
  ipcMain.handle("browser-target:claimOpen", async (event, requestID: unknown, response: unknown) => {
    const window = local(event).window
    return dependencies.browserController.claimOpen(window.webContents, requestID, response)
  })
  ipcMain.handle("browser-target:ownership", (event, input: unknown) =>
    dependencies.browserController.changeOwnership(local(event).window.webContents, input))
  ipcMain.handle("browser-target:releaseOpen", async (event, requestID: unknown) => {
    const { window } = local(event)
    return dependencies.browserController.releaseOpen(window.webContents, requestID)
  })
  ipcMain.handle("browser-target:unregister", async (event, registrationId: unknown) => {
    const { window } = local(event)
    dependencies.browserController.unregister(window.webContents, registrationId)
    return { ok: true }
  })

  setupDialogIPC(ipcMain, { resolveWindow: settings, showOpenDialog: (window, options) => dialog.showOpenDialog(window, options) })

  ipcMain.handle("filesystem:getDirectoryPaths", async (event, paths: unknown): Promise<string[]> => {
    local(event)
    if (!Array.isArray(paths)) return []
    return paths.filter((value): value is string => {
      if (typeof value !== "string" || !value.trim()) return false
      try { return fs.statSync(value).isDirectory() } catch { return false }
    })
  })

  ipcMain.handle("workspace:openTarget", async (event, payload: { target?: unknown; instanceId?: unknown; worktreeSlug?: unknown; path?: unknown; editor?: unknown }): Promise<{ ok: true }> => {
    const { window } = local(event)
    const { target, instanceId, worktreeSlug, editor } = payload ?? {}
    if ((target !== "default" && target !== "reveal" && target !== "terminal" && target !== "editor")
      || typeof instanceId !== "string" || typeof worktreeSlug !== "string"
      || (payload?.path !== undefined && typeof payload.path !== "string")
      || (editor !== undefined && editor !== "vscode" && editor !== "cursor" && editor !== "zed" && editor !== "vscodium")) {
      throw new Error("Invalid workspace open request")
    }
    const folder = await resolveLocalWorkspaceFolder(window, cliManager, instanceId, worktreeSlug)
    await openWorkspaceTarget(target as WorkspaceOpenTarget, folder, payload?.path as string | undefined, editor as WorkspaceEditor | undefined, {
      openPath: (path) => shell.openPath(path), revealPath: (path) => shell.showItemInFolder(path),
    })
    return { ok: true }
  })

  ipcMain.handle("workspace:openLocalPath", async (event, payload: { path?: unknown; keep?: unknown }): Promise<{ result: LocalPathResult }> => {
    local(event)
    const { path, keep } = payload ?? {}
    if (typeof path !== "string" || (keep !== "none" && keep !== "text" && keep !== "files")) throw new Error("Invalid local path request")
    return { result: await openLocalPath(path, keep, {
      openPath: (target) => shell.openPath(target), revealPath: (target) => shell.showItemInFolder(target),
    }) }
  })

  ipcMain.handle("workspace:setMenuEnabled", (event, enabled: unknown, viewState: unknown): { ok: true } => {
    setWorkspaceMenuEnabled(local(event).window, enabled === true, viewState)
    return { ok: true }
  })

  ipcMain.handle("power:setWakeLock", async (event, enabled: boolean): Promise<{ enabled: boolean }> => {
    const window = anyTrusted(event)
    const id = window.webContents.id
    if (!wakeCleanupInstalled.has(id)) {
      wakeCleanupInstalled.add(id)
      window.webContents.once("destroyed", () => {
        wakeLockWindows.delete(id)
        wakeCleanupInstalled.delete(id)
        updateWakeLock()
      })
    }
    if (enabled) wakeLockWindows.add(id)
    else wakeLockWindows.delete(id)
    try { return { enabled: updateWakeLock() } } catch { return { enabled: false } }
  })

  ipcMain.handle("media:requestMicrophoneAccess", async (event): Promise<{ granted: boolean }> => {
    const dictation = dependencies.resolveDictation?.(event)
    if (!dictation) anyTrusted(event)
    const granted = await requestMicrophoneAccess()
    return { granted: granted && (!dictation || dependencies.resolveDictation?.(event) === dictation) }
  })
  ipcMain.handle("remote:openWindow", async (event, payload: { id: string; name: string; baseUrl: string; entryUrl?: string; proxySessionId?: string; skipTlsVerify: boolean; requireLoad?: boolean }) => {
    settings(event)
    if (!payload || typeof payload.id !== "string" || !payload.id.trim() || typeof payload.name !== "string" || typeof payload.baseUrl !== "string"
      || (payload.entryUrl !== undefined && typeof payload.entryUrl !== "string")
      || (payload.proxySessionId !== undefined && typeof payload.proxySessionId !== "string")
      || typeof payload.skipTlsVerify !== "boolean" || (payload.requireLoad !== undefined && typeof payload.requireLoad !== "boolean")) {
      throw new Error("Invalid remote window request")
    }
    requireHttpUrl(payload.baseUrl, "baseUrl")
    if (payload.entryUrl !== undefined) requireHttpUrl(payload.entryUrl, "entryUrl")
    await dependencies.openRemoteWindow(payload)
    return { ok: true }
  })
  ipcMain.handle("remote:retry", async (event, token: unknown) => { await remoteRecovery(event, token)(); return { ok: true } })
  ipcMain.handle("remote:openLocalWindow", async (event, token: unknown) => {
    remoteRecovery(event, token)
    await dependencies.openLocalWindow()
    return { ok: true }
  })
  setupNotificationIPC(ipcMain, anyTrusted, options => Notification.isSupported() ? new Notification(options) : undefined)
}
