import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import fs, { type FileHandle } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test, type TestContext } from "node:test"
import { registeredReadiness } from "./desktop-plugin-readiness"

async function fixture(t: TestContext) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "cn-ready-recovery-"))
  const lease = `${randomUUID()}.lease`
  const folder = path.join(root, `${lease}.prepare`)
  const scope = registeredReadiness(root, root, () => {})
  t.after(async () => {
    try { await scope.close() }
    finally { await fs.rm(root, { recursive: true, force: true }) }
  })
  await fs.writeFile(path.join(root, lease), "")
  await fs.mkdir(folder)
  const challenge = async (keepRequest = false, target = lease) => {
    const nonce = randomUUID()
    const file = path.join(root, `${target}.prepare`, nonce)
    const request = { version: 1, nonce, lease: target, directory: root, expires: Date.now() + 4_000 }
    await fs.writeFile(`${file}.json`, JSON.stringify(request))
    await scope.reconcile([target])
    const ack = JSON.parse(await fs.readFile(`${file}.ack`, "utf8"))
    assert.deepEqual(ack, { ...request, incarnation: ack.incarnation })
    assert.ok(ack.incarnation)
    if (!keepRequest) await fs.unlink(`${file}.json`)
    return `${file}.ack`
  }
  return { root, scope, lease, challenge }
}

test("a vanished lease whose prepare directory became a file cannot block another lease", async t => {
  const { root, lease, challenge } = await fixture(t)
  const ack = await challenge()
  await fs.unlink(path.join(root, lease))
  const next = `${randomUUID()}.lease`
  await fs.writeFile(path.join(root, next), "")
  await fs.mkdir(path.join(root, `${next}.prepare`))
  // Windows can keep the parent locked while the ACK is open; emulate the POSIX lookup.
  const { lstat } = fs
  t.mock.method(fs, "lstat", async (...args: Parameters<typeof lstat>) => {
    if (args[0] === ack) throw Object.assign(new Error("not a directory"), { code: "ENOTDIR" })
    return lstat(...args)
  })
  try { await challenge(false, next) }
  finally { t.mock.restoreAll() }
})

for (const replaced of [false, true]) {
  test(`registration retries after a failed namespace scan and busy rollback (replacement: ${replaced})`, async t => {
    const { scope, challenge } = await fixture(t)
    const { open, opendir, rm } = fs
    let claim = ""
    t.mock.method(fs, "open", async (...args: Parameters<typeof open>) => {
      const handle = await open(...args)
      if (String(args[0]).endsWith(".claim")) claim = String(args[0])
      return handle
    })
    t.mock.method(fs, "opendir", async (...args: Parameters<typeof opendir>) => {
      if (claim) throw new Error("namespace scan failed")
      return opendir(...args)
    })
    const busy = Object.assign(new Error("claim busy"), { code: "EBUSY" })
    t.mock.method(fs, "rm", async (...args: Parameters<typeof rm>) => {
      if (args[0] === claim) throw busy
      return rm(...args)
    })
    try { await assert.rejects(scope.reconcile([]), error => error === busy) }
    finally { t.mock.restoreAll() }
    if (replaced) {
      await fs.unlink(claim)
      await fs.writeFile(claim, "foreign reservation", { flag: "wx" })
    }
    await challenge()
    await scope.close()
    if (replaced) assert.equal(await fs.readFile(claim, "utf8"), "foreign reservation")
    else assert.deepEqual(await fs.readdir(path.dirname(claim)), [])
  })
}

for (const mode of ["normal cleanup", "busy ACK", "busy ACK lookup", "busy ACK then replacement"]) {
  test(`fresh Location challenge after ${mode}`, async t => {
    const { scope, lease, challenge } = await fixture(t)
    const first = await challenge()
    const failure = Object.assign(new Error("ACK temporarily busy"), { code: "EBUSY" })
    let injected = false
    const busy = mode !== "normal cleanup"
    const check = (file: unknown) => {
      if (injected || file !== first) return
      injected = true
      throw failure
    }
    const { lstat, rm } = fs
    if (mode === "busy ACK lookup") t.mock.method(fs, "lstat", async (...args: Parameters<typeof lstat>) => {
      check(args[0])
      return lstat(...args)
    })
    else if (busy) t.mock.method(fs, "rm", async (...args: Parameters<typeof rm>) => {
      check(args[0])
      return rm(...args)
    })
    try {
      await scope.reconcile([lease]).catch(error => { if (error !== failure) throw error })
    } finally { t.mock.restoreAll() }
    assert.equal(injected, busy)
    if (mode === "busy ACK then replacement") {
      await fs.rm(first, { force: true })
      await fs.writeFile(first, "foreign ACK", { flag: "wx" })
    }
    await challenge()
    if (mode === "busy ACK then replacement") assert.equal(await fs.readFile(first, "utf8"), "foreign ACK")
    else await assert.rejects(fs.lstat(first), { code: "ENOENT" })
  })
}

for (const suffix of [".scope", ".claim", ".ack"]) {
  test(`close releases all readiness handles even when removing the first ${suffix} fails`, async t => {
    const { scope, challenge } = await fixture(t)
    const { open, rm } = fs
    const handles = new Map<string, FileHandle>()
    t.mock.method(fs, "open", async (...args: Parameters<typeof open>) => {
      const handle = await open(...args)
      if (args[1] === "wx") handles.set(String(args[0]), handle)
      return handle
    })
    try {
      await challenge(true)
      await challenge(true)
      assert.equal(handles.size, 4)
      const blocked = [...handles.keys()].find(file => file.endsWith(suffix))!
      const failure = Object.assign(new Error("temporarily busy"), { code: "EBUSY" })
      t.mock.method(fs, "rm", async (...args: Parameters<typeof rm>) => {
        if (args[0] === blocked) throw failure
        return rm(...args)
      })
      await assert.rejects(scope.close(), error => error === failure)
      for (const [file, handle] of handles) {
        await assert.rejects(handle.stat(), { code: "EBADF" })
        if (file !== blocked) await assert.rejects(fs.lstat(file), { code: "ENOENT" })
      }
      await scope.close()
    } finally { t.mock.restoreAll() }
  })
}
