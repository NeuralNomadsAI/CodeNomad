import assert from "node:assert/strict"
import { it } from "node:test"
import { hubSlot, hubSlotKey, type MissionHubSlot } from "./runtime-hub"

const CANONICAL_LEGACY_SYMBOLS: Record<MissionHubSlot, string> = {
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
}

it("runtime-hub pins every canonical legacy symbol for hot-upgrade compatibility across plugin copies", () => {
  const scope = globalThis as unknown as Record<symbol, unknown>
  for (const [slot, legacyName] of Object.entries(CANONICAL_LEGACY_SYMBOLS) as Array<[MissionHubSlot, string]>) {
    const legacySymbol = Symbol.for(legacyName)
    assert.equal(hubSlotKey(slot), legacySymbol)

    const previous = scope[legacySymbol]
    try {
      const sentinel = { legacy: slot }
      scope[legacySymbol] = sentinel
      assert.equal(hubSlot(slot, () => ({ fresh: slot })), sentinel)

      delete scope[legacySymbol]
      const created = { created: slot }
      assert.equal(hubSlot(slot, () => created), created)
      assert.equal(scope[legacySymbol], created)
    } finally {
      if (previous === undefined) delete scope[legacySymbol]
      else scope[legacySymbol] = previous
    }
  }
})
