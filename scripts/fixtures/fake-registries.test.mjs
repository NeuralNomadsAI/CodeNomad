import assert from "node:assert/strict"
import { test } from "node:test"
import { fixtureFetch } from "../native-fixture-http.mjs"
import { createOfferRegistry, OFFER_LEASE_MS, startFakeHost } from "./fake-integration/index.mjs"
import { startFakeNpmRegistry } from "./fake-npm-registry.mjs"

for (const operation of ["detach", "withdraw"]) {
  test(`${operation} observes lease expiry without an intervening hosts read`, async t => {
    const host = await startFakeHost()
    t.after(() => host.close())
    let time = 0
    const registry = createOfferRegistry({ now: () => time })
    const input = host.advertiseInput()
    const { offer_key, token } = input
    await registry.advertise(input)
    const [offer] = registry.hosts().offers
    assert.equal(registry.attach(offer.offerID, "ses_a").outcome, "attached")
    const changes = []
    registry.onChange(change => changes.push(change))
    time = OFFER_LEASE_MS
    const result = operation === "detach" ? registry.detach("ses_a") : registry.withdraw({ offer_key, token })
    assert.equal(result.outcome, "none")
    assert.deepEqual(changes, ["hosts", "status"])
  })
}

test("republishing an older version moves latest and replaces its tarball", async t => {
  const registry = await startFakeNpmRegistry()
  t.after(() => registry.close())
  registry.publish("fixture", "1.0.0", Buffer.from("first"))
  registry.publish("fixture", "2.0.0", Buffer.from("second"))
  registry.publish("fixture", "1.0.0", Buffer.from("replacement"))
  const get = url => fixtureFetch(url, { signal: AbortSignal.timeout(5_000) })
  const metadata = await (await get(`${registry.url}/fixture`)).json()
  assert.equal(metadata["dist-tags"].latest, "1.0.0")
  assert.equal(metadata.versions["2.0.0"].version, "2.0.0")
  assert.equal(await (await get(metadata.versions["1.0.0"].dist.tarball)).text(), "replacement")
})
