import assert from "node:assert/strict"
import { mkdtemp, readdir, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test } from "node:test"
import { prepareRustFixtureLaunch } from "./native-fixture-environment.mjs"
import { fixtureEndpoint } from "./native-fixture-proof.mjs"

test("positional launch leaves an existing unmarked directory untouched", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "cn-unmarked-"))
  const endpoint = fixtureEndpoint((_req, res) => res.end())
  try {
    await new Promise(resolve => endpoint.listen(0, "127.0.0.1", resolve))
    const env = { CNRS_FIXTURE_URL: `http://127.0.0.1:${endpoint.address().port}/` }
    assert.throws(() => prepareRustFixtureLaunch(
      [root, path.join(root, "identity.json"), "0", "fixture"], env,
    ), /requires a previously allocated private root/)
    assert.deepEqual(await readdir(root), [])
  } finally {
    await new Promise(resolve => endpoint.close(resolve))
    await rm(root, { recursive: true, force: true })
  }
})
