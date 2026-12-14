import assert from "node:assert/strict"
import { test, type TestContext } from "node:test"
import fsSync from "node:fs"
import fs from "node:fs/promises"
import { randomUUID } from "node:crypto"
import path from "node:path"
import os from "node:os"
import { syncBuiltinESMExports } from "node:module"
import { performance } from "node:perf_hooks"
import { setTimeout as delay } from "node:timers/promises"
import { ownReadiness, registeredReadiness, READINESS_MAX_PENDING, READINESS_WAIT_MS } from "./desktop-plugin-readiness"
import { DesktopPluginLifecycle, type DesktopPluginReadinessTarget } from "./desktop-plugin-lifecycle"
import { followPresence, PRESENCE_INTERVAL_MS, PRESENCE_READY_SUFFIX } from "./desktop-plugin-presence"
import { installDesktopPluginPresence } from "./desktop-plugin-installation"
import type { ServiceConnection } from "../workspaces/opencode-service"

async function until<T>(read: () => Promise<T | undefined>, timeout = 3_000): Promise<T> {
  const end = Date.now() + timeout
  while (Date.now() < end) { const value = await read(); if (value) return value; await delay(10) }
  throw new Error("Fixture condition timed out")
}
async function fixture(t: TestContext) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "codenomad-readiness-"))
  const lease = path.join(root, `${randomUUID()}.lease`)
  await fs.writeFile(lease, "")
  const owner = ownReadiness(lease)
  t.after(async () => { await owner.close(); await fs.rm(root, { recursive: true, force: true }) })
  const request = () => until(async () => {
    const names = await fs.readdir(`${lease}.prepare`).catch(() => [])
    const name = names.find(name => name.endsWith(".json"))
    if (!name) return
    const file = path.join(`${lease}.prepare`, name)
    const text = await fs.readFile(file, "utf8")
    if (text) return { file, value: JSON.parse(text) }
  })
  return { root, lease, owner, request }
}

test("fresh Location challenges echo the owned lease and change incarnation after same-path reconstruction", async t => {
  const f = await fixture(t)
  const location = path.join(f.root, "project")
  let scope = registeredReadiness(f.root, location, () => {})
  t.after(() => scope.close())
  const prepare = async () => {
    const pending = f.owner.prepare(location, AbortSignal.timeout(2_000), () => {})
    await f.request()
    await scope.reconcile([path.basename(f.lease)])
    return pending
  }
  const first = await prepare()
  assert.equal(first.directory, location)
  assert.equal(first.lease, path.basename(f.lease))
  await scope.close()
  scope = registeredReadiness(f.root, location, () => {})
  const next = await prepare()
  assert.notEqual(first.nonce, next.nonce)
  assert.notEqual(first.incarnation, next.incarnation)
  await scope.reconcile([path.basename(f.lease)])
  assert.deepEqual(await fs.readdir(`${f.lease}.prepare`), [])
})

test("foreign nonce, extra fields, expired ACK and disposed incarnation fail closed", async t => {
  const f = await fixture(t)
  const location = path.join(f.root, "project")
  const scope = registeredReadiness(f.root, location, () => {})
  t.after(() => scope.close())
  const controller = new AbortController()
  const pending = f.owner.prepare(location, controller.signal, () => {})
  const refused = assert.rejects(pending, /fixture abort|aborted/)
  const { file, value } = await f.request()
  await scope.reconcile([path.basename(f.lease)])
  const ackFile = file.slice(0, -5) + ".ack"
  const valid = JSON.parse(await fs.readFile(ackFile, "utf8"))
  for (const changed of [{ nonce: randomUUID() }, { extra: true }, { expires: Date.now() - 1 }, { directory: path.join(f.root, "other") }]) {
    await fs.writeFile(ackFile, JSON.stringify({ ...valid, ...changed }))
    await delay(120)
  }
  await scope.close()
  await fs.writeFile(ackFile, JSON.stringify(valid))
  await delay(120)
  assert.equal(value.nonce, valid.nonce)
  controller.abort(new Error("fixture abort"))
  await refused
})

test("lease expiry, pre-admission authority, connection/placement ABA and cancellation fence new IO", async t => {
  const f = await fixture(t)
  const captured = { directory: f.root }
  let placement = captured
  const check = () => { if (placement !== captured) throw new Error("placement replaced") }
  const pending = f.owner.prepare(f.root, AbortSignal.timeout(2_000), check)
  const refused = assert.rejects(pending, /placement replaced/)
  await f.request()
  placement = { directory: path.join(f.root, "other") }
  placement = { directory: f.root }
  assert.equal(placement.directory, captured.directory, "same path after ABA still has a different placement identity")
  await refused
  assert.deepEqual(await fs.readdir(`${f.lease}.prepare`), [])
  assert.throws(() => f.owner.prepare(f.root, AbortSignal.timeout(20), check), /placement replaced/)
  const expired = new Date(Date.now() - 20_000)
  await fs.utimes(f.lease, expired, expired)
  await assert.rejects(f.owner.prepare(f.root, AbortSignal.timeout(100), () => {}), /lease expired/)
})

test("bounded parsing and pending ownership reject overload, malformed and symlink requests", async t => {
  const f = await fixture(t)
  const controller = new AbortController()
  const pending = Array.from({ length: READINESS_MAX_PENDING }, () => f.owner.prepare(f.root, controller.signal, () => {}))
  const settled = Promise.allSettled(pending)
  assert.throws(() => f.owner.prepare(f.root, controller.signal, () => {}), /Too many/)
  controller.abort()
  await settled
  await fs.mkdir(`${f.lease}.prepare`, { recursive: true })
  assert.deepEqual(await fs.readdir(`${f.lease}.prepare`), [])
  const scope = registeredReadiness(f.root, f.root, () => {})
  t.after(() => scope.close())
  for (const content of ["{", " ".repeat(8_193), JSON.stringify({ version: 99 })]) {
    const file = path.join(`${f.lease}.prepare`, `${randomUUID()}.json`)
    await fs.writeFile(file, content)
    await scope.reconcile([path.basename(f.lease)])
    assert.equal((await fs.readdir(`${f.lease}.prepare`)).filter(name => name.endsWith(".ack")).length, 0)
    await fs.rm(file)
  }
  const link = path.join(`${f.lease}.prepare`, `${randomUUID()}.json`)
  try { await fs.symlink(f.lease, link) } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "EPERM") { t.diagnostic("Windows symlink privilege unavailable; hard-link admission still exercised"); await fs.link(f.lease, link) }
    else throw error
  }
  await scope.reconcile([path.basename(f.lease)])
  assert.equal((await fs.readdir(`${f.lease}.prepare`)).filter(name => name.endsWith(".ack")).length, 0)
})

test("close drains an admitted ACK write and removes its marker before registration disposal", async t => {
  const f = await fixture(t)
  let current = true
  const scope = registeredReadiness(f.root, f.root, () => { if (!current) throw new Error("scope stopped") })
  const pending = f.owner.prepare(f.root, AbortSignal.timeout(2_000), () => {})
  const refused = assert.rejects(pending)
  await f.request()
  current = false
  await assert.rejects(scope.reconcile([path.basename(f.lease)]), /scope stopped/)
  await scope.close()
  await f.owner.close()
  await refused
  assert.equal((await fs.readdir(f.root)).some(name => /\.scope$|\.prepare$/.test(name)), false)
})

test("targeted lifecycle uses captured connection and exact Location, independently of global ready", { timeout: 12_000 }, async t => {
  const f = await fixture(t)
  const lifecycle = new DesktopPluginLifecycle("session-pruning", async () => Buffer.from("export const desktopPlugin = () => ({})"))
  let activeConnection = true, placement = true, reads = 0
  const seen: string[] = []
  const followers: Array<() => Promise<void>> = []
  const connection = {
    assertCurrent() { if (!activeConnection) throw new Error("connection replaced") },
    client: { plugin: { list: async ({ location }: { location: { directory: string } }) => {
      reads++; seen.push(location.directory)
      if (!followers.length || location.directory !== seen[seen.length - 2]) {
        followers.push(await followPresence(path.join(f.root, "data", "session-pruning", "presence"), async () => () => {}, undefined, undefined, location.directory))
      }
      return { location, data: [{ id: "codenomad-session-pruning", state: { status: "active" } }] }
    } } },
  } as unknown as ServiceConnection
  try {
    const prepared = await lifecycle.prepare({ config: path.join(f.root, "config"), data: path.join(f.root, "data") }, connection.assertCurrent, connection)
    prepared.commit(); await prepared.release()
    const target = (directory: string): DesktopPluginReadinessTarget => ({ connection, location: { directory }, signal: AbortSignal.timeout(5_000), assertCurrent() { if (!placement) throw new Error("placement replaced") } })
    await lifecycle.ready(target(path.join(f.root, "A")))
    await lifecycle.ready()
    await lifecycle.ready(target(path.join(f.root, "B")))
    assert.deepEqual(seen, [path.join(f.root, "A"), path.join(f.root, "B")])
    placement = false
    await assert.rejects(lifecycle.ready(target(f.root)), /placement replaced/)
    placement = true; activeConnection = false
    await assert.rejects(lifecycle.ready(target(f.root)), /connection replaced/)
    assert.equal(reads, 2)
    activeConnection = true
    await assert.rejects(lifecycle.ready({ ...target(f.root), connection: { ...connection } }), /captured connection/)
  } finally {
    try { await Promise.all(followers.map(stop => stop())) }
    finally { await lifecycle.stop() }
  }
})

test("plugin active without a current presence follower and false global marker cannot prepare", async t => {
  const f = await fixture(t)
  const lifecycle = new DesktopPluginLifecycle("session-pruning", async () => Buffer.from("export {}"))
  const connection = { assertCurrent() {}, client: { plugin: { list: async ({ location }: { location: { directory: string } }) => ({ location, data: [{ id: "codenomad-session-pruning", state: { status: "active" } }] }) } } } as unknown as ServiceConnection
  t.after(() => lifecycle.stop())
  const prepared = await lifecycle.prepare({ config: path.join(f.root, "config"), data: path.join(f.root, "data") }, () => {}, connection)
  prepared.commit(); await prepared.release()
  await assert.rejects(lifecycle.ready({ connection, location: { directory: f.root }, signal: AbortSignal.timeout(150), assertCurrent() {} }), /abort|timeout/i)
})

test("an old ACK from a still-live same-path scope cannot satisfy the next wait", async t => {
  const f = await fixture(t)
  const scope = registeredReadiness(f.root, f.root, () => {})
  t.after(() => scope.close())
  const first = f.owner.prepare(f.root, AbortSignal.timeout(2_000), () => {})
  await f.request()
  await scope.reconcile([path.basename(f.lease)])
  const old = await first
  const controller = new AbortController()
  const second = f.owner.prepare(f.root, controller.signal, () => {})
  let resolved = false
  void second.then(() => { resolved = true }, () => {})
  const { file } = await f.request()
  await fs.writeFile(file.slice(0, -5) + ".ack", JSON.stringify(old))
  await delay(160)
  controller.abort(new Error("old ACK rejected"))
  await assert.rejects(second, /old ACK rejected|aborted/)
  assert.equal(resolved, false)
})

test("failed real registration publishes neither Location proof nor ACK", async t => {
  const f = await fixture(t)
  await assert.rejects(followPresence(f.root, async () => { throw new Error("registration failed") }, undefined, undefined, f.root), /registration failed/)
  assert.equal((await fs.readdir(f.root)).some(name => name.endsWith(".scope")), false)
})

test("a late admitted ACK write is joined and removed on scope close, with no new writes after invalidation", async t => {
  const f = await fixture(t)
  let current = true, observedInvalid = false, lateAdmissions = 0
  let release!: () => void, admitted!: () => void
  const hold = new Promise<void>(resolve => { release = resolve })
  const entered = new Promise<void>(resolve => { admitted = resolve })
  const scope = registeredReadiness(f.root, f.root, () => {
    if (!current) { observedInvalid = true; throw new Error("scope invalid") }
  })
  const controller = new AbortController()
  const pending = f.owner.prepare(f.root, controller.signal, () => { if (!current) throw new Error("caller invalid") })
  const refused = assert.rejects(pending, /invalid|abort/i)
  await f.request()
  const original = fs.open
  t.mock.method(fs, "open", async (...args: Parameters<typeof fs.open>) => {
    if (observedInvalid) lateAdmissions++
    if (String(args[0]).endsWith(".ack") && args[1] === "wx") { admitted(); await hold }
    return original(...args)
  })
  syncBuiltinESMExports()
  t.after(async () => { release(); t.mock.restoreAll(); syncBuiltinESMExports(); await scope.close() })
  const writing = scope.reconcile([path.basename(f.lease)])
  const failed = assert.rejects(writing, /scope invalid/)
  await entered
  current = false
  controller.abort()
  release()
  await failed
  await scope.close()
  await refused
  assert.equal(lateAdmissions, 0)
  assert.equal((await fs.readdir(f.root)).some(name => name.endsWith(".scope")), false)
  assert.deepEqual(await fs.readdir(`${f.lease}.prepare`), [])
})

test("deadline and captured connection replacement during catalogue wait fence all proof IO", async t => {
  const f = await fixture(t)
  const lifecycle = new DesktopPluginLifecycle("session-pruning", async () => Buffer.from("export {}"))
  let release!: () => void, entered!: () => void, current = true, reads = 0
  const held = new Promise<void>(resolve => { release = resolve })
  const admitted = new Promise<void>(resolve => { entered = resolve })
  const connection = { assertCurrent() { if (!current) throw new Error("connection replaced") }, client: { plugin: { list: async ({ location }: { location: { directory: string } }) => {
    reads++; entered(); await held
    return { location, data: [{ id: "codenomad-session-pruning", state: { status: "active" } }] }
  } } } } as unknown as ServiceConnection
  t.after(() => lifecycle.stop())
  const prepared = await lifecycle.prepare({ config: path.join(f.root, "config"), data: path.join(f.root, "data") }, () => {}, connection)
  prepared.commit(); await prepared.release()
  const target = { connection, location: { directory: f.root }, signal: AbortSignal.timeout(2_000), assertCurrent() {} }
  await assert.rejects(lifecycle.ready({ ...target, deadlineAt: Date.now() - 1 }), /timed out/)
  assert.equal(reads, 0)
  const preparing = lifecycle.ready(target)
  const refused = assert.rejects(preparing, /connection replaced/)
  await admitted
  current = false; release()
  await refused
  const files = await fs.readdir(path.join(f.root, "data", "session-pruning", "presence"))
  assert.equal(files.some(name => name.endsWith(".prepare")), false)
})

test("invalid directories, failed/absent catalogue and the shared remaining deadline fail closed", async t => {
  const f = await fixture(t)
  const lifecycle = new DesktopPluginLifecycle("session-pruning", async () => Buffer.from("export {}"))
  let state: "failed" | "absent" | "active" = "failed", reads = 0
  let abortInList: AbortController | undefined
  const connection = { assertCurrent() {}, client: { plugin: { list: async ({ location }: { location: { directory: string } }) => {
    reads++
    if (abortInList) { abortInList.abort(new Error("aborted during catalogue admission")); throw new Error("late catalogue rejection") }
    return { location, data: state === "absent" ? [] : [{ id: "codenomad-session-pruning", state: { status: state } }] }
  } } } } as unknown as ServiceConnection
  t.after(() => lifecycle.stop())
  const prepared = await lifecycle.prepare({ config: path.join(f.root, "config"), data: path.join(f.root, "data") }, () => {}, connection)
  prepared.commit(); await prepared.release()
  const target = () => ({ connection, location: { directory: f.root }, signal: AbortSignal.timeout(2_000), assertCurrent() {} })
  for (const directory of ["", "relative", "\0", "/" + "é".repeat(2_048)]) {
    await assert.rejects(lifecycle.ready({ ...target(), location: { directory } }), /Invalid readiness Location/)
  }
  assert.equal(reads, 0)
  await assert.rejects(lifecycle.ready(target()), /plugin unavailable/)
  for (state of ["absent", "active"] as const) {
    const start = Date.now()
    await assert.rejects(lifecycle.ready({ ...target(), deadlineAt: start + 180 }), /timed out|abort/i)
    assert(Date.now() - start < 1_000, "catalogue and challenge share the remaining budget")
  }
  abortInList = new AbortController()
  await assert.rejects(lifecycle.ready({ ...target(), signal: abortInList.signal }), /aborted during catalogue/)
})

async function temporaryRoot() {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "codenomad-ready-"))
  return { root, paths: { config: path.join(root, "config"), data: path.join(root, "data") } }
}

const leasesOf = (root: string) => path.join(root, "data", "session-pruning", "presence")
const markers = async (directory: string) => (await fs.readdir(directory)).filter(name => name.endsWith(PRESENCE_READY_SUFFIX))

test("the backend is ready once the plugin has registered for its lease, and cleans the marker on stop", async t => {
  const { root, paths } = await temporaryRoot()
  t.after(() => fs.rm(root, { recursive: true, force: true }))
  const presence = await installDesktopPluginPresence("session-pruning", Buffer.from("bundle"), paths)
  let registered = 0
  const stop = await followPresence(leasesOf(root), async () => { registered++; return () => {} })
  t.after(stop)
  assert.equal(registered, 1)
  assert.equal(await presence.ready, true, "the marker written after registration settles readiness")
  const [marker] = await markers(leasesOf(root))
  assert.match(marker ?? "", /^[\da-f-]+\.lease\.ready$/)
  await presence()
  assert.deepEqual(await markers(leasesOf(root)), [], "stopping the backend removes its marker with its lease")
})

async function waitForMarkers(directory: string, expected: string[]) {
  for (let attempt = 0; attempt < 100 && (await markers(directory)).length < expected.length; attempt++) await delay(10)
  assert.deepEqual(await markers(directory), expected)
}

test("no marker until every follower has registered for the lease", async t => {
  const directory = await fs.mkdtemp(path.join(os.tmpdir(), "codenomad-ready-followers-"))
  t.after(() => fs.rm(directory, { recursive: true, force: true }))
  await fs.writeFile(path.join(directory, "abc-123.lease"), "")
  let finish!: () => void
  const held = new Promise<void>(resolve => { finish = resolve })
  const slow = followPresence(directory, async () => { await held; return () => {} })
  const ready = await followPresence(directory, async () => () => {})
  t.after(ready)
  await delay(20)
  assert.deepEqual(await markers(directory), [], "a follower still registering withholds the marker")
  finish()
  t.after(async () => (await slow)())
  await slow
  await waitForMarkers(directory, ["abc-123.lease.ready"])
})

test("a follower without presence does not acknowledge, and an older backend's directory is never written", async t => {
  const current = await fs.mkdtemp(path.join(os.tmpdir(), "codenomad-ready-current-"))
  const older = await fs.mkdtemp(path.join(os.tmpdir(), "codenomad-ready-older-"))
  t.after(() => Promise.all([fs.rm(current, { recursive: true, force: true }), fs.rm(older, { recursive: true, force: true })]))
  await fs.writeFile(path.join(older, "def-456.lease"), "")
  const idle = await followPresence(current, async () => () => {})
  await delay(20)
  assert.deepEqual(await markers(current), [], "a follower without presence acknowledges nothing")
  await idle()
  await fs.writeFile(path.join(current, "abc-123.lease"), "")
  const stop = await followPresence([current, older], async () => () => {})
  t.after(stop)
  await waitForMarkers(current, ["abc-123.lease.ready"])
  assert.deepEqual(await markers(older), [], "read-only legacy leases are never marked")
})

test("readiness never rejects and settles at once when the backend stops before any plugin registers", async t => {
  const { root, paths } = await temporaryRoot()
  t.after(() => fs.rm(root, { recursive: true, force: true }))
  const presence = await installDesktopPluginPresence("session-pruning", Buffer.from("bundle"), paths)
  const started = Date.now()
  await presence()
  assert.equal(await presence.ready, false)
  assert.ok(Date.now() - started < 1_000, "disposal ends the bounded wait")
})

test("a request published during the initial scan reaches the starting follower", async t => {
  const f = await fixture(t)
  const { lstat } = fs
  let preparing: ReturnType<typeof f.owner.prepare> | undefined
  t.mock.method(fs, "lstat", async (...args: Parameters<typeof lstat>) => {
    try { return await lstat(...args) }
    catch (error) {
      if (!preparing && args[0] === `${f.lease}.prepare` && (error as NodeJS.ErrnoException).code === "ENOENT") {
        // Hold the real miss until the request is on disk.
        preparing = f.owner.prepare(f.root, AbortSignal.timeout(1_500), () => {})
        await f.request()
      }
      throw error
    }
  })
  const stop = await followPresence(f.root, async () => () => {}, undefined, undefined, f.root)
  try {
    assert.ok(preparing)
    assert.equal((await preparing).directory, f.root)
  } finally { await stop() }
})

for (const publishAfter of [1, 2]) test(`incomplete publication finishes after read ${publishAfter} with the writer still open`, async t => {
  const f = await fixture(t)
  const nonce = randomUUID()
  const request = { version: 1, nonce, lease: path.basename(f.lease), directory: f.root, expires: Date.now() + 1_500 }
  const file = path.join(`${f.lease}.prepare`, nonce)
  await fs.mkdir(`${f.lease}.prepare`)
  const writer = await fs.open(`${file}.json`, "wx")
  const { open } = fs
  let reads = 0
  let wake = false
  const scope = registeredReadiness(f.root, f.root, () => {}, () => { wake = true })
  try {
    t.mock.method(fs, "open", async (...args: Parameters<typeof open>) => {
      const handle = await open(...args)
      if (args[0] === `${file}.json` && args[1] === "r" && ++reads === publishAfter) {
        const close = handle.close.bind(handle)
        t.mock.method(handle, "close", async () => {
          await close()
          await writer.writeFile(JSON.stringify(request))
        })
      }
      return handle
    })
    // No watcher here: only the scope's own retries can request another scan.
    await scope.reconcile([request.lease])
    await until(async () => {
      if (wake) {
        wake = false
        await scope.reconcile([request.lease])
      }
      return (await fs.stat(`${file}.ack`).catch(() => undefined))?.size
    }, request.expires - Date.now())
    assert.ok(reads > publishAfter)
    assert.ok(Date.now() < request.expires)
    const ack = JSON.parse(await fs.readFile(`${file}.ack`, "utf8"))
    assert.deepEqual(ack, { ...request, incarnation: ack.incarnation })
    assert.ok(ack.incarnation)
  } finally {
    try { await scope.close() }
    finally { await writer.close() }
  }
})

test("an invalid publication neither holds valid ACKs nor keeps waking a closed or exhausted scope", async t => {
  const f = await fixture(t)
  const lease = path.basename(f.lease)
  const nonce = randomUUID()
  const folder = `${f.lease}.prepare`
  await fs.mkdir(folder)
  await fs.writeFile(path.join(folder, `${randomUUID()}.json`), "{")
  await fs.writeFile(path.join(folder, `${nonce}.json`), JSON.stringify({
    version: 1, nonce, lease, directory: f.root, expires: Date.now() + 1_500,
  }))
  let now = 0, wakes = 0
  t.mock.method(performance, "now", () => now)
  t.mock.timers.enable({ apis: ["setTimeout"] })
  const scope = registeredReadiness(f.root, f.root, () => {}, () => { wakes++ })
  try {
    await scope.reconcile([lease])
    assert.deepEqual((await fs.readdir(folder)).filter(name => name.endsWith(".ack")), [`${nonce}.ack`])
    assert.equal(wakes, 0)
    now += READINESS_WAIT_MS
    t.mock.timers.tick(READINESS_WAIT_MS)
    assert.equal(wakes, 1)
    await scope.reconcile([lease])
    t.mock.timers.tick(READINESS_WAIT_MS)
    assert.equal(wakes, 1, "an unchanged malformed file exhausts its retry window")
    await fs.writeFile(path.join(folder, `${randomUUID()}.json`), "")
    await scope.reconcile([lease])
    await scope.close()
    t.mock.timers.tick(READINESS_WAIT_MS)
    assert.equal(wakes, 1, "close cancels the new publication's pending retry")
  } finally {
    t.mock.timers.reset()
    await scope.close()
  }
})

test("followPresence answers sequential readiness challenges via watcher without waiting for the 2s presence interval", async t => {
  const f = await fixture(t)
  const location = path.join(f.root, "project")
  const stop = await followPresence(f.root, async () => () => {}, console.error, async () => false, location)
  try {
    const started = Date.now()
    const nonces = new Set<string>()
    for (let i = 0; i < 4; i++) {
      const ack = await f.owner.prepare(location, AbortSignal.timeout(1_500), () => {})
      assert.equal(ack.directory, location)
      assert.equal(ack.lease, path.basename(f.lease))
      nonces.add(ack.nonce)
    }
    const elapsed = Date.now() - started
    assert.equal(nonces.size, 4, "each sequential challenge must remain fresh with a distinct nonce")
    assert.ok(elapsed < 1_500, `4 sequential readiness challenges should not wait on the 2s interval (took ${elapsed}ms)`)
  } finally { await stop() }
})

test("followPresence startup failure does not leak watchers or race readiness reconciliation against close", async t => {
  const f = await fixture(t)
  const location = path.join(f.root, "project")
  // Block readiness namespace creation by placing a regular file where `readiness` dir belongs.
  const blocker = path.join(f.root, "readiness")
  await fs.writeFile(blocker, "blocker")
  const publish = async () => {
    const nonce = randomUUID()
    await fs.mkdir(`${f.lease}.prepare`, { recursive: true })
    await fs.writeFile(path.join(`${f.lease}.prepare`, `${nonce}.json`),
      JSON.stringify({ version: 1, nonce, lease: path.basename(f.lease), directory: location, expires: Date.now() + 4_000 }))
  }
  const { watch } = fsSync
  const watchers = new Set<fsSync.FSWatcher>()
  let notified = false
  t.mock.method(fsSync, "watch", (...args: Parameters<typeof watch>) => {
    const watcher = watch(...args)
    watchers.add(watcher)
    watcher.on("change", () => { notified = true })
    watcher.on("close", () => watchers.delete(watcher))
    return watcher
  })
  let disposed = 0
  let errors = 0
  await assert.rejects(followPresence(f.root, async () => {
    await publish()
    await until(async () => notified, 1_500)
    return () => { disposed++ }
  }, () => { errors++ }, async () => false, location), /Invalid readiness directory/)
  assert.ok(notified)
  await fs.rm(blocker)
  await publish()
  await delay(60)
  assert.equal(watchers.size, 0, "failed startup must close all native watchers")
  assert.equal(disposed, 1, "failed initial readiness must dispose the registration once")
  assert.equal(errors, 0, "no trailing watcher error may fire after startup failure")
  assert.equal((await fs.readdir(`${f.lease}.prepare`)).filter(name => name.endsWith(".ack")).length, 0)
  assert.equal((await fs.readdir(f.root)).some(name => name.endsWith(".scope")), false)
})

test("stop.reconcile called during an in-flight readiness pass runs a full reconciliation after it", async t => {
  const f = await fixture(t)
  const location = path.join(f.root, "project")
  let disposed = 0
  // Block the watcher-triggered readiness pass when opening the `.ack` file.
  let enterAck!: () => void
  let releaseAck!: () => void
  const ackEntered = new Promise<void>(resolve => { enterAck = resolve })
  const ackHold = new Promise<void>(resolve => { releaseAck = resolve })
  const originalOpen = fs.open
  let heldOnce = false
  t.mock.method(fs, "open", async (...args: Parameters<typeof fs.open>) => {
    if (!heldOnce && String(args[0]).endsWith(".ack") && args[1] === "wx") {
      heldOnce = true
      enterAck()
      await ackHold
    }
    return originalOpen(...args)
  })
  syncBuiltinESMExports()
  const started = Date.now()
  const stop = await followPresence(f.root, async () => () => { disposed++ }, console.error, async () => false, location)
  try {
    const preparing = f.owner.prepare(location, AbortSignal.timeout(3_000), () => {})
    await Promise.race([ackEntered, preparing])
    assert.ok(heldOnce && Date.now() - started < PRESENCE_INTERVAL_MS, "the watcher must enter before the periodic scan")
    let fullPassScans = 0
    const originalReaddir = fs.readdir
    t.mock.method(fs, "readdir", (...args: Parameters<typeof fs.readdir>) => {
      if (args[0] === f.root) fullPassScans++
      return originalReaddir(...args)
    })
    syncBuiltinESMExports()

    // Remove the lease and advance past the shared observation TTL so a full reconciliation observes it.
    const origPerfNow = performance.now.bind(performance)
    let offset = 0
    t.mock.method(performance, "now", () => origPerfNow() + offset)
    await fs.rm(f.lease)
    offset = 5_000

    const fullReconcile = stop.reconcile()
    assert.equal(disposed, 0, "full reconcile must wait for the in-flight readiness pass to finish")
    releaseAck()
    await fullReconcile
    assert.ok(Date.now() - started < PRESENCE_INTERVAL_MS, "full reconciliation must finish before the periodic scan")
    assert.equal(fullPassScans, 1, "stop.reconcile() must execute a full presence scan rather than returning the readiness pass")
    assert.equal(disposed, 1, "full reconcile must observe the removed lease and dispose the registration")
    await preparing.catch(error => assert.match(error.message, /Readiness lease expired/))
  } finally {
    releaseAck()
    try { await stop() }
    finally { t.mock.restoreAll(); syncBuiltinESMExports() }
  }
})
