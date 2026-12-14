import assert from "node:assert/strict"
import { it } from "node:test"
import { hubSlot, hubSlotKey } from "./runtime-hub"

it("runtime-hub shares each slot across lookups and preserves hot-upgrade symbol compatibility", () => {
  const scope = globalThis as unknown as Record<symbol, unknown>
  const key = hubSlotKey("goal.queueID")
  const previous = scope[key]
  try {
    // Simulate a plugin copy already loaded in the same daemon before hot upgrade.
    scope[key] = "existing-daemon-queue-id"
    assert.equal(hubSlot("goal.queueID", () => "new-queue-id"), "existing-daemon-queue-id")

    // Fresh initialization populates the canonical symbol so older copies see the same object.
    delete scope[key]
    const created = hubSlot("goal.queueID", () => "fresh-queue-id")
    assert.equal(created, "fresh-queue-id")
    assert.equal(scope[key], "fresh-queue-id")
  } finally {
    if (previous === undefined) delete scope[key]
    else scope[key] = previous
  }

  const deliveriesA = hubSlot("autonomy.deliveries", () => new Map<string, unknown>())
  const deliveriesB = hubSlot("autonomy.deliveries", () => new Map<string, unknown>())
  assert.equal(deliveriesA, deliveriesB)
})
