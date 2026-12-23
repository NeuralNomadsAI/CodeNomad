import { randomUUID } from "node:crypto"
import { isConnectionRefused } from "../connection-errors"
import { parsePageAction, type RefAction } from "../../automation/page/parse"
import { formatDeveloperTarget, parseDeveloperTarget } from "../../automation/developer-target-selector"
import { isRestartSuccessor, readDeveloperTarget, type DeveloperRestart } from "../../automation/developer-restart"
import { MAX_REGISTRATIONS, registrations, type DiscoveredBridgeRegistration } from "./bridge-registry"
import {
  callBridge,
  INSPECTION_TIMEOUT_MS,
  PROBE_CONCURRENCY,
  PROBE_TIMEOUT_MS,
  RECONNECT_INTERVAL_MS,
  REQUEST_TIMEOUT_MS,
} from "./bridge-transport"

const MAX_QUERY_LENGTH = 200

export type DeveloperAction =
  | { action: "inspect"; ref?: string; query?: string }
  | RefAction
  | { action: "restart" }
  | { action: "screenshot" }

export interface ProbedBridge {
  registration: DiscoveredBridgeRegistration
  nativeIdentity: string
  runId: string
  windows?: DeveloperWindowCandidate[]
  windowId?: string
  windowInstance?: string
  pin?: string
}

export interface DeveloperWindowCandidate {
  windowId: string
  windowInstance?: string
  focused: boolean
  session: "visible" | "open" | "elsewhere" | "unknown"
  tabId?: string
  /** The exact window when the backend serves several. */
  target?: string
  /** On another computer connected to this server. */
  remote?: boolean
  computer?: string
}

export interface InspectionResult {
  /** The window's computer, when it is not the server's own. */
  computer?: string
  target: { title: string; url: string }
  context: { windowId: string; windowInstance?: string; instanceId: string | null; sessionId: string | null; tabId?: string | null }
  snapshot: string
  collapsed: number
  diagnostics: Array<{ level: string; text: string }>
}

export function parseDeveloperAction(input: unknown): DeveloperAction {
  if (!input || typeof input !== "object") throw new Error("Native automation input must be an object")
  const value = input as Record<string, unknown>
  switch (value.action) {
    case "inspect": {
      return { action: "inspect", ...inspectionScope(value, "inspect") }
    }
    case "restart":
    case "screenshot":
      return { action: value.action }
    default: {
      const page = parsePageAction(value, "inspection")
      if (!page) throw new Error("Unsupported native automation action")
      return page
    }
  }
}

function inspectionScope(value: Record<string, unknown>, action: string): { ref?: string; query?: string } {
  if (value.ref !== undefined && typeof value.ref !== "string") throw new Error(`${action} ref must be a ref from the latest inspection`)
  if (value.query !== undefined && (typeof value.query !== "string" || value.query.length > MAX_QUERY_LENGTH)) {
    throw new Error(`${action} query must be text of at most ${MAX_QUERY_LENGTH} characters`)
  }
  return { ...(value.ref ? { ref: value.ref as string } : {}),
    ...(typeof value.query === "string" && value.query.trim() ? { query: value.query } : {}) }
}

/** Plain text: an indented outline reads far cheaper than the same tree as indented JSON. */
export function formatInspection(result: InspectionResult): string {
  const { target, context } = result
  const lines = [
    `CodeNomad window ${context.windowId}${result.computer ? ` on another computer (${result.computer})` : ""}${context.tabId ? ` · tab ${context.tabId}` : ""} · workspace ${context.instanceId ?? "none"} · conversation ${context.sessionId ?? "none"}`,
    `${target.title} — ${target.url}`,
    "",
    result.snapshot,
  ]
  if (result.collapsed > 0) {
    lines.push("", "A line ending in (+N hidden) collapses that element: inspect its ref to expand it. (+N more) stands for omitted siblings: inspect their parent's ref, or use query to find them.")
  }
  if (result.diagnostics.length) lines.push("", "Runtime diagnostics:", ...result.diagnostics.map(item => `- ${item.level}: ${item.text}`))
  return lines.join("\n")
}

function formatBridgeResult(resultValue: unknown, screenshot = { text: "Captured the connected CodeNomad build.", name: "codenomad.png" }) {
  const result = resultValue as { image?: { data: string; mime: string }; [key: string]: unknown } | undefined
  if (typeof result?.snapshot === "string" && result.target && result.context && Array.isArray(result.diagnostics)) {
    return { content: formatInspection(result as unknown as InspectionResult) }
  }
  if (result?.image) {
    const content = [
      { type: "text", text: screenshot.text },
      { type: "file", uri: `data:${result.image.mime};base64,${result.image.data}`, mime: result.image.mime, name: screenshot.name },
    ] as const
    return {
      content,
    }
  }
  return { content: JSON.stringify(result ?? null, null, 2) }
}

async function probeBridge(registration: DiscoveredBridgeRegistration, sessionID: string, inventory?: boolean, selector?: string): Promise<ProbedBridge | undefined> {
  try {
    const response = await callBridge(registration, { mode: "developer-probe", sessionID,
      ...(selector ? { purpose: "target", target: selector } : inventory ? { purpose: "targets" } : {}) },
    inventory ? INSPECTION_TIMEOUT_MS : PROBE_TIMEOUT_MS)
    const result = response.body.result as { available?: unknown; nativeIdentity?: unknown; runId?: unknown; windows?: unknown; windowId?: unknown; windowInstance?: unknown } | undefined
    const windows = Array.isArray(result?.windows) ? result.windows.slice(0, 16).filter((item): item is DeveloperWindowCandidate =>
      item && typeof item.windowId === "string" && ["visible", "open", "elsewhere", "unknown"].includes(item.session)) : undefined
    return response.status === 200 && result?.available === true && typeof result.nativeIdentity === "string" && typeof result.runId === "string"
      ? { registration, nativeIdentity: result.nativeIdentity, runId: result.runId, windows,
          windowId: typeof result.windowId === "string" ? result.windowId : undefined,
          windowInstance: typeof result.windowInstance === "string" ? result.windowInstance : undefined }
      : undefined
  } catch {
    return undefined
  }
}

async function probeBridges(
  active: DiscoveredBridgeRegistration[],
  sessionID: string,
  options: { limit?: number; inventory?: boolean; selector?: string; accept?: (bridge: ProbedBridge) => boolean } = {},
): Promise<ProbedBridge[]> {
  const found: ProbedBridge[] = []
  const limit = options.limit ?? 2
  for (let index = 0; index < active.length && found.length < limit; index += PROBE_CONCURRENCY) {
    const batch = await Promise.all(active.slice(index, index + PROBE_CONCURRENCY)
      .map((registration) => probeBridge(registration, sessionID, options.inventory, options.selector)))
    for (const value of batch) {
      if (value && (options.accept?.(value) ?? true)) found.push(value)
    }
  }
  return found
}

export function targetError(code: string, message: string): Error {
  return Object.assign(new Error(`${code}: ${message}`), { code })
}

function windowSelector(bridge: ProbedBridge, windowId: string, windowInstance?: string) {
  return formatDeveloperTarget({ nativeIdentity: bridge.nativeIdentity, runId: bridge.runId, windowId, windowInstance })
}

const runOf = (target: string) => parseDeveloperTarget(target).runId

/** Any window of this computer comes before a remote one. */
const windowRank = (window: DeveloperWindowCandidate) =>
  ["visible", "open", "elsewhere", "unknown"].indexOf(window.session) + (window.remote ? 4 : 0)

export async function executeDeveloperTool(inspectedTargets: Map<string, ProbedBridge>,
  sessionID: string, command: DeveloperAction,
  options: { inventory?: boolean; selector?: string; order?: string; isCurrent?: () => boolean; publish?: (target: ProbedBridge) => boolean } = {}) {
  let target = inspectedTargets.get(sessionID)
  let select = options.selector
  const freshInspection = command.action === "inspect" && !command.ref
  if (command.action === "inspect" && select) {
    const exact = select
    const matches = await probeBridges(await registrations(), sessionID, { selector: exact,
      accept: bridge => !!bridge.windowId && windowSelector(bridge, bridge.windowId, bridge.windowInstance) === exact })
    if (!matches.length) throw targetError("target-gone", "The selected window is unavailable; list the targets again")
    if (matches.length > 1) throw targetError("ambiguous-target", "Several backends returned the selected window")
    target = matches[0]
  } else if (command.action === "inspect" && (options.inventory || !target && !command.ref)) {
    const bridges = await probeBridges(await registrations(), sessionID, { inventory: true, limit: MAX_REGISTRATIONS })
    const windows = bridges.flatMap(bridge => (bridge.windows ?? []).map(window => ({
      bridge, rank: windowRank(window), window,
      target: window.target ?? windowSelector(bridge, window.windowId, window.windowInstance),
    })))
    if (options.inventory) return formatBridgeResult({ targets: windows.map(({ target, window }) => ({ target, ...window })) })
    const best = windows.reduce<typeof windows[number] | undefined>((chosen, item) => !chosen || item.rank < chosen.rank ? item : chosen, undefined)
    if (!best) {
      if (bridges.some(bridge => bridge.windows === undefined)) {
        throw targetError("unsupported-target", "Update CodeNomad to select a window")
      }
      throw targetError("no-window", "No ready CodeNomad window for this session")
    }
    // Windows of one application share its run; the first is the main one.
    if (windows.some(item => item.rank === best.rank && (item.bridge !== best.bridge || runOf(item.target) !== runOf(best.target)))) {
      throw targetError("ambiguous-target", "Several CodeNomad windows match; choose one in inspect({targets:true})")
    }
    target = best.bridge
    select = best.target
  }
  if (!target || !freshInspection && !target.pin) {
    throw targetError("inspect-required", target
      ? "The backend did not return an inspection receipt; update CodeNomad and inspect again"
      : "Run codenomad.inspect before acting on or restarting CodeNomad")
  }
  if (freshInspection && !select && !target.pin) {
    if (!target.windowId) throw targetError("target-gone", "The selected window is unavailable; list the targets again")
    select = windowSelector(target, target.windowId, target.windowInstance)
  }
  if (command.action === "restart") {
    return restartDesktop(inspectedTargets, sessionID, target, options.order!, options.isCurrent!, options.publish!)
  }
  if (options.isCurrent && !options.isCurrent()) throw targetError("stale-inspection", "A newer inspection selected the window")
  const response = await callBridge(target.registration, { mode: "developer-execute", sessionID, command,
    ...(select ? { target: select } : target.pin ? { pin: target.pin } : {}), ...(options.order ? { order: options.order } : {}) },
    REQUEST_TIMEOUT_MS).catch(error => {
    if (isConnectionRefused(error)) throw targetError("target-gone", "The selected backend has closed; list the targets again")
    if (command.action !== "inspect" && command.action !== "screenshot" && command.action !== "wait") {
      throw new Error("The window action outcome is unknown. Inspect the window before retrying.", { cause: error })
    }
    throw error
  })
  if (response.status !== 200) {
    const message = response.body.error || `Native automation failed (${response.status})`
    throw typeof response.body.code === "string" ? targetError(response.body.code, message) : new Error(message)
  }
  if (options.publish) {
    const inspected = inspectedBridge(select ? { ...target, ...parseDeveloperTarget(select) } : target, response.body.result)
    if (!inspected) throw targetError("target-gone", "The inspection returned a different window; list the targets again")
    if (!options.publish(inspected)) throw targetError("stale-inspection", "A newer inspection selected the window")
  }
  return formatBridgeResult(response.body.result)
}

function inspectedBridge(target: ProbedBridge, result: unknown): ProbedBridge | undefined {
  const pin = (result as { pin?: unknown } | undefined)?.pin
  const context = (result as Partial<InspectionResult> | undefined)?.context
  if (!context || context.windowId !== target.windowId || context.windowInstance !== target.windowInstance) return undefined
  return { ...target, pin: typeof pin === "string" && pin ? pin : undefined }
}

async function restartDesktop(inspectedTargets: Map<string, ProbedBridge>, sessionID: string, pinned: ProbedBridge,
  order: string, isCurrent: () => boolean, publish: (target: ProbedBridge) => boolean) {
  const target = readDeveloperTarget(pinned)
  if (!target || !pinned.pin) throw new Error("Restart requires a fresh inspection and matching desktop automation version")
  const existingTokens = new Set((await registrations()).map(({ token }) => token))
  // A remote window restarts without its server, which then confirms the successor itself.
  existingTokens.delete(pinned.registration.token)
  if (!isCurrent()) throw targetError("stale-inspection", "A newer inspection selected the window")
  inspectedTargets.delete(sessionID)
  const expected = { ...target, restartId: randomUUID() }
  const reconnect = () => waitForRestart(sessionID, expected, existingTokens, order, isCurrent, publish)
  let response
  try {
    response = await callBridge(pinned.registration, { mode: "developer-restart", sessionID, command: expected, pin: pinned.pin }, REQUEST_TIMEOUT_MS)
  } catch (error) {
    if (isConnectionRefused(error)) throw targetError("target-gone", "The selected backend has closed; list the targets again")
    // Admission can close the reply channel. Read the successor; never send the command again.
    return reconnect()
  }
  // Only the successor can confirm the restart, even if its predecessor acknowledged it.
  if (response.status === 200 || response.status === 502 && response.body?.code === "restart-outcome-unknown") return reconnect()
  // A refused restart can consume the receipt. Keep the exact window for a fresh inspection.
  if (response.status === 409 && response.body?.error) publish({ ...pinned, pin: undefined })
  const message = response.body?.error || `Native restart failed (${response.status})`
  throw typeof response.body?.code === "string" ? targetError(response.body.code, message) : new Error(message)
}

async function waitForRestart(
  sessionID: string,
  expected: DeveloperRestart,
  existingTokens: ReadonlySet<string>,
  order: string,
  isCurrent: () => boolean,
  publish: (target: ProbedBridge) => boolean,
) {
  const deadline = Date.now() + REQUEST_TIMEOUT_MS
  const signal = AbortSignal.timeout(REQUEST_TIMEOUT_MS)
  const current = () => !signal.aborted && Date.now() < deadline
  let reconnected = false
  const superseded = { content: "CodeNomad restarted; the original inspection was not restored. Inspect again." }
  while (current()) {
    const active = (await registrations({}, signal).catch(() => [])).filter(({ token }) => !existingTokens.has(token))
    for (let index = 0; index < active.length && current(); index += PROBE_CONCURRENCY) {
      const batch = await Promise.allSettled(active.slice(index, index + PROBE_CONCURRENCY).map(async registration => ({
        registration,
        response: await callBridge(registration, { mode: "developer-reconnect", sessionID, command: expected, order,
          ...(!isCurrent() ? { purpose: "confirm" } : {}) },
          INSPECTION_TIMEOUT_MS, signal),
      })))
      for (const candidate of batch) {
        if (!current()) break
        if (candidate.status !== "fulfilled") continue
        const { registration, response } = candidate.value
        if (response.status !== 200 || !response.body || typeof response.body !== "object") continue
        const target = readDeveloperTarget(response.body.developerTarget)
        if (!target || !isRestartSuccessor(expected, target, response.body.restartId)) continue
        reconnected = true
        if (response.body.windowState === "superseded" || !isCurrent()) return superseded
        if (response.body.windowState === "missing") {
          return { content: "CodeNomad restarted, but the inspected window was not restored." }
        }
        const inspected = inspectedBridge({ registration, ...target }, response.body.result)
        if (response.body.windowState === "inspected" && inspected?.pin && (!expected.windowInstance || target.windowInstance)) {
          let formatted
          try { formatted = formatBridgeResult(response.body.result) } catch { continue }
          if (!current()) break
          if (!publish(inspected)) return superseded
          return formatted
        }
      }
    }
    await new Promise((resolve) => setTimeout(resolve, Math.min(RECONNECT_INTERVAL_MS, Math.max(0, deadline - Date.now()))))
  }
  if (reconnected) return { content: "CodeNomad restarted, but the inspected window could not be inspected again." }
  throw new Error("CodeNomad restart could not be confirmed. Inspect again before retrying.")
}
