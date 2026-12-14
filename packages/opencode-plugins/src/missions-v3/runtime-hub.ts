/**
 * Single process-wide transient registry shared across hot-reloaded Location
 * copies of the Missions v3 plugin. Every in-flight lock, reservation, receipt,
 * and observation map is declared here and backed by its canonical global
 * symbol so live hot upgrades share state seamlessly with older plugin copies
 * already loaded in the same OpenCode daemon.
 */
const SLOT_KEYS = {
  "autonomy.deliveries": "codenomad.missions.continuation-receipts.v1",
  "autonomy.pendingEvents": "codenomad.missions.pending-execution-events.v1",
  "autonomy.pendingUsage": "codenomad.missions.pending-usage.v1",
  "goal.queueID": "codenomad.missions.queue-id.v1",
  "registrations.batches": "codenomad.missions.registration-batches.v2",
  "registrations.moves": "codenomad.missions.registration-moves.v1",
  "helpers.openingAcknowledgements": "codenomad.missions.opening-acknowledgements.v1",
  "helpers.dueCallers": "codenomad.missions.due-callers.v1",
  "locks.lifecycle": "codenomad.missions.lifecycle.v2",
  "locks.cadences": "codenomad.missions.cadence.v1",
  "store.projectLocks": "codenomad.missions.project-locks.v1",
  "store.reservations": "codenomad.missions.reservations.v1",
  "store.wakePaths": "codenomad.missions.wake-paths.v1",
  "store.openingPaths": "codenomad.missions.opening-paths.v1",
  "store.openingDispatches": "codenomad.missions.opening-dispatches.v2",
} as const

export type MissionHubSlot = keyof typeof SLOT_KEYS

type GlobalRecord = Record<symbol, unknown>

export function hubSlotKey(slot: MissionHubSlot): symbol {
  return Symbol.for(SLOT_KEYS[slot])
}

export function hubSlot<T>(slot: MissionHubSlot, create: () => T): T {
  const scope = globalThis as unknown as GlobalRecord
  const key = hubSlotKey(slot)
  if (scope[key] === undefined) scope[key] = create()
  return scope[key] as T
}
