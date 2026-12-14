import type { MissionDocV3, MissionScheduleV3 } from "./schema"

export type Registration = Pick<MissionScheduleV3, "automationID" | "oneShotDueAt">
export interface RegistrationBatch {
  key: string
  creations: Map<MissionScheduleV3, Promise<Registration>>
  transfer?: { moved: MissionDocV3; cleanup: Promise<Registration>[] }
}

// Native calls run outside the store lock. A move takes over any receipts
// still in flight across plugin copies before registering in the new session.
const batchesKey = Symbol.for("codenomad.missions.registration-batches.v2")
const scope = globalThis as typeof globalThis & { [batchesKey]?: Set<RegistrationBatch> }
const batches = scope[batchesKey] ??= new Set<RegistrationBatch>()
const key = (token: string, doc: MissionDocV3) => JSON.stringify([token, doc.id, doc.sessionID])

// A native delete can itself await the batch's return. Mark the withdrawals
// without waiting for the move or taking over its other pending creations.
const movesKey = Symbol.for("codenomad.missions.registration-moves.v1")
export type Withdrawals = Map<string, { schedule: MissionScheduleV3; automationID: string; fallback?: number }>
const moveScope = globalThis as typeof globalThis & { [movesKey]?: Map<string, Withdrawals> }
const moves = moveScope[movesKey] ??= new Map<string, Withdrawals>()

export function movingCalendar(token: string, doc: MissionDocV3): boolean {
  return !!moves.get(key(token, doc))?.size
}

export function withdrawing(batch: RegistrationBatch, id: string) {
  return moves.get(batch.key)?.get(id)
}

export async function withRegistrationMove(
  token: string, doc: MissionDocV3, run: (withdrawals: Withdrawals) => Promise<MissionDocV3>,
) {
  const owner = key(token, doc)
  if (moves.has(owner)) throw new Error("Mission coordinator move in progress")
  const withdrawals: Withdrawals = new Map()
  moves.set(owner, withdrawals)
  try { return await run(withdrawals) }
  finally { moves.delete(owner) }
}

export async function withRegistrationBatch(
  token: string, doc: MissionDocV3,
  run: (batch: RegistrationBatch) => Promise<MissionDocV3>,
) {
  const batch: RegistrationBatch = { key: key(token, doc), creations: new Map() }
  batches.add(batch)
  try { return await run(batch) }
  finally {
    batches.delete(batch)
    if (batch.transfer) await Promise.all(batch.transfer.cleanup)
  }
}

export async function takeRegistrationDeadlines(
  token: string, previous: MissionDocV3, moved: MissionDocV3,
  retire: (schedule: MissionScheduleV3, receipt: Registration) => Promise<Registration>,
  needsDeadline: (schedule: MissionScheduleV3) => boolean,
) {
  const owner = key(token, previous)
  const pending = []
  for (const batch of batches) {
    if (batch.key !== owner || batch.transfer) continue
    const cleanup: Promise<Registration>[] = []
    batch.transfer = { moved, cleanup }
    for (const [schedule, creation] of batch.creations) {
      // Share recovery and cleanup. Only the missing deadlines can hold up the move.
      const result = creation.then(receipt => retire(schedule, receipt))
      cleanup.push(result)
      if (schedule.trigger.type === "at" && needsDeadline(schedule)) pending.push([schedule.id, result] as const)
    }
  }
  const deadlines = new Map<string, number>()
  for (const [id, creation] of pending) {
    const receipt = await creation
    if (receipt.oneShotDueAt === undefined) continue
    deadlines.set(id, Math.min(deadlines.get(id) ?? Infinity, receipt.oneShotDueAt))
  }
  return deadlines
}
