import assert from "node:assert/strict"
import { until } from "../../packages/rune-app/fixtures/fixture-host.mjs"

export async function activePlugins(fixture, location, ids) {
  await until(async () => {
    const inventory = (await fixture.client.plugin.list({ location }, { signal: fixture.signal })).data
    return ids.every(id => inventory.some(entry => entry.id === id && entry.state.status === "active"))
  }, `native plugin readiness: ${ids.join(", ")}`, 60_000, fixture.signal)
}

