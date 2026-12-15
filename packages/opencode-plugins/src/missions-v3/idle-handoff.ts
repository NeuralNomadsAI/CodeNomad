import { activeRun, type MissionDocV3 } from "./schema"

// The lifecycle lock serializes Locations, but a successful native enqueue
// can outlive both storage attempts and the Location that sent it.
export type DeliveryOwner = Pick<MissionDocV3, "sessionID" | "adoptedMarkerID" | "nativeParentSessionID" | "parentID"> & {
  inherited?: string | null
}

export function deliveryOwner(doc: MissionDocV3): DeliveryOwner {
  const { sessionID, adoptedMarkerID, nativeParentSessionID, parentID } = doc
  return { sessionID, adoptedMarkerID, nativeParentSessionID, parentID }
}

// The first move pins the old parent's session, or null for a root.
// Only accept the pin witnessed by the original admission.
export function sameDeliveryOwner(doc: MissionDocV3, owner: DeliveryOwner): boolean {
  if (doc.sessionID !== owner.sessionID || doc.adoptedMarkerID !== owner.adoptedMarkerID) return false
  if (owner.nativeParentSessionID !== undefined) return doc.nativeParentSessionID === owner.nativeParentSessionID
  if (doc.nativeParentSessionID === undefined) return doc.parentID === owner.parentID
  return doc.nativeParentSessionID === (owner.parentID === null ? null : owner.inherited)
}

export type IdleTarget = {
  missionID: string
  sessionID: string
  runID?: string
  turns: number
  since: number
  messageID?: string
  pausedWait?: number
  owner?: DeliveryOwner
}

export type IdlePrior = {
  observed: number
  at: number
  target?: IdleTarget
  reconcileBusyAt?: number
  opening?: { doc: MissionDocV3; wait?: number; owner?: DeliveryOwner }
}

export type IdleHandoff = {
  owned: boolean
  at: number
  observed: number
  target: IdleTarget
  reconcileBusyAt?: number
}

export type IdleCapture = {
  observed: number
  mission: MissionDocV3
  reader: object
  alive: () => boolean
}

function sameTurn(seen: MissionDocV3, base?: MissionDocV3): boolean {
  return !!base?.autonomy && seen.autonomy?.turns === base.autonomy.turns && seen.autonomy.since === base.autonomy.since
}

/** Accepts a reentrant idle capture only for the admitting running pass, its
 * delivery owner, and either the restored turn or a child's provisional `next` turn. */
export function matchesIdleCapture(
  seen: MissionDocV3, doc: MissionDocV3, next?: MissionDocV3, owner?: DeliveryOwner,
): boolean {
  const run = activeRun(seen)
  if (seen.id !== doc.id || seen.status !== "running" || run?.shell || seen.sessionID !== doc.sessionID
    || run?.id !== activeRun(doc)?.id) return false
  if (owner ? !sameDeliveryOwner(seen, owner) : seen.adoptedMarkerID !== doc.adoptedMarkerID) return false
  return sameTurn(seen, doc) || sameTurn(seen, next)
}

/** Verifies the restored Mission identity before replaying a captured idle
 * through `handleSessionIdle`. Strict `since` holds when `messageID` is absent;
 * an opening takeover permits only the same message crossing an acknowledged
 * pause or an already-confirmed opening (re-verified via matchesOpeningCompletion). */
export function matchesIdleTarget(mission: MissionDocV3 | undefined, target: IdleTarget): mission is MissionDocV3 {
  const last = mission?.runs.at(-1)
  const shell = last?.status === "running" && last.shell === true
  if (!mission || mission.id !== target.missionID || mission.sessionID !== target.sessionID
    || mission.status !== "running" || shell || activeRun(mission)?.id !== target.runID
    || !mission.autonomy || mission.autonomy.turns !== target.turns) return false
  if (mission.autonomy.phase === "finished" || mission.autonomy.phase === "interrupted" || mission.autonomy.phase === "budget") return false
  if (target.owner && !sameDeliveryOwner(mission, target.owner)) return false
  if (target.messageID === undefined) return mission.autonomy.since === target.since
  const saved = mission.pendingInstruction
  if (saved) {
    if (saved.messageID !== target.messageID) return false
    return mission.autonomy.since === target.since
      || (target.pausedWait !== undefined && mission.autonomy.backgroundAt === target.pausedWait
        && mission.acknowledgedOpeningID === target.messageID)
  }
  return mission.autonomy.since >= target.since
}

/** Captures reentrant idle signals during autonomous admission, bounded to one
 * entry per reader instance and ordered by observation sequence. */
export function createIdleCapture(
  doc: MissionDocV3, next: MissionDocV3 | undefined, floor: number,
  initiator: object | undefined, nextObserved: () => number, owner?: DeliveryOwner,
) {
  let latest: { owned: boolean; at: number; observed: number } | undefined
  let replayed = false
  const readers = new Map<object, { replay: (handoff?: IdleHandoff) => void; alive: () => boolean; observed: number }>()
  const read = {
    renewed: false,
    onIdle: (owned: boolean, at: number, replay: (handoff?: IdleHandoff) => void, capture?: IdleCapture): boolean | "stale" => {
      if (capture && !matchesIdleCapture(capture.mission, doc, next, owner)) return false
      const observed = capture?.observed ?? nextObserved()
      if (observed < floor) return "stale"
      if (!latest || observed >= latest.observed) latest = { owned, at, observed }
      const reader = capture?.reader ?? replay
      const prev = readers.get(reader)
      if (!prev || observed >= prev.observed) readers.set(reader, { replay, alive: capture?.alive ?? (() => true), observed })
      return true
    },
  }
  const replay = (restored: MissionDocV3, reconcileBusyAt?: number) => {
    const run = activeRun(restored)
    if (replayed || !latest || restored.status !== "running" || run?.shell || !restored.sessionID || !restored.autonomy) return false
    const target: IdleTarget = {
      missionID: restored.id, sessionID: restored.sessionID, runID: run?.id,
      turns: restored.autonomy.turns, since: restored.autonomy.since,
      owner: owner ?? deliveryOwner(restored),
    }
    let chosen: { replay: (handoff?: IdleHandoff) => void; observed: number; peer: boolean } | undefined
    for (const [reader, entry] of readers) {
      if (!entry.alive()) continue
      const peer = reconcileBusyAt !== undefined && initiator !== undefined && reader !== initiator
      if (!chosen || (peer && !chosen.peer) || (peer === chosen.peer && entry.observed >= chosen.observed)) {
        chosen = { replay: entry.replay, observed: entry.observed, peer }
      }
    }
    if (!chosen) return false
    replayed = true
    chosen.replay({ ...latest, target, reconcileBusyAt })
    return true
  }
  return { read, latest: () => latest, replay }
}
