import type { DeliveryOwner } from "./autonomy"
import { activeRun, type MissionDocV3 } from "./schema"

export type IdleTarget = {
  missionID: string
  sessionID: string
  runID?: string
  turns: number
  since: number
  messageID?: string
  pausedWait?: number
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

/** Accepts a reentrant idle capture only for the admitting pass and either the
 * restored turn or a child's provisional `next` turn. */
export function matchesIdleCapture(seen: MissionDocV3, doc: MissionDocV3, next?: MissionDocV3): boolean {
  return seen.id === doc.id && seen.sessionID === doc.sessionID
    && activeRun(seen)?.id === activeRun(doc)?.id
    && (sameTurn(seen, doc) || sameTurn(seen, next))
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
