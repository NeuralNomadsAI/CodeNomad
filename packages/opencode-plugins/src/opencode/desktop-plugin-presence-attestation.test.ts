import assert from "node:assert/strict"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { pathToFileURL } from "node:url"
import {
  bundleSha256FromModuleUrl,
  followPresence,
  PRESENCE_READY_SUFFIX,
} from "./desktop-plugin-presence"

const SHA_A = "a".repeat(64)
const SHA_B = "b".repeat(64)

test("bundleSha256FromModuleUrl extracts lowercase 64-hex digest from content-addressed bundles", () => {
  const file = path.join(os.tmpdir(), ".codenomad", "ns", "codenomad", `${SHA_A}.mjs`)
  assert.equal(bundleSha256FromModuleUrl(pathToFileURL(file).href), SHA_A)
  assert.equal(bundleSha256FromModuleUrl(file), SHA_A)
  assert.equal(bundleSha256FromModuleUrl(pathToFileURL(path.join(os.tmpdir(), "plugin.ts")).href), undefined)
  assert.equal(bundleSha256FromModuleUrl(pathToFileURL(path.join(os.tmpdir(), `${"A".repeat(64)}.mjs`)).href), undefined)
})

test("followPresence attests bundle sha256 and updates .ready across hot-reload transitions", async t => {
  const directory = await fs.mkdtemp(path.join(os.tmpdir(), "codenomad-presence-attest-"))
  const stops: Array<() => Promise<void>> = []
  t.after(async () => {
    await Promise.allSettled(stops.map(stop => stop()))
    await fs.rm(directory, { recursive: true, force: true })
  })

  const lease = path.join(directory, "11111111-1111-1111-1111-111111111111.lease")
  await fs.writeFile(lease, "")

  const stopA = await followPresence(directory, async () => () => {}, error => { throw error }, undefined, undefined, undefined, SHA_A)
  stops.push(stopA)
  await stopA.reconcile()

  // Wait briefly for the async marker write to complete.
  for (let i = 0; i < 40; i++) {
    const text = await fs.readFile(`${lease}${PRESENCE_READY_SUFFIX}`, "utf8").catch(() => undefined)
    if (text) break
    await new Promise(resolve => setTimeout(resolve, 25))
  }
  assert.deepEqual(JSON.parse(await fs.readFile(`${lease}${PRESENCE_READY_SUFFIX}`, "utf8")), {
    version: 1,
    sha256: SHA_A,
  })

  // Mid-reload: bundle B joins while bundle A is still active -> marker stays at SHA_A.
  const stopB = await followPresence(directory, async () => () => {}, error => { throw error }, undefined, undefined, undefined, SHA_B)
  stops.push(stopB)
  await stopB.reconcile()
  assert.deepEqual(JSON.parse(await fs.readFile(`${lease}${PRESENCE_READY_SUFFIX}`, "utf8")), {
    version: 1,
    sha256: SHA_A,
  })

  // Bundle A unloads -> bundle B reconciles and overwrites .ready with SHA_B on the same lease.
  await stopA()
  await stopB.reconcile()
  for (let i = 0; i < 40; i++) {
    const text = await fs.readFile(`${lease}${PRESENCE_READY_SUFFIX}`, "utf8").catch(() => "")
    if (text.includes(SHA_B)) break
    await new Promise(resolve => setTimeout(resolve, 25))
  }
  assert.deepEqual(JSON.parse(await fs.readFile(`${lease}${PRESENCE_READY_SUFFIX}`, "utf8")), {
    version: 1,
    sha256: SHA_B,
  })
})
