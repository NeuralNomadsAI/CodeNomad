import { createHash, randomUUID } from "node:crypto"
import fs, { type FileHandle } from "node:fs/promises"
import path from "node:path"
import { performance } from "node:perf_hooks"
import { setTimeout as delay } from "node:timers/promises"

// Presence-owned pruning preparation v1. Uniform fresh challenges avoid a
// first-activation cache: the native catalogue stays active across scope disposal.
export const READINESS_WAIT_MS = 5_000
const READINESS_POLL_MS = 100
export const READINESS_MAX_BYTES = 8_192
export const READINESS_MAX_PENDING = 32
const MAX_LEASES = 64
const MAX_RESPONSES = 64
// Per-Location reservations include crash residues; preserve foreign records.
const MAX_NAMESPACE_ENTRIES = 256
const UUID = /^[a-f\d]{8}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{12}$/
const leaseName = (name: string) => name.endsWith(".lease") && UUID.test(name.slice(0, -6))
type Request = { version: 1; nonce: string; lease: string; directory: string; expires: number }
type Ack = Request & { incarnation: string }
const requestKeys = "directory,expires,lease,nonce,version"

export function isReadinessDirectory(directory: unknown): directory is string {
  return typeof directory === "string" && directory.length > 0 && Buffer.byteLength(directory) <= 4_096
    && !directory.includes("\0") && (path.posix.isAbsolute(directory) || path.win32.isAbsolute(directory))
}

function request(value: unknown): value is Request {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false
  const v = value as Request
  return v.version === 1 && typeof v.nonce === "string" && UUID.test(v.nonce)
    && typeof v.lease === "string" && leaseName(v.lease)
    && isReadinessDirectory(v.directory)
    && Number.isSafeInteger(v.expires) && v.expires > Date.now() && v.expires <= Date.now() + READINESS_WAIT_MS
}

async function plainDirectory(directory: string, check: () => void) {
  check()
  const info = await fs.lstat(directory)
  check()
  if (!info.isDirectory() || info.isSymbolicLink()) throw new Error("Invalid readiness directory")
}

// Open bounded regular single-link files; pathname/handle identity also rejects
// a link swapped between lstat and fs.open (Windows has no portable O_NOFOLLOW).
async function read(file: string, check: () => void, incomplete?: () => void): Promise<unknown> {
  check()
  const before = await fs.lstat(file, { bigint: true }).catch(() => undefined)
  check()
  if (!before?.isFile() || before.isSymbolicLink() || before.nlink !== 1n || before.size > BigInt(READINESS_MAX_BYTES)) return
  const handle = await fs.open(file, "r").catch(() => undefined)
  if (!handle) { check(); return }
  try {
    check()
    const info = await handle.stat({ bigint: true })
    check()
    if (!info.isFile() || info.nlink !== 1n || info.ino !== before.ino || info.dev !== before.dev) return
    const buffer = Buffer.alloc(READINESS_MAX_BYTES + 1)
    const { bytesRead } = await handle.read(buffer, 0, buffer.length, 0)
    check()
    if (bytesRead > READINESS_MAX_BYTES) return
    try { return JSON.parse(buffer.toString("utf8", 0, bytesRead)) } catch { incomplete?.() }
  } finally { await handle.close() }
}

async function liveLease(file: string, check: () => void) {
  check()
  const info = await fs.lstat(file).catch(() => undefined)
  check()
  return Boolean(info?.isFile() && !info.isSymbolicLink() && info.nlink === 1
    && Date.now() - info.mtimeMs >= -1_000 && Date.now() - info.mtimeMs < 15_000)
}

async function names(directory: string, max: number, check: () => void) {
  check()
  const stream = await fs.opendir(directory).catch((error: NodeJS.ErrnoException) => {
    if (error.code !== "ENOENT") throw error
    return undefined
  })
  if (!stream) { check(); return [] }
  const result: string[] = []
  try {
    check()
    for (let i = 0; i <= max; i++) {
      check()
      const entry = await stream.read()
      check()
      if (!entry) return result
      result.push(entry.name)
    }
    throw new Error("Readiness directory exceeds limit")
  } finally { await stream.close() }
}

type OwnedFile = { file: string; handle: FileHandle }
function ignoreMissing(error: NodeJS.ErrnoException) {
  if (error.code !== "ENOENT" && error.code !== "ENOTDIR") throw error
  return undefined
}

async function stillOwned(owned: OwnedFile | undefined) {
  if (!owned) return false
  const expected = await owned.handle.stat({ bigint: true })
  const actual = await fs.lstat(owned.file, { bigint: true }).catch(ignoreMissing)
  return actual?.isFile() && !actual.isSymbolicLink() && actual.nlink === 1n
    && actual.dev === expected.dev && actual.ino === expected.ino
}

async function unlinkOwned(owned: OwnedFile) {
  if (await stillOwned(owned)) await fs.rm(owned.file, { force: true }).catch(ignoreMissing)
}

async function removeOwned(owned: OwnedFile) {
  try { await unlinkOwned(owned) }
  catch (error) {
    // A stranded claim consumes a slot. Retry once with a fresh identity check.
    if (owned.file.endsWith(".claim") && (error as NodeJS.ErrnoException).code === "EBUSY") {
      await delay(10)
      return await unlinkOwned(owned)
    }
    // Revoke a locked proof through our handle, never through a possibly replaced name.
    await owned.handle.truncate(0)
    throw error
  } finally { await owned.handle.close() }
}

async function createOwned(file: string, content: string, check: () => void): Promise<OwnedFile> {
  // EEXIST acquires nothing. Retain the handle, including across partial writes,
  // so a replacement at the same name never acquires our cleanup ownership.
  const owned = { file, handle: await fs.open(file, "wx") }
  try { check(); await fs.writeFile(owned.handle, content); return owned }
  catch (error) { await removeOwned(owned); throw error }
}

/** One owner per backend lease; close drains requests before removing the lease. */
export function ownReadiness(lease: string) {
  let closed = false
  const pending = new Set<Promise<unknown>>()
  const directory = `${lease}.prepare`
  let directoryIdentity: { dev: bigint; ino: bigint } | undefined
  return {
    prepare(location: string, signal: AbortSignal, assertCurrent: () => void, deadlineAt = Date.now() + READINESS_WAIT_MS): Promise<Ack> {
      const expires = Math.min(deadlineAt, Date.now() + READINESS_WAIT_MS)
      const check = () => {
        signal.throwIfAborted()
        if (closed) throw new Error("Readiness lease closed")
        if (Date.now() >= expires) throw new Error("Pruning Location readiness timed out or unsupported")
        assertCurrent()
      }
      check()
      if (pending.size >= READINESS_MAX_PENDING) throw new Error("Too many readiness requests")
      const run = (async () => {
        const value: Request = { version: 1, nonce: randomUUID(), lease: path.basename(lease), directory: location, expires }
        if (!request(value)) throw new Error("Invalid readiness Location")
        const content = JSON.stringify(value)
        if (Buffer.byteLength(content) > READINESS_MAX_BYTES) throw new Error("Readiness Location exceeds limit")
        const file = path.join(directory, `${value.nonce}.json`)
        const ackFile = path.join(directory, `${value.nonce}.ack`)
        let owned: OwnedFile | undefined
        try {
          check()
          await plainDirectory(path.dirname(lease), check)
          check()
          await fs.mkdir(directory).then(async () => { directoryIdentity = await fs.lstat(directory, { bigint: true }) })
            .catch((error: NodeJS.ErrnoException) => { if (error.code !== "EEXIST") throw error })
          check()
          await plainDirectory(directory, check)
          if (!await liveLease(lease, check)) throw new Error("Readiness lease expired")
          check()
          owned = await createOwned(file, content, check)
          check()
          while (true) {
            check()
            if (!await liveLease(lease, check)) throw new Error("Readiness lease expired")
            const ack = await read(ackFile, check) as Ack | undefined
            check()
            if (ack && Object.keys(ack).sort().join(",") === `${requestKeys},incarnation`.split(",").sort().join(",")
              && request(ack) && UUID.test(ack.incarnation)
              && Object.keys(value).every(key => ack[key as keyof Request] === value[key as keyof Request])) {
              const scope = await read(path.join(path.dirname(lease), `${ack.incarnation}.scope`), check) as Record<string, unknown> | undefined
              check()
              if (scope && Object.keys(scope).sort().join(",") === "directory,incarnation,version"
                && scope.version === 1 && scope.incarnation === ack.incarnation && scope.directory === location) return ack
            }
            check()
            if (Date.now() >= value.expires) throw new Error("Pruning Location readiness timed out or unsupported")
            await delay(READINESS_POLL_MS, undefined, { signal })
            check()
          }
        } finally {
          if (owned) await removeOwned(owned)
        }
      })()
      pending.add(run)
      void run.finally(() => pending.delete(run)).catch(() => {})
      return run
    },
    async close() {
      closed = true
      await Promise.allSettled([...pending])
      const actual = await fs.lstat(directory, { bigint: true }).catch(() => undefined)
      if (directoryIdentity && actual?.isDirectory() && !actual.isSymbolicLink()
        && actual.dev === directoryIdentity.dev && actual.ino === directoryIdentity.ino) {
        await fs.rmdir(directory).catch((error: NodeJS.ErrnoException) => {
          if (error.code !== "ENOENT" && error.code !== "ENOTEMPTY" && error.code !== "EEXIST") throw error
        })
      }
    },
  }
}

/** Acquired only after actual RPC registration; renewed for each scope incarnation. */
export function registeredReadiness(
  directory: string,
  location: string,
  current: () => void,
  wake?: (leases: ReadonlySet<string>) => void,
) {
  let incarnation: string
  // Presence includes leases from other backends and scopes from other Locations.
  // Bound only this Location's registrations; retain the root marker's wire path.
  const namespaces = path.join(directory, "readiness")
  const namespace = path.join(namespaces, createHash("sha256").update(location).digest("hex"))
  const responses = new Map<string, OwnedFile>()
  let published: OwnedFile | undefined
  let reservation: OwnedFile | undefined
  const rollbackReservation = async () => {
    if (!reservation) return
    // A busy claim stays owned until the next admission or close.
    await unlinkOwned(reservation)
    const claim = reservation
    reservation = undefined
    await claim.handle.close()
  }
  const releaseProof = async () => {
    const files = [published, reservation, ...responses.values()]
    published = reservation = undefined
    responses.clear()
    let failure: unknown
    for (const owned of files) {
      if (!owned) continue
      try { await removeOwned(owned) }
      catch (error) { failure ??= error }
    }
    if (failure) throw failure
  }
  let closed = false
  const check = () => { if (closed) throw new Error("Readiness scope closed"); current() }
  // An exclusive writer can keep the file open without another notification.
  // Keep deadlines only for incomplete files in the last bounded snapshot. Once
  // the challenge window passes, only external wakes and normal scans revisit them.
  let deadlines = new Map<string, number>()
  let retryTimer: ReturnType<typeof setTimeout> | undefined
  const retryLeases = new Set<string>()
  return {
    async reconcile(leases: readonly string[]) {
      check()
      // The backend can recreate the directory with the same lease between scans.
      if (published) {
        if (!await stillOwned(published) || !await stillOwned(reservation)) await releaseProof()
        check()
      }
      if (!published) {
        await rollbackReservation()
        await plainDirectory(directory, check)
        for (const folder of [namespaces, namespace]) {
          check()
          await fs.mkdir(folder).catch((error: NodeJS.ErrnoException) => { if (error.code !== "EEXIST") throw error })
          await plainDirectory(folder, check)
        }
        const entries = await names(namespace, MAX_NAMESPACE_ENTRIES, check)
        if (entries.length >= MAX_NAMESPACE_ENTRIES) throw new Error("Readiness namespace exceeds limit")
        incarnation = randomUUID()
        const marker = path.join(directory, `${incarnation}.scope`)
        reservation = await createOwned(path.join(namespace, `${incarnation}.claim`), "", check)
        try {
          // Concurrent followers validate their bounded Location before publishing proof.
          await names(namespace, MAX_NAMESPACE_ENTRIES, check)
          published = await createOwned(marker, JSON.stringify({ version: 1, directory: location, incarnation }), check)
        } catch (error) { await rollbackReservation(); throw error }
        check()
      }
      // Reclaim only our own responses whose request has gone; at most 64 held.
      for (const [file, owned] of responses) {
        check()
        const value = await read(file.slice(0, -4) + ".json", check)
        check()
        if (request(value)) continue
        // Keep the handle live on failure so the next pass can recheck ownership.
        await unlinkOwned(owned)
        responses.delete(file)
        await owned.handle.close()
        check()
      }
      if (leases.length > MAX_LEASES) throw new Error("Too many readiness leases")
      const plan: Array<{ ackFile: string; value: Request }> = []
      const incomplete = new Map<string, number>()
      const retry = new Set<string>()
      for (const lease of leases) {
        check()
        if (!leaseName(lease) || !await liveLease(path.join(directory, lease), check)) continue
        const requests = path.join(directory, `${lease}.prepare`)
        const info = await fs.lstat(requests).catch(() => undefined)
        check()
        if (!info) continue
        await plainDirectory(requests, check)
        const entries = await names(requests, READINESS_MAX_PENDING * 2, check)
        check()
        for (const entry of entries) {
          check()
          if (!entry.endsWith(".json") || !UUID.test(entry.slice(0, -5))) continue
          const file = path.join(requests, entry)
          const ackFile = file.slice(0, -5) + ".ack"
          if (responses.has(ackFile)) continue
          const value = await read(file, check, () => {
            const now = performance.now()
            const deadline = deadlines.get(file) ?? now + READINESS_WAIT_MS
            incomplete.set(file, deadline)
            if (now + READINESS_POLL_MS < deadline) retry.add(lease)
          })
          check()
          if (!request(value) || Object.keys(value).sort().join(",") !== requestKeys
            || value.nonce !== entry.slice(0, -5) || value.lease !== lease || value.directory !== location) continue
          if (!await liveLease(path.join(directory, lease), check)) continue
          check()
          if (!request(value)) continue
          if (responses.size + plan.length >= MAX_RESPONSES) throw new Error("Too many readiness responses")
          plan.push({ ackFile, value })
        }
      }
      // Validate the entire bounded snapshot before publishing consumable ACKs.
      for (const { ackFile, value } of plan) {
        check()
        if (!request(value) || !await liveLease(path.join(directory, value.lease), check)) continue
        check()
        // wx refuses a foreign or old scope's response rather than replacing it.
        try {
          responses.set(ackFile, await createOwned(ackFile, JSON.stringify({ ...value, incarnation }), check))
        } catch (error) { if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error }
        check()
      }
      deadlines = incomplete
      // Re-enter the follower's serial queue; never hold it while waiting for bytes.
      for (const lease of retry) if (retryLeases.size < MAX_LEASES) retryLeases.add(lease)
      if (wake && retryLeases.size && retryTimer === undefined) {
        retryTimer = setTimeout(() => {
          retryTimer = undefined
          const hints = new Set(retryLeases)
          retryLeases.clear()
          if (!closed) wake(hints)
        }, READINESS_POLL_MS)
      }
    },
    async close() {
      closed = true
      clearTimeout(retryTimer)
      // Caller serializes reconciliation and joins any admitted write first.
      await releaseProof()
    },
  }
}
