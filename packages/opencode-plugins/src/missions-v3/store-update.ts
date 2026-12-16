import { isDeepStrictEqual } from "node:util"
import {
  activeRun, beforeFirstPass, lastAdmittedRun, missionDocKey,
  type MissionDocV3, type MissionNodeV3,
} from "./schema"
import type { MissionWrite } from "./store-commit"
import { MissionStoreError, hasBlockedByCycle, openAssignment, unlinkChild } from "./store-graph"

export { openAssignment }

export interface OpeningDispatchMeta {
  at?: number
  created?: number
  confirmed?: boolean
}

export function normalizeUpdateCandidate(
  current: MissionDocV3,
  initial: MissionDocV3,
  lookupDispatch: (messageID: string) => OpeningDispatchMeta | undefined,
): MissionDocV3 {
  let candidate = initial
  const state = candidate.autonomy
  if (state && candidate.status === "stopped" && current.status !== "stopped") {
    candidate = { ...candidate, autonomy: { ...state, phase: "finished" } }
  } else if (state && candidate.status === "paused" && current.status === "running"
    && (state.phase === "working" || state.phase === "children" || state.phase === "quota")) {
    candidate = { ...candidate, autonomy: { ...state, phase: "interrupted" } }
  }
  // Keep the execution fence and positive receipt on every pause path; skip no-op updates.
  if (candidate.status === "paused" && candidate.autonomy && candidate.pendingInstruction
    && isDeepStrictEqual(candidate.pendingInstruction, current.pendingInstruction)) {
    const { messageID } = candidate.pendingInstruction
    const dispatch = lookupDispatch(messageID)
    const at = dispatch?.created ?? dispatch?.at
    if (at !== undefined && candidate.autonomy.openingSince !== at) {
      candidate = { ...candidate, autonomy: { ...candidate.autonomy, openingSince: at } }
    }
    if (dispatch?.confirmed && candidate.acknowledgedOpeningID !== messageID) {
      candidate = { ...candidate, acknowledgedOpeningID: messageID }
    }
  }
  return candidate
}

export interface ChildLinkOutcome {
  firstLaunch: boolean
  result?: { status: "completed" | "failed"; summary?: string }
}

export function computeChildLinkOutcome(next: MissionDocV3, hasReparent: boolean): ChildLinkOutcome {
  // Before a pass exists, the link follows the current assignment. A
  // provisional failure or cancellation is not a result to carry forward.
  const firstLaunch = beforeFirstPass(next)
  // A calendar may already have been removed or expired. Preserve its
  // terminal status and take text only from a matching admission.
  const last = hasReparent && !firstLaunch && !activeRun(next) ? lastAdmittedRun(next) : undefined
  const outcome = next.status === "idle" || next.status === "paused" ? last?.status : next.status
  const result = last && (outcome === "completed" || outcome === "failed")
    ? { status: outcome, summary: next.autoReport && last.status === outcome ? last.summary : undefined } : undefined
  return { firstLaunch, result }
}

export function planSameParentLinkNodes(params: {
  current: MissionDocV3
  next: MissionDocV3
  parent: MissionDocV3
  updatedAt: number
  linkChanged: boolean
  calendarChanged: boolean
  result?: { status: "completed" | "failed"; summary?: string }
  buildParentNode: (child: MissionDocV3, existing: MissionNodeV3 | undefined, parent: MissionDocV3, now: number) => MissionNodeV3
}): MissionNodeV3[] | undefined {
  const { current, next, parent, updatedAt, linkChanged, calendarChanged, result, buildParentNode } = params
  const existing = parent.nodes.find(n => n.kind === "mission" && n.childMissionID === next.id)
  if (!existing) return undefined
  const node = buildParentNode(next, existing, parent, updatedAt)
  const status = calendarChanged || (next.status !== current.status && openAssignment(existing)) ? node.status : existing.status
  if (!linkChanged && (status === existing.status || (existing.status === "pending" && status === "ready"))) {
    return undefined
  }
  return parent.nodes.map(n => n !== existing ? n : {
    ...n, title: node.title, brief: node.brief, updatedAt, sessionID: next.sessionID, status,
    ...(next.status === "completed" || next.status === "failed" ? result : undefined),
  })
}

export function planReparentNewParentNodes(params: {
  next: MissionDocV3
  newParent: MissionDocV3
  previous?: MissionNodeV3
  updatedAt: number
  firstLaunch: boolean
  result?: { status: "completed" | "failed"; summary?: string }
  buildParentNode: (child: MissionDocV3, existing: MissionNodeV3 | undefined, parent: MissionDocV3, now: number) => MissionNodeV3
}): MissionNodeV3[] {
  const { next, newParent, previous, updatedAt, firstLaunch, result, buildParentNode } = params
  const existing = newParent.nodes.find(n => n.kind === "mission" && n.childMissionID === next.id)
  const node = buildParentNode(next, existing, newParent, updatedAt)
  const nextNode: MissionNodeV3 = result ? { ...node, ...result }
    : !firstLaunch && (next.status === "idle" || next.status === "paused") && (previous?.status === "completed" || previous?.status === "failed")
      ? { ...node, status: previous.status } : node
  return existing
    ? newParent.nodes.map(n => (n.kind === "mission" && n.childMissionID === next.id ? nextNode : n))
    : [...newParent.nodes, nextNode]
}

export function collectDescendantRootChanges(params: {
  current: MissionDocV3
  docsSnapshot: readonly MissionDocV3[]
  branch: readonly MissionDocV3[]
  rootID: string
  replacingCoordinator: boolean
  updatedAt: number
  normalizeAndValidate: (doc: MissionDocV3) => MissionDocV3
}): MissionWrite[] {
  const { current, docsSnapshot, branch, rootID, replacingCoordinator, updatedAt, normalizeAndValidate } = params
  const changes: MissionWrite[] = []
  const moved = rootID !== current.rootID
  const descendants = moved ? branch : docsSnapshot
  for (const desc of descendants) {
    // Pin the original parent for native verification before publishing its replacement.
    const pin = replacingCoordinator && desc.parentID === current.id && desc.sessionID && desc.nativeParentSessionID === undefined
    const child = pin ? { ...desc, nativeParentSessionID: current.sessionID } : desc
    if (moved && desc.rootID !== rootID) {
      changes.push({ before: desc, after: normalizeAndValidate({
        ...child, rootID, revision: desc.revision + 1, updatedAt: Math.max(updatedAt, desc.updatedAt),
      }) })
    } else if (pin) changes.push({ before: desc, after: child })
  }
  return changes
}

export function applyOpeningPathRevocations(params: {
  openingPaths: ReadonlyMap<AbortController, string[]>
  projectToken: string
  key: string
  parentChanged: boolean
  suspending: boolean
  holdingChildren: boolean
  ancestors: readonly MissionDocV3[]
}): void {
  const { openingPaths, projectToken, key, parentChanged, suspending, holdingChildren, ancestors } = params
  for (const [controller, path] of openingPaths) {
    const index = path.indexOf(key)
    if (index < 0) continue
    if (parentChanged) path.splice(index + 1, path.length, ...ancestors.map(d => missionDocKey(projectToken, d.id)))
    if (suspending || (holdingChildren && index > 0)) controller.abort("pause")
  }
}

export async function applyParentLinkUpdates(params: {
  current: MissionDocV3
  next: MissionDocV3
  parentChanged: boolean
  reparent: {
    buildParentNode: (child: MissionDocV3, existing: MissionNodeV3 | undefined, parent: MissionDocV3, updatedAt: number) => MissionNodeV3
    resuming?: (id: string) => boolean
    validateOnly: boolean
  } | undefined
  oldParent: MissionDocV3 | undefined
  ancestors: readonly MissionDocV3[]
  updatedAt: number
  getParent: (id: string) => Promise<MissionDocV3 | undefined>
  updateParent: (parent: MissionDocV3, nodes: readonly MissionNodeV3[]) => Promise<void>
}): Promise<void> {
  const { current, next, parentChanged, reparent, oldParent, ancestors, updatedAt, getParent, updateParent } = params
  const linkChanged = next.title !== current.title || next.objective !== current.objective
    || next.status !== current.status || next.sessionID !== current.sessionID
  const { firstLaunch, result } = computeChildLinkOutcome(next, Boolean(reparent))
  const calendarChanged = Boolean(reparent && next.parentID && firstLaunch
    && (next.status !== current.status || !isDeepStrictEqual(current.schedules, next.schedules)))
  if (!parentChanged && reparent && next.parentID && (linkChanged || calendarChanged)) {
    const parent = await getParent(next.parentID)
    const nextNodes = parent && planSameParentLinkNodes({
      current, next, parent, updatedAt, linkChanged, calendarChanged, result,
      buildParentNode: reparent.buildParentNode,
    })
    if (parent && nextNodes) await updateParent(parent, nextNodes)
  }
  if (parentChanged && reparent) {
    const previous = oldParent?.nodes.find(n => n.kind === "mission" && n.childMissionID === next.id)
    if (oldParent && previous) await updateParent(oldParent, unlinkChild(oldParent, next.id, updatedAt, result?.status))
    const newParent = ancestors[0]
    if (newParent) {
      const nextNodes = planReparentNewParentNodes({
        next, newParent, previous, updatedAt, firstLaunch, result,
        buildParentNode: reparent.buildParentNode,
      })
      if (hasBlockedByCycle(nextNodes)) {
        throw new MissionStoreError("cycle", `Task dependency graph contains a cycle in ${newParent.id}`)
      }
      await updateParent(newParent, nextNodes)
    }
  }
}
