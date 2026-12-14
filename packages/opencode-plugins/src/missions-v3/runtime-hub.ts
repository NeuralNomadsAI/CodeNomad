/**
 * Single process-wide transient registry shared across hot-reloaded Location
 * copies of the Missions v3 plugin. Every in-flight lock, reservation, receipt,
 * and observation map lives behind this one hub so cross-Location state has a
 * single, inspectable owner.
 */
const RUNTIME_HUB_KEY = Symbol.for("codenomad.missions.runtime-hub.v1")

export type MissionHubSlot =
  | "autonomy.deliveries"
  | "autonomy.pendingEvents"
  | "autonomy.pendingUsage"
  | "goal.queueID"
  | "registrations.batches"
  | "registrations.moves"
  | "helpers.openingAcknowledgements"
  | "helpers.dueCallers"
  | "locks.lifecycle"
  | "locks.cadences"
  | "store.projectLocks"
  | "store.reservations"
  | "store.wakePaths"
  | "store.openingPaths"
  | "store.openingDispatches"

export interface MissionRuntimeHub {
  readonly slots: Partial<Record<MissionHubSlot, unknown>>
}

const hubScope = globalThis as typeof globalThis & { [RUNTIME_HUB_KEY]?: MissionRuntimeHub }

export function getMissionRuntimeHub(): MissionRuntimeHub {
  return (hubScope[RUNTIME_HUB_KEY] ??= { slots: {} })
}

export function hubSlot<T>(slot: MissionHubSlot, create: () => T): T {
  const { slots } = getMissionRuntimeHub()
  if (!(slot in slots)) slots[slot] = create()
  return slots[slot] as T
}
