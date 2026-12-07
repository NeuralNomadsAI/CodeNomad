import assert from "node:assert/strict"
import { open } from "node:fs/promises"
import path from "node:path"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import {
  installCliEnvironment, installation, minimumVersion, publishOpenCode, recommended,
  runInstaller, version, windows, withPublishedRegistry,
} from "./fixtures/opencode-installation.mjs"

const previous = await minimumVersion()
assert.notEqual(previous, recommended, "Select a published release newer than the minimum.")
await withPublishedRegistry(async registry => {
  await publishOpenCode(registry, previous)
  await publishOpenCode(registry, recommended)
  let env
  await withCodenomadRs({
    cli: path.relative(".", installation(".").binary), registry: registry.url, service: true,
    async prepare({ root }) {
      env = await installCliEnvironment(root, registry)
      const { installed } = await runInstaller(root, env, ["install", previous])
      assert.equal(installed.version, previous)
      return {}
    },
  }, async ({ root, client, fetch }) => {
    const { binary } = installation(root)
    const initial = await client.server.info()
    assert.equal(initial.version, previous)
    assert.ok(initial.pid > 0)
    if (windows) {
      await assert.rejects(async () => {
        const handle = await open(binary, "r+")
        await handle.close()
      }, { code: /^(EACCES|EBUSY|EPERM)$/ }, "the running OpenCode image is write-locked")
    }

    const post = (route, body) => fetch(route, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify(body), signal: AbortSignal.timeout(120_000),
    })
    const updated = await post("/api/opencode/update", {})
    assert.deepEqual({ status: updated.status, body: await updated.json() },
      { status: 200, body: { success: true, version: recommended } })
    assert.equal(await version(binary, root, env), recommended)
    const report = await runInstaller(root, env, ["status"])
    assert.equal(report.installed.previous, previous)
    const running = await client.server.info()
    assert.equal(running.pid, initial.pid)
    assert.equal(running.version, previous)

    const restarted = await post("/api/opencode/service", { restart: true })
    const body = await restarted.json()
    assert.equal(restarted.status, 200, `Package swap kept the original daemon; explicit restart: ${JSON.stringify(body)}`)
    assert.equal(body.daemonVersion, recommended)
    assert.notEqual((await client.server.info()).pid, initial.pid)
  })
})

console.log(`PASS live package upgrade from ${previous} to ${recommended}, followed by explicit restart`)
