import assert from "node:assert/strict"
import { it } from "node:test"
import { getMissionRuntimeHub, hubSlot } from "./runtime-hub"

it("runtime-hub shares each slot across lookups and exposes a single global registry", () => {
  const hubA = getMissionRuntimeHub()
  const hubB = getMissionRuntimeHub()
  assert.equal(hubA, hubB)

  const deliveriesA = hubSlot("autonomy.deliveries", () => new Map<string, unknown>())
  const deliveriesB = hubSlot("autonomy.deliveries", () => new Map<string, unknown>())
  assert.equal(deliveriesA, deliveriesB)

  const locks = hubSlot("store.projectLocks", () => new Map<string, Promise<void>>())
  assert.notEqual(deliveriesA as unknown, locks as unknown)
})
