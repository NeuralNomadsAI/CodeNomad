import { isDeepStrictEqual } from "node:util"
import { activeRun, deliveryOwner, renewedBackgroundAt, sameDeliveryOwner, type DeliveryOwner } from "./autonomy"
import { hubSlot } from "./runtime-hub"
import { openingReads, type OpeningIdle, type OpeningRead } from "./runtime-locks"
import { type MissionDocV3 } from "./schema"
import { MissionStoreError, openingDispatches, type MissionStoreV3 } from "./store"

export type OpeningBackground = { busyAt: number; at?: number; since?: number; turns?: number }

// Positive proof can outlive the Location while storage is unavailable.
export type OpeningAck = DeliveryOwner & Pick<MissionDocV3, "pendingInstruction" | "revision"> & {
  at?: number; created?: number; idle?: OpeningIdle; waitSince?: number; background?: OpeningBackground
}

export const openingAcknowledgements = hubSlot("helpers.openingAcknowledgements", () => new Map<string, OpeningAck>())

export function preserveInherited(owner: DeliveryOwner, inherited: string | null | undefined) {
  if (owner.nativeParentSessionID === undefined && inherited !== undefined) owner.inherited = inherited
}

export function isLiveOpeningDoc(doc: MissionDocV3): boolean {
  const saved = doc.pendingInstruction
  return !!saved && (doc.status === "running" || doc.status === "paused")
    && doc.sessionID === saved.sessionID && activeRun(doc)?.id === saved.runID
}

export function sameOpeningAck(doc: MissionDocV3, ack: OpeningAck) {
  return isLiveOpeningDoc(doc) && sameDeliveryOwner(doc, ack)
    && isDeepStrictEqual(ack.pendingInstruction, doc.pendingInstruction)
}

export function readOpeningAck(projectToken: string, doc: MissionDocV3) {
  const ack = openingAcknowledgements.get(`${projectToken}:${doc.id}`)
  return ack && sameOpeningAck(doc, ack) ? ack : undefined
}

export function clearOpeningAckBackground(projectToken: string, doc: MissionDocV3) {
  const ack = readOpeningAck(projectToken, doc)
  if (ack) ack.background = undefined
}

export function clearLiveBackground(projectToken: string, doc: MissionDocV3) {
  if (doc.pendingInstruction) {
    const live = openingDispatches.get(doc.pendingInstruction.messageID)
    if (live) live.background = undefined
  }
  clearOpeningAckBackground(projectToken, doc)
}

export function classifyOpeningOwner(
  before: MissionDocV3,
  current: MissionDocV3,
  owner?: DeliveryOwner,
): "same" | "paused" | "invalid" {
  const sameOwner = !owner || sameDeliveryOwner(current, owner)
  const sameMsg = sameOwner && current.sessionID === before.sessionID
    && activeRun(current)?.id === activeRun(before)?.id
    && current.autonomy?.turns === before.autonomy?.turns
    && isDeepStrictEqual(current.pendingInstruction, before.pendingInstruction)
  if (!sameMsg || (current.status !== "running" && current.status !== "paused")) return "invalid"
  if (current.status !== "running" || current.autonomy?.since !== before.autonomy?.since) return "paused"
  return "same"
}

export type OpeningAuthority = "deleted" | "unavailable" | "same" | "paused" | "confirmed" | "invalid"

/** Authoritative decision for an observed opening snapshot against a fresh store read. */
export function classifyOpeningAuthority(
  before: MissionDocV3,
  current: MissionDocV3 | undefined | "unavailable",
  options?: { owner?: DeliveryOwner; sameCoordinator?: (a: MissionDocV3, b: MissionDocV3) => boolean },
): OpeningAuthority {
  if (current === undefined) return "deleted"
  if (current === "unavailable") return "unavailable"
  const owner = options?.owner
  const state = classifyOpeningOwner(before, current, owner)
  if (state !== "invalid") {
    if (!owner && options?.sameCoordinator && !options.sameCoordinator(before, current)) return "invalid"
    return state
  }
  const saved = before.pendingInstruction
  const sameOwner = owner ? sameDeliveryOwner(current, owner) : (options?.sameCoordinator?.(before, current) ?? current.sessionID === before.sessionID)
  if (saved && !current.pendingInstruction && current.status === "running"
    && sameOwner && current.sessionID === saved.sessionID
    && activeRun(current)?.id === saved.runID
    && current.autonomy?.turns === before.autonomy?.turns) {
    return "confirmed"
  }
  return "invalid"
}

/** Installs a newer idle onto `read.idle`, keeping `adopt`/`discard` balanced so
 * a displaced idle never leaks an unresolved entry in `idleOrders`. */
export function adoptOpeningIdle(read: OpeningRead, candidate: OpeningIdle, mode: "gte" | "gt" = "gte"): boolean {
  const prev = read.idle
  if (prev && (mode === "gt" ? candidate.observed <= prev.observed : candidate.observed < prev.observed)) return false
  candidate.adopt()
  read.idle = candidate
  if (prev !== candidate) prev?.discard(false)
  return true
}

function mergeOpeningIdle(prev: OpeningIdle | undefined, next: OpeningIdle | undefined): OpeningIdle | undefined {
  if (!prev || !next) return next ?? prev
  if (next.observed > prev.observed) return next
  if (next.observed < prev.observed) return prev
  if (next !== prev) {
    next.pausedWait ??= prev.pausedWait
    if (typeof prev.start === "number" && typeof next.start !== "number") next.start = prev.start
    else next.start ??= prev.start
    next.owner ??= prev.owner
  }
  return next
}

export function writeOpeningAck(
  projectToken: string,
  doc: MissionDocV3,
  options: {
    at?: number; created?: number; idle?: OpeningIdle; owner?: DeliveryOwner
    waitSince?: number; setWaitSince?: boolean; background?: OpeningBackground | null
  },
) {
  const { pendingInstruction, revision } = doc
  if (!pendingInstruction || !isLiveOpeningDoc(doc)) return
  const key = `${projectToken}:${doc.id}`
  const existing = openingAcknowledgements.get(key)
  const same = !!existing && sameOpeningAck(doc, existing)
  if (existing && !same && existing.revision > revision) return
  const previous = same ? existing : undefined
  const owner = options.owner ?? deliveryOwner(doc)
  const inherited = owner.nativeParentSessionID === undefined
    ? owner.inherited ?? (previous && previous.nativeParentSessionID === undefined && previous.parentID === owner.parentID
      ? previous.inherited : undefined)
    : undefined
  const nextIdle = mergeOpeningIdle(previous?.idle, options.idle)
  const nextBackground = options.background === null ? undefined : options.background ?? previous?.background
  openingAcknowledgements.set(key, {
    pendingInstruction,
    revision: same ? Math.max(existing.revision, revision) : revision,
    ...owner,
    inherited,
    at: options.at ?? previous?.at,
    created: options.created ?? previous?.created,
    idle: nextIdle,
    waitSince: options.setWaitSince ? options.waitSince : previous?.waitSince,
    background: nextBackground,
  })
}

export function validAckBackground(
  doc: MissionDocV3,
  ack: OpeningAck | undefined,
  openingStart: (doc: MissionDocV3, busyAt?: number, created?: number) => number,
  interrupted: boolean,
): { busyAt: number; at?: number } | undefined {
  const bg = ack?.background
  if (!bg || !doc.autonomy || doc.status !== "running" || interrupted || ack.created === undefined) return
  if (bg.since !== doc.autonomy.since || bg.turns !== doc.autonomy.turns) return
  if (bg.busyAt < openingStart(doc, undefined, ack.created)) return
  return { busyAt: bg.busyAt, at: bg.at }
}

export function retainedBackground(
  doc: MissionDocV3,
  work: { busyAt: number; at?: number } | undefined,
  created: number | undefined,
  openingStart: (doc: MissionDocV3, busyAt?: number, created?: number) => number,
  interrupted: boolean,
): OpeningBackground | null {
  if (!work || !doc.autonomy || doc.status !== "running" || interrupted || created === undefined) return null
  if (work.busyAt < openingStart(doc, undefined, created)) return null
  return { busyAt: work.busyAt, at: work.at, since: doc.autonomy.since, turns: doc.autonomy.turns }
}

export function retainOpeningProof(input: {
  projectToken: string
  doc: MissionDocV3
  saved: NonNullable<MissionDocV3["pendingInstruction"]>
  read?: OpeningRead
  initialAck?: OpeningAck
  poppedIdle?: OpeningIdle
  owner: DeliveryOwner
  interrupted: boolean
  openingStart: (doc: MissionDocV3, busyAt?: number, created?: number) => number
}) {
  const { projectToken, doc, saved, read, initialAck, poppedIdle, owner, interrupted, openingStart } = input
  const hadRetain = Boolean(read?.retainIdle)
  if (read) read.retainIdle = undefined
  if (!doc.autonomy) return
  const dispatch = openingDispatches.get(saved.messageID)
  const storedAck = openingAcknowledgements.get(`${projectToken}:${doc.id}`)
  const currentAck = readOpeningAck(projectToken, doc)
    ?? (initialAck && storedAck && isDeepStrictEqual(storedAck.pendingInstruction, saved) ? initialAck : undefined)
  if (!dispatch?.confirmed && !read?.proof && !currentAck) return
  const at = dispatch?.at ?? currentAck?.at
  const created = dispatch?.created ?? read?.proof?.created ?? currentAck?.created
  const dispatchAt = at !== undefined && created !== undefined && created < at ? undefined : at
  const liveWork = dispatch ? dispatch.background : validAckBackground(doc, currentAck, openingStart, interrupted)
  const background = retainedBackground(doc, liveWork, created, openingStart, interrupted)
  writeOpeningAck(projectToken, doc, {
    at: dispatchAt,
    created,
    owner,
    waitSince: read?.waitSince,
    setWaitSince: Boolean(read && (read.waitSince !== undefined || read.recorded)),
    background,
  })
  if (read?.idle && (poppedIdle || hadRetain)) {
    read.retainIdle = idle => {
      if (readOpeningAck(projectToken, doc)) writeOpeningAck(projectToken, doc, { at: dispatchAt, created, idle, owner })
    }
  }
}

export function purgeOpeningReads(projectToken: string, missionID: string, keep?: (key: string, read: OpeningRead) => boolean) {
  const prefix = `${JSON.stringify([projectToken, missionID]).slice(0, -1)},`
  for (const [key, read] of openingReads) {
    if (!key.startsWith(prefix) || keep?.(key, read)) continue
    openingReads.delete(key)
    const { idle, unproved, drained } = read
    read.idle = read.unproved = read.retainIdle = read.drained = undefined
    read.proof = undefined
    idle?.discard(false)
    unproved?.discard(false)
    drained?.()
  }
}

export async function clearInvalidatedOpeningAck(input: {
  projectToken: string
  doc: MissionDocV3
  owner: DeliveryOwner
  store: MissionStoreV3
  purgeOpening: (doc: MissionDocV3) => void
  releaseOpening: (doc: MissionDocV3) => void
}) {
  if (!readOpeningAck(input.projectToken, input.doc)) return
  const existing = await input.store.get(input.doc.id).catch(() => "unavailable" as const)
  if (existing === undefined) input.purgeOpening(input.doc)
  else if (existing !== "unavailable" && classifyOpeningOwner(input.doc, existing, input.owner) === "invalid") {
    input.releaseOpening(existing)
  }
}

export async function retainLiveOpeningProof(input: Parameters<typeof retainOpeningProof>[0] & {
  store: MissionStoreV3
  purgeOpening: (doc: MissionDocV3) => void
  releaseOpening: (doc: MissionDocV3) => void
}) {
  const { projectToken, doc, saved, read, initialAck, owner, store, purgeOpening, releaseOpening } = input
  if (!doc.autonomy) { if (read) read.retainIdle = undefined; return }
  const dispatch = openingDispatches.get(saved.messageID)
  if (dispatch?.confirmed || read?.proof || readOpeningAck(projectToken, doc) || initialAck) {
    const existing = await store.get(doc.id).catch(() => "unavailable" as const)
    const decision = classifyOpeningAuthority(doc, existing, { owner })
    if (decision === "deleted") {
      purgeOpening(doc)
      if (read) read.retainIdle = undefined
      return
    }
    if (decision === "confirmed" || decision === "invalid") {
      releaseOpening(existing as MissionDocV3)
      if (read) read.retainIdle = undefined
      return
    }
    if (decision === "unavailable" && initialAck) {
      const stored = openingAcknowledgements.get(`${projectToken}:${doc.id}`)
      if (!stored || !isDeepStrictEqual(stored.pendingInstruction, saved)) {
        if (read) read.retainIdle = undefined
        return
      }
    }
  }
  retainOpeningProof(input)
}

export function applyConfirmOpening(input: {
  doc: MissionDocV3
  cur: MissionDocV3
  saved: NonNullable<MissionDocV3["pendingInstruction"]>
  hold: boolean
  since: number
  dispatchAt?: number
  created?: number
  waitSince?: number
  sameCoordinator: (before: MissionDocV3, after: MissionDocV3) => boolean
  sameOpeningTurn: (before: MissionDocV3, current: MissionDocV3) => boolean
  openingStart: (doc: MissionDocV3, busyAt?: number, created?: number) => number
  interrupted: (doc: MissionDocV3) => boolean
  onVerify: (cur: MissionDocV3) => void
}): MissionDocV3 {
  const { doc, cur, saved, hold, since, dispatchAt, created, waitSince } = input
  if (!doc.autonomy) {
    if ((cur.status !== "running" && cur.status !== "paused") || !isDeepStrictEqual(cur.pendingInstruction, saved)
      || !input.sameCoordinator(doc, cur) || activeRun(cur)?.id !== saved.runID) return cur
    return { ...cur, pendingInstruction: undefined }
  }
  if (!input.sameOpeningTurn(doc, cur)) return cur
  // Publish the new execution boundary with the queue receipt so a peer
  // cannot mistake the old daemon's inactivity for this prompt's end.
  const autonomy = cur.autonomy
  if (!autonomy) return cur
  // A concurrent hook may have persisted backgroundAt without a native
  // busyAt after our initial read. Abort cleanly so the caller verifies it.
  if (created !== undefined && waitSince === undefined && autonomy.backgroundAt !== undefined) {
    input.onVerify(cur)
    throw new Error("verify opening background")
  }
  const held = hold || input.interrupted(cur)
  const openingSince = held || created !== undefined ? input.openingStart(cur, undefined, created) : dispatchAt ?? autonomy.openingSince
  const confirmed = { ...autonomy, openingSince }
  const dispatch = openingDispatches.get(saved.messageID)
  // The old wait can share the millisecond of a successful requeue.
  // Only a hook verified against this send can renew that wait.
  if (openingSince !== undefined && autonomy.backgroundAt !== undefined) {
    const inherited = dispatchAt === autonomy.backgroundAt && dispatch?.monotonicAt !== undefined && !dispatch.idle
    if (inherited || (waitSince ?? autonomy.backgroundAt) < openingSince) confirmed.backgroundAt = undefined
  }
  // The acknowledgement survives Location unload. A reserved user
  // interrupt still owns the pause, even while its FIFO handler waits.
  if (held) {
    return { ...cur, acknowledgedOpeningID: saved.messageID, autonomy: confirmed }
  }
  const work = dispatch?.background
  confirmed.since = since
  if (work && created !== undefined && openingSince !== undefined && work.busyAt >= openingSince) {
    confirmed.backgroundAt = work.at === undefined ? undefined : renewedBackgroundAt(autonomy, work.at)
  }
  return { ...cur, pendingInstruction: undefined, autonomy: confirmed }
}

export async function confirmOpeningInstruction(input: {
  store: MissionStoreV3
  doc: MissionDocV3
  saved: NonNullable<MissionDocV3["pendingInstruction"]>
  emit: (doc: MissionDocV3) => void
  hold: boolean
  dispatchAt?: number
  created?: number
  waitSince?: number
  owner?: DeliveryOwner
  aborted?: boolean
  sameCoordinator: (before: MissionDocV3, after: MissionDocV3) => boolean
  sameOpeningTurn: (before: MissionDocV3, current: MissionDocV3) => boolean
  openingStart: (doc: MissionDocV3, busyAt?: number, created?: number) => number
  interrupted: (doc: MissionDocV3) => boolean
  purgeOpening: (doc: MissionDocV3) => void
}) {
  const { store, doc, saved, emit, hold, dispatchAt, created, waitSince, owner } = input
  if (!doc.autonomy && input.aborted) return
  // Resume acknowledges earlier outcomes, even while the original
  // dispatch is still shared. Its execution can predate that Resume.
  const since = Math.max(doc.autonomy?.since ?? 0, dispatchAt ?? 0)
  let verify: MissionDocV3 | undefined
  let beforeRev: number | undefined
  const updated = await store.confirmOpening(doc.id, cur => {
    beforeRev = cur.revision
    return applyConfirmOpening({
      doc, cur, saved, hold, since, dispatchAt, created, waitSince,
      sameCoordinator: input.sameCoordinator,
      sameOpeningTurn: input.sameOpeningTurn,
      openingStart: input.openingStart,
      interrupted: input.interrupted,
      onVerify: c => { verify = c },
    })
  }, input.interrupted).catch(error => {
    if (verify) return { verify } as const
    if (!doc.autonomy) throw error
    if (error instanceof MissionStoreError && error.code === "not-found") {
      input.purgeOpening(doc)
      return undefined
    }
    return "unavailable" as const
  })
  if (!updated || updated === "unavailable" || "verify" in updated) return updated
  if (beforeRev === undefined || updated.revision !== beforeRev) emit(updated)
  // The execution can finish before either context recognition or the
  // queue acknowledgement. Recheck only the execution we just confirmed.
  if (doc.autonomy && updated.status === "running" && !updated.pendingInstruction
    && updated.sessionID === saved.sessionID && activeRun(updated)?.id === saved.runID
    && updated.autonomy?.since === since && updated.autonomy.turns === doc.autonomy.turns
    && (updated.autonomy.phase === "working" || updated.autonomy.phase === "children")) {
    return updated
  }
  if (doc.autonomy && (owner ? sameDeliveryOwner(updated, owner) : input.sameCoordinator(doc, updated))) {
    const state = classifyOpeningOwner(doc, updated, owner)
    if (state === "paused") clearLiveBackground(store.projectToken, doc)
    if (state !== "invalid") return "held" as const
  }
}
