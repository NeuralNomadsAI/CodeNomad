import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test, type TestContext } from "node:test"
import {
  followPresence, hasPresence, observeAgentsRequest, observeAutomationRequest, observeMemoryRequest,
} from "./desktop-plugin-presence"

async function fixture(t: TestContext) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "cn-presence-recovery-"))
  t.after(() => fs.rm(root, { force: true, recursive: true }))
  const lease = path.join(root, `${randomUUID()}.lease`)
  const opencode = { "agents/sample.md": "---\ndescription: Sample\n---\nSample agent" }
  await fs.writeFile(lease, JSON.stringify({ version: 1, memory: true, automation: true, opencode }))
  return { root, lease, opencode }
}

test("presence and feature requests accept at most one second of future skew and expire at 15 seconds", async t => {
  const { root, lease, opencode } = await fixture(t)
  const now = Math.floor(Date.now() / 1_000) * 1_000
  t.mock.method(Date, "now", () => now)
  const read = async (skew: number) => {
    const time = new Date(Date.now() + skew)
    await fs.utimes(lease, time, time)
    const memory = observeMemoryRequest(root)
    const automation = observeAutomationRequest(root)
    const agents = observeAgentsRequest(root)
    try {
      return await Promise.all([hasPresence(root), memory.read(), automation.read(), agents.read()])
    } finally {
      memory.release()
      automation.release()
      agents.release()
    }
  }
  assert.deepEqual(await read(1_000), [true, true, true, opencode])
  assert.deepEqual(await read(1_001), [false, false, false, {}])
  assert.deepEqual(await read(-15_000), [false, false, false, {}])
})

test("a backend that leaves during registration gets no orphan ready marker", async t => {
  const { root, lease } = await fixture(t)
  const remaining = path.join(root, `${randomUUID()}.lease`)
  await fs.writeFile(remaining, "")
  const stop = await followPresence(root, async () => {
    await fs.unlink(lease)
    return () => {}
  })
  await stop()
  assert.deepEqual((await fs.readdir(root)).sort(), [path.basename(remaining), `${path.basename(remaining)}.ready`])
})
