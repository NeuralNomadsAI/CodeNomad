import { createSignal, type Accessor } from "solid-js"
import type { OpenCodeUpdateStatus } from "../../../server/src/api-types"
import { serverApi, type ServerApi } from "../lib/api-client"
import { hostDeclares } from "../lib/server-meta"
import { hostSupports } from "../lib/backend-capabilities"

export type OpenCodeSetupApi = Pick<
  ServerApi,
  "fetchOpenCodeUpdateStatus" | "updateOpenCode" | "startOpenCode" | "reloadOpenCodeConfiguration"
>

const INSTALLATION_ERRORS = ["installation_busy", "installation_in_use", "legacy_replacement_required", "legacy_removed_install_failed",
  "legacy_partially_removed"] as const
export type OpenCodeInstallationError = typeof INSTALLATION_ERRORS[number]
export type OpenCodeSetupAction = "install" | "start" | "restart" | "reload"

export interface OpenCodeSetupController {
  status: Accessor<OpenCodeUpdateStatus | undefined>
  busy: Accessor<boolean>
  error: Accessor<boolean>
  checkError: Accessor<boolean>
  installationError: Accessor<OpenCodeInstallationError | undefined>
  action: Accessor<OpenCodeSetupAction | undefined>
  phase: Accessor<OpenCodeSetupAction | "check" | undefined>
  startedAt: Accessor<number | undefined>
  checking: Accessor<boolean>
  feedback: Accessor<"checked" | "reloaded" | undefined>
  isConnected: (status?: OpenCodeUpdateStatus) => boolean
  canContinue: () => boolean
  continueSetup: () => Promise<void>
  invalidate: () => void
  refresh: (afterMutation?: boolean, announce?: boolean) => Promise<void>
  run: (action: OpenCodeSetupAction, options?: { resumeWorkspace?: boolean; replaceLegacy?: { path: string; version: string } }) => Promise<OpenCodeUpdateStatus | undefined>
  dispose: () => void
}

interface OpenCodeSetupControllerOptions {
  /** False when the backend has no OpenCode administration routes: no setup status to show. */
  available?: () => Promise<boolean>
  onPresentation?: () => void
  onGenerationChange?: () => void
  canContinue?: () => boolean
  onContinue?: (refresh: () => Promise<void>, isCurrent: () => boolean, isConnected: () => boolean) => Promise<void>
  onReady?: (action: OpenCodeSetupAction, status: OpenCodeUpdateStatus, options: { resumeWorkspace?: boolean }) => Promise<void>
}

export function createOpenCodeSetupController(
  getApi: () => OpenCodeSetupApi | undefined,
  controllerOptions: OpenCodeSetupControllerOptions = {},
): OpenCodeSetupController {
  const [status, setStatus] = createSignal<OpenCodeUpdateStatus>()
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal(false)
  const [checkError, setCheckError] = createSignal(false)
  const [installationError, setInstallationError] = createSignal<OpenCodeInstallationError>()
  const [action, setAction] = createSignal<OpenCodeSetupAction>()
  const [phase, setPhase] = createSignal<OpenCodeSetupAction | "check">()
  const [startedAt, setStartedAt] = createSignal<number>()
  const [checking, setChecking] = createSignal(false)
  const [feedback, setFeedback] = createSignal<"checked" | "reloaded">()
  let generation = 0
  let disposed = false
  let pending: { promise: Promise<void>; again: boolean; announce: boolean } | undefined

  const isConnected = (current = status()): boolean =>
    !checkError() && (current?.serviceState === "ready" || current?.serviceState === "restart_available")

  const invalidate = () => {
    if (disposed) return
    generation++
    controllerOptions.onGenerationChange?.()
    pending = undefined
    setStatus(undefined)
    setFeedback(undefined)
    setCheckError(false)
    setError(false)
    setInstallationError(undefined)
    void refresh()
  }

  const refresh = (afterMutation = false, announce = false): Promise<void> => {
    if (disposed) return Promise.resolve()
    if (announce) controllerOptions.onPresentation?.()
    if (busy() && !afterMutation) return Promise.resolve()
    if (pending) {
      pending.again = true
      pending.announce ||= announce
      return pending.promise
    }
    const epoch = generation
    const request = { promise: Promise.resolve(), again: false, announce }
    pending = request
    setChecking(true)
    setFeedback(undefined)
    request.promise = (async () => {
      do {
        request.again = false
        try {
          if (controllerOptions.available && !await controllerOptions.available()) return
          const api = getApi()
          if (!api) throw new Error("OpenCode backend unavailable")
          // Only the explicit Check action asks the server to re-probe installations.
          const next = await api.fetchOpenCodeUpdateStatus({ recheck: request.announce })
          if (disposed || epoch !== generation) return
          setStatus(next)
          setCheckError(false)
          // A successful status read does not mean the preceding install/action
          // succeeded. Keep its failure visible across refreshes and reopening;
          // a new explicit action or executable selection clears it.
          if (!request.again && request.announce && !next.checkError && !next.serviceError && next.state !== "error") {
            setFeedback("checked")
          }
        } catch {
          if (disposed || epoch !== generation) return
          setCheckError(true)
        }
      } while (request.again && !disposed && epoch === generation)
    })().finally(() => {
      if (pending === request) { pending = undefined; setChecking(false) }
    })
    return request.promise
  }

  const run = async (
    nextAction: OpenCodeSetupAction,
    options: { resumeWorkspace?: boolean; replaceLegacy?: { path: string; version: string } } = {},
  ): Promise<OpenCodeUpdateStatus | undefined> => {
    if (disposed || busy()) return
    controllerOptions.onPresentation?.()
    const epoch = ++generation
    controllerOptions.onGenerationChange?.()
    pending = undefined
    setBusy(true)
    setAction(nextAction)
    setStartedAt(Date.now())
    setPhase(nextAction === "install" ? "install" : "check")
    setFeedback(undefined)
    setError(false)
    setInstallationError(undefined)
    try {
      const api = getApi()
      if (!api) throw new Error("OpenCode backend unavailable")
      if (nextAction === "install") await api.updateOpenCode({ replaceLegacy: options.replaceLegacy })
      if (disposed || epoch !== generation) return
      // Installation can leave an older shared daemon running. Re-read first so
      // restart remains a separate explicit action, never an implicit interruption.
      setPhase("check")
      await refresh(true)
      if (disposed || epoch !== generation || checkError()) return
      if (nextAction === "reload" && !status()?.canReload) return
      if (nextAction !== "restart" && (status()?.serviceState === "restart_required" || status()?.serviceState === "incompatible")) return
      setPhase(nextAction === "install" ? "start" : nextAction)
      const currentApi = getApi()
      if (!currentApi) throw new Error("OpenCode backend unavailable")
      const next = nextAction === "reload"
        ? await currentApi.reloadOpenCodeConfiguration()
        : await currentApi.startOpenCode(nextAction === "restart")
      if (disposed || epoch !== generation) return
      setStatus(next)
      if (next.state === "ready" && (next.serviceState === "ready" || next.serviceState === "restart_available")) {
        if (nextAction === "reload") setFeedback("reloaded")
        await controllerOptions.onReady?.(nextAction, next, options)
        return next
      }
    } catch (caught) {
      if (!disposed && epoch === generation) {
        setPhase("check")
        await refresh(true)
        if (disposed || epoch !== generation) return
        setError(true)
        if (caught instanceof Error && (INSTALLATION_ERRORS as readonly string[]).includes(caught.message)) {
          setInstallationError(caught.message as OpenCodeInstallationError)
        }
      }
    } finally {
      setBusy(false)
      setAction(undefined)
      setPhase(undefined)
      setStartedAt(undefined)
      if (!disposed && epoch !== generation) void refresh()
    }
  }

  const continueSetup = async () => {
    if (!controllerOptions.onContinue || disposed || !isConnected() || busy() || checking()) return
    const epoch = generation
    await controllerOptions.onContinue(
      () => refresh(),
      () => !disposed && epoch === generation && !busy(),
      () => isConnected(),
    )
  }

  const dispose = () => {
    disposed = true
    generation++
    pending = undefined
  }

  return {
    status, busy, error, checkError, installationError, action, phase, startedAt, checking, feedback,
    isConnected,
    canContinue: () => controllerOptions.canContinue?.() ?? false,
    continueSetup,
    invalidate,
    refresh,
    run,
    dispose,
  }
}

export const [openCodeSetupOpen, setOpenCodeSetupOpen] = createSignal(false)
let localGeneration = 0
let notifiedGeneration = -1
let presentation = 0
const [resume, setResume] = createSignal<(() => Promise<unknown>)>()
const [resumeRestore, setResumeRestore] = createSignal<(() => Promise<void>)>()
export const canContinueOpenCodeSetup = () => Boolean(resume() || resumeRestore())

/** Startup restoration is separate from the user's latest explicit folder-open retry. */
export function registerOpenCodeRestoreRecovery(retry: () => Promise<void>): () => void {
  setResumeRestore(() => retry)
  return () => { if (resumeRestore() === retry) setResumeRestore(undefined) }
}

function takeWorkspaceResume() {
  const retry = resume(), restore = resumeRestore()
  setResume(undefined)
  setResumeRestore(undefined)
  if (!retry && !restore) return undefined
  return async () => {
    // The explicit open goes first: restoration must respect its newer selection.
    try { await retry?.() } finally { await restore?.() }
  }
}

export const localOpenCodeSetup = createOpenCodeSetupController(() => serverApi, {
  available: () => hostDeclares("opencode-admin"),
  onPresentation: () => { presentation++ },
  onGenerationChange: () => { localGeneration++ },
  canContinue: canContinueOpenCodeSetup,
  onContinue: async (refresh, isCurrent, connected) => {
    const retry = resume()
    const restore = resumeRestore()
    await refresh()
    if (!isCurrent() || !connected() || resume() !== retry || resumeRestore() !== restore) return
    const proceed = takeWorkspaceResume()
    setOpenCodeSetupOpen(false)
    await proceed?.()
  },
  onReady: async (_action, status, options) => {
    // Info-panel maintenance must not resume a workspace-open request left in
    // a dismissed recovery dialog. Preserve it for explicit recovery instead.
    const retry = options.resumeWorkspace === false ? undefined : takeWorkspaceResume()
    if (retry && status.serviceState === "ready") setOpenCodeSetupOpen(false)
    await retry?.() // Workspace-open retry only; never a session prompt/mutation.
  },
})

export const openCodeSetupStatus = localOpenCodeSetup.status
export const openCodeSetupBusy = localOpenCodeSetup.busy
export const openCodeSetupError = localOpenCodeSetup.error
export const openCodeSetupCheckError = localOpenCodeSetup.checkError
export const openCodeInstallationError = localOpenCodeSetup.installationError
export const openCodeSetupAction = localOpenCodeSetup.action
export const openCodeSetupPhase = localOpenCodeSetup.phase
export const openCodeSetupStartedAt = localOpenCodeSetup.startedAt
export const openCodeSetupChecking = localOpenCodeSetup.checking
export const openCodeSetupFeedback = localOpenCodeSetup.feedback

export function isOpenCodeConnected(status = openCodeSetupStatus()): boolean {
  return localOpenCodeSetup.isConnected(status)
}

export function continueOpenCodeSetup() {
  return localOpenCodeSetup.continueSetup()
}

export function needsOpenCodeSetup(status = openCodeSetupStatus()): boolean {
  return status?.state === "missing" || status?.state === "update_required" || status?.serviceState === "restart_required" || status?.serviceState === "incompatible"
}

export function openOpenCodeSetup(retry?: () => Promise<unknown>) {
  presentation++
  if (retry) setResume(() => retry)
  setOpenCodeSetupOpen(true)
  void localOpenCodeSetup.refresh()
}

/** Release only this automatic presentation; explicit maintenance owns its dialog. */
export function openAutomaticOpenCodeSetup(): () => void {
  const owner = ++presentation
  setOpenCodeSetupOpen(true)
  return () => { if (presentation === owner) setOpenCodeSetupOpen(false) }
}

export function reportOpenCodeSetupRequired() {
  if (openCodeSetupBusy() || notifiedGeneration === localGeneration || !hostSupports("opencode-admin")) return
  notifiedGeneration = localGeneration
  openOpenCodeSetup()
}

export function invalidateOpenCodeSetup() {
  localOpenCodeSetup.invalidate()
}

export function refreshOpenCodeSetup(afterMutation = false, announce = false): Promise<void> {
  return localOpenCodeSetup.refresh(afterMutation, announce)
}

export function runOpenCodeSetup(
  action: OpenCodeSetupAction,
  options: { resumeWorkspace?: boolean; replaceLegacy?: { path: string; version: string } } = {},
): Promise<OpenCodeUpdateStatus | undefined> {
  return localOpenCodeSetup.run(action, options)
}
