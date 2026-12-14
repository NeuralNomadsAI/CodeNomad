import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { performance } from "node:perf_hooks"
import { test } from "node:test"
import { followPresence, PRESENCE_INTERVAL_MS } from "./desktop-plugin-presence"
import { ownReadiness } from "./desktop-plugin-readiness"

test("a backend cannot accept a disposed proof when both scope and ACK removal were busy", async t => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "cn-presence-proof-"))
  const lease = path.join(root, `${randomUUID()}.lease`)
  await fs.writeFile(lease, "")
  const owner = ownReadiness(lease)
  const controller = new AbortController()
  let enter!: (file: string) => void, release!: () => void
  const lookup = new Promise<string>(resolve => { enter = resolve })
  const held = new Promise<void>(resolve => { release = resolve })
  const { lstat, rm } = fs
  let reading = false, closed = false
  t.mock.method(fs, "lstat", async (...args: Parameters<typeof lstat>) => {
    if (String(args[0]).endsWith(".ack")) {
      if (closed) controller.abort(new Error("proof refused"))
      if (!reading) {
        reading = true
        enter(String(args[0]))
        await held
      }
    }
    return lstat(...args)
  })
  const pending = owner.prepare(root, controller.signal, () => {})
  let stop: Awaited<ReturnType<typeof followPresence>> | undefined
  try {
    const ack = await lookup
    stop = await followPresence(root, async () => () => {}, undefined, undefined, root)
    const { incarnation } = JSON.parse(await fs.readFile(ack, "utf8"))
    const scope = path.join(root, `${incarnation}.scope`)
    const busy = Object.assign(new Error("proof busy"), { code: "EBUSY" })
    t.mock.method(fs, "rm", async (...args: Parameters<typeof rm>) => {
      if (args[0] === ack || args[0] === scope) throw busy
      return rm(...args)
    })
    await assert.rejects(stop(), error => error === busy)
    await stop()
    closed = true
    release()
    await assert.rejects(pending, /proof refused/)
  } finally {
    controller.abort()
    release()
    t.mock.restoreAll()
    await pending.catch(() => {})
    await stop?.()
    await owner.close()
    await fs.rm(root, { force: true, recursive: true })
  }
})

for (const failure of ["busy ACK", "failed disposal"]) test(`a lease returning right after a ${failure} gets a fresh registration and proof`, async t => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "cn-presence-reactivation-"))
  let now = 0
  t.mock.method(performance, "now", () => now)
  t.mock.timers.enable({ apis: ["setInterval"] })
  const request = async () => {
    const lease = `${randomUUID()}.lease`, nonce = randomUUID()
    const folder = path.join(root, `${lease}.prepare`)
    const value = { version: 1, nonce, lease, directory: root, expires: Date.now() + 5_000 }
    await fs.mkdir(folder)
    await fs.writeFile(path.join(folder, `${nonce}.json`), JSON.stringify(value))
    return { lease: path.join(root, lease), ack: path.join(folder, `${nonce}.ack`), value }
  }
  let stop: Awaited<ReturnType<typeof followPresence>> | undefined
  const events: string[] = []
  const error = Object.assign(new Error(failure), { code: "EBUSY" })
  try {
    const first = await request(), next = await request()
    await fs.writeFile(first.lease, "")
    stop = await followPresence(root, async () => {
      events.push("register")
      return () => {
        if (failure === "failed disposal" && events.length === 1) {
          events.push("retry")
          throw error
        }
        events.push("dispose")
      }
    }, undefined, undefined, root)
    const previous = JSON.parse(await fs.readFile(first.ack, "utf8"))
    const { rm } = fs
    if (failure === "busy ACK") t.mock.method(fs, "rm", async (...args: Parameters<typeof rm>) => {
      if (args[0] === first.ack) throw error
      return rm(...args)
    })
    await fs.unlink(first.lease)
    now += PRESENCE_INTERVAL_MS
    await assert.rejects(stop.reconcile(), reason => reason === error)
    await fs.writeFile(next.lease, "")
    now += PRESENCE_INTERVAL_MS
    await stop.reconcile()
    const expected = failure === "busy ACK" ? ["register", "dispose"] : ["register", "retry", "dispose"]
    assert.deepEqual(events, [...expected, "register"])
    const ack = JSON.parse(await fs.readFile(next.ack, "utf8"))
    assert.deepEqual(ack, { ...next.value, incarnation: ack.incarnation })
    assert.notEqual(ack.incarnation, previous.incarnation)
    assert.ok((await fs.stat(path.join(root, `${ack.incarnation}.scope`))).isFile())
    await stop()
    assert.deepEqual(events, [...expected, "register", "dispose"])
  } finally {
    try { await stop?.() }
    finally {
      t.mock.restoreAll()
      t.mock.timers.reset()
      await fs.rm(root, { force: true, recursive: true })
    }
  }
})
