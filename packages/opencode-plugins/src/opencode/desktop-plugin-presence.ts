import fs from "node:fs/promises"
import { performance } from "node:perf_hooks"
import path from "node:path"
import { AGENTS_LEASE_MAX_BYTES, leaseAgentFiles, type AgentFiles } from "./extension-agents"
import { leaseRequests } from "./lease-request"
import { leaseRequestsMemory } from "./memory/activation"
import { registeredReadiness } from "./desktop-plugin-readiness"

export const PRESENCE_INTERVAL_MS = 2_000
export const PRESENCE_EXPIRY_MS = 15_000
// Written beside a backend lease once every follower of that presence directory
// in this native process has observed the lease while registered. The backend
// waits (bounded) for it before its first plugin RPC.
export const PRESENCE_READY_SUFFIX = ".ready"
const LEASE = /^[\da-f-]+\.lease$/

type Follower = { acknowledged: ReadonlySet<string> }
type Snapshot = {
  users: number
  checkedAt: number
  leases: readonly string[]
  pending?: Promise<readonly string[]>
  followers: Set<Follower>
  marked: Set<string>
}

// Each native Location loads each plugin, and the independently bundled plugins
// contain separate copies of this module. Share observations across those copies,
// not their registrations: execution-time backend authority remains unchanged.
// v2 observations carry lease names; older bundle copies keep their own v1 map.
const snapshotsKey = Symbol.for("codenomad.desktop-plugin-presence.snapshot.v2")
const processScope = globalThis as typeof globalThis & { [key: symbol]: Map<string, Snapshot> | undefined }
const snapshots = processScope[snapshotsKey] ??= new Map<string, Snapshot>()

function acquireSnapshot(directory: string) {
  let snapshot = snapshots.get(directory)
  if (!snapshot) {
    snapshot = { users: 0, checkedAt: Number.NEGATIVE_INFINITY, leases: [], followers: new Set(), marked: new Set() }
    snapshots.set(directory, snapshot)
  }
  const entry = snapshot
  entry.users++
  // Each handle owns only the marker writes it admits, even across bundle copies.
  const writes = new Set<Promise<void>>()
  return {
    read(): Promise<readonly string[]> {
      if (entry.pending) return entry.pending
      const checkedAt = performance.now()
      if (checkedAt - entry.checkedAt < PRESENCE_INTERVAL_MS) return Promise.resolve(entry.leases)
      entry.pending = activeLeases(directory).then(leases => {
        // Age from scan admission, not completion: a slow scan gets no extra TTL.
        entry.checkedAt = checkedAt
        entry.leases = leases
        return leases
      }).finally(() => { entry.pending = undefined })
      return entry.pending
    },
    join(follower: Follower) { entry.followers.add(follower) },
    leave(follower: Follower) { entry.followers.delete(follower) },
    // Marks each lease every follower has acknowledged; a failed write is retried
    // on a later reconciliation. A marker never implies a later re-registration.
    acknowledge() {
      const followers = [...entry.followers]
      for (const lease of entry.marked) if (!entry.leases.includes(lease)) entry.marked.delete(lease)
      for (const lease of entry.leases) {
        if (entry.marked.has(lease) || !followers.length || !followers.every(follower => follower.acknowledged.has(lease))) continue
        entry.marked.add(lease)
        const writing = fs.writeFile(path.join(directory, `${lease}${PRESENCE_READY_SUFFIX}`), "")
          .catch(() => { entry.marked.delete(lease) })
          .finally(() => { writes.delete(writing) })
        writes.add(writing)
      }
    },
    async drain() { await Promise.all(writes) },
    release() {
      if (--entry.users === 0 && snapshots.get(directory) === entry) snapshots.delete(directory)
    },
  }
}

async function activeLeases(directory: string, now = Date.now()): Promise<string[]> {
  const names = await fs.readdir(directory).catch(() => [])
  const active = await Promise.all(names.filter(name => LEASE.test(name)).map(async name => {
    const entry = await fs.stat(path.join(directory, name)).catch(() => undefined)
    return entry?.isFile() && now - entry.mtimeMs < PRESENCE_EXPIRY_MS ? name : undefined
  }))
  return active.filter((name): name is string => name !== undefined)
}

export async function hasPresence(directory: string, now = Date.now()): Promise<boolean> {
  return (await activeLeases(directory, now)).length > 0
}

// Feature requests and extension agents carried in lease content share one bounded
// per-directory scan per interval, while the presence snapshot above stays separate
// for cross-bundle readiness acknowledgement compatibility.
type LeaseState = { memory: boolean; automation: boolean; agents: AgentFiles }
type LeaseStateSnapshot = { users: number; checkedAt: number; state: LeaseState; pending?: Promise<LeaseState> }
const LEASE_STATE = Symbol.for("codenomad.desktop-plugin-presence.lease-state.v1")
const leaseStateScope = globalThis as typeof globalThis & { [LEASE_STATE]?: Map<string, LeaseStateSnapshot> }
const EMPTY_LEASE_STATE: LeaseState = { memory: false, automation: false, agents: {} }

function acquireLeaseState(directory: string) {
  const snapshots = leaseStateScope[LEASE_STATE] ??= new Map<string, LeaseStateSnapshot>()
  let snapshot = snapshots.get(directory)
  if (!snapshot) {
    snapshot = { users: 0, checkedAt: Number.NEGATIVE_INFINITY, state: EMPTY_LEASE_STATE }
    snapshots.set(directory, snapshot)
  }
  const entry = snapshot
  entry.users++
  return {
    read(): Promise<LeaseState> {
      if (entry.pending) return entry.pending
      const checkedAt = performance.now()
      if (checkedAt - entry.checkedAt < PRESENCE_INTERVAL_MS) return Promise.resolve(entry.state)
      entry.pending = readLeaseState(directory).then(state => {
        entry.checkedAt = checkedAt
        entry.state = state
        return state
      }).finally(() => { entry.pending = undefined })
      return entry.pending
    },
    release() {
      if (--entry.users === 0 && snapshots.get(directory) === entry) snapshots.delete(directory)
    },
  }
}

// Bounded read: an unreadable, non-regular or oversized lease carries nothing.
async function readBoundedLeaseFile(file: string): Promise<string | undefined> {
  const handle = await fs.open(file, "r").catch(() => undefined)
  if (!handle) return undefined
  try {
    const stat = await handle.stat()
    if (!stat.isFile() || stat.size <= 0 || stat.size > AGENTS_LEASE_MAX_BYTES) return undefined
    const chunks: Buffer[] = []
    let total = 0
    while (total <= AGENTS_LEASE_MAX_BYTES) {
      const size = Math.min(AGENTS_LEASE_MAX_BYTES + 1 - total, Math.max(stat.size + 1 - total, 4096), 64 * 1024)
      const chunk = Buffer.allocUnsafe(size)
      const { bytesRead } = await handle.read(chunk, 0, chunk.length, total)
      if (bytesRead === 0) break
      total += bytesRead
      if (total > AGENTS_LEASE_MAX_BYTES) return undefined
      chunks.push(chunk.subarray(0, bytesRead))
    }
    if (total === 0) return undefined
    return (chunks.length === 1 ? chunks[0] : Buffer.concat(chunks, total)).toString("utf8")
  } catch {
    return undefined
  } finally {
    await handle.close().catch(() => {})
  }
}

// Live leases in name order; the first file of a path wins for extension agents.
async function readLeaseState(directory: string, now = Date.now()): Promise<LeaseState> {
  const names = (await fs.readdir(directory).catch(() => [])).filter(name => LEASE.test(name)).sort()
  const contents = await Promise.all(names.map(async name => {
    const file = path.join(directory, name)
    const entry = await fs.stat(file).catch(() => undefined)
    if (!entry?.isFile() || now - entry.mtimeMs >= PRESENCE_EXPIRY_MS || entry.size <= 0 || entry.size > AGENTS_LEASE_MAX_BYTES) {
      return undefined
    }
    return readBoundedLeaseFile(file)
  }))
  let memory = false
  let automation = false
  const agents: Record<string, string> = {}
  for (const content of contents) {
    if (content === undefined) continue
    if (!memory && leaseRequestsMemory(content)) memory = true
    if (!automation && leaseRequests(content, "automation")) automation = true
    for (const [file, text] of Object.entries(leaseAgentFiles(content))) agents[file] ??= text
  }
  return { memory, automation, agents }
}

function observeFlag(flag: "memory" | "automation", directory: string | readonly string[]) {
  const readers = [...new Set(typeof directory === "string" ? [directory] : directory)].map(acquireLeaseState)
  let released = false
  return {
    read: async () => (await Promise.all(readers.map(reader => reader.read()))).some(state => state[flag]),
    release() {
      if (released) return
      released = true
      readers.forEach(reader => reader.release())
    },
  }
}

/**
 * Whether any live lease of these memory presence directories requests agent memory, from the
 * shared per-process observation. `read` reuses a scan younger than one interval.
 */
export const observeMemoryRequest = (directory: string | readonly string[]) => observeFlag("memory", directory)

/**
 * Whether any live lease of these presence directories requests desktop automation, from the
 * shared per-process observation. `read` reuses a scan younger than one interval.
 */
export const observeAutomationRequest = (directory: string | readonly string[]) => observeFlag("automation", directory)

/** The agent and skill files every live lease of these directories carries, merged in order. */
export function observeAgentsRequest(directory: string | readonly string[]) {
  const readers = [...new Set(typeof directory === "string" ? [directory] : directory)].map(acquireLeaseState)
  let released = false
  return {
    read: async (): Promise<AgentFiles> => {
      const files: Record<string, string> = {}
      for (const observed of await Promise.all(readers.map(reader => reader.read()))) {
        for (const [file, text] of Object.entries(observed.agents)) files[file] ??= text
      }
      return files
    },
    release() {
      if (released) return
      released = true
      readers.forEach(reader => reader.release())
    },
  }
}

// Serial reconciliation prevents overlapping setup/dispose and resurrection on unload.
// `registerWithoutPresence` is read on every pass and must stay cheap; the returned
// stop function carries `reconcile` for a caller that cannot wait for the next pass.
export async function followPresence(
  directory: string | readonly string[],
  register: () => Promise<() => void | Promise<void>>,
  onError: (error: unknown) => void = console.error,
  retainWithoutPresence: () => Promise<boolean> = async () => false,
  readinessLocation?: string,
  registerWithoutPresence: () => boolean = () => false,
) {
  const directories = [...new Set(typeof directory === "string" ? [directory] : directory)]
  const readers = directories.map(acquireSnapshot)
  // The first directory is the current backend namespace; older ones are read-only.
  const primary = readers[0]
  const follower: Follower = { acknowledged: new Set() }
  primary?.join(follower)
  let dispose: (() => void | Promise<void>) | undefined
  let stopped = false
  let pending: Promise<void> | undefined
  let cleanup: Promise<void> | undefined
  let released = false
  let readiness: ReturnType<typeof registeredReadiness> | undefined
  const reconcile = () => {
    if (pending) return pending
    pending = (async () => {
      const observed = stopped ? [] : await Promise.all(readers.map(reader => reader.read()))
      const active = !stopped && observed.some(leases => leases.length > 0)
      if ((active || registerWithoutPresence()) && !dispose && !stopped) {
        dispose = await register()
        if (readinessLocation && directories[0]) readiness = registeredReadiness(directories[0], readinessLocation, () => {
          if (stopped || !dispose) throw new Error("Pruning readiness scope disposed")
        })
      }
      if (dispose && (stopped || (!active && !await retainWithoutPresence() && !registerWithoutPresence()))) {
        await readiness?.close()
        readiness = undefined
        await dispose()
        dispose = undefined
      }
      if (!stopped && dispose) await readiness?.reconcile(observed[0] ?? [])
      follower.acknowledged = new Set(dispose ? observed[0] : [])
      // Outside the serialized reconciliation: marker IO must not delay or
      // swallow the next presence check.
      if (!stopped) primary?.acknowledge()
    })().finally(() => { pending = undefined })
    return pending
  }
  const releaseReaders = () => {
    if (released) return
    released = true
    primary?.leave(follower)
    readers.forEach(reader => reader.release())
  }
  try {
    await reconcile()
  } catch (error) {
    try { await readiness?.close(); await dispose?.() }
    finally { releaseReaders() }
    throw error
  }
  const timer = setInterval(() => void reconcile().catch(onError), PRESENCE_INTERVAL_MS)
  timer.unref?.()
  const stop = () => cleanup ??= (async () => {
    stopped = true
    clearInterval(timer)
    try {
      await pending?.catch(onError)
      await reconcile()
    } finally {
      await primary?.drain()
      releaseReaders()
    }
  })().catch(error => {
    cleanup = undefined
    throw error
  })
  return Object.assign(stop, { reconcile })
}
