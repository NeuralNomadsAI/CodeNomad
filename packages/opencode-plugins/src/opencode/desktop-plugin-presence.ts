import fsSync from "node:fs"
import fs from "node:fs/promises"
import { performance } from "node:perf_hooks"
import path from "node:path"
import { fileURLToPath } from "node:url"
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
const PREPARE_LEASE = /^([\da-f-]+\.lease)\.prepare(?:\/|$)/
const SHA256_HEX = /^[0-9a-f]{64}$/
const BUNDLE_FILENAME_SHA256 = /^([0-9a-f]{64})\.mjs$/
const WATCH_RECURSIVE = process.platform === "win32" || process.platform === "darwin"

/** Returns the 64-char lowercase SHA-256 digest when loaded from `<sha256>.mjs`. */
export function bundleSha256FromModuleUrl(moduleUrl: string): string | undefined {
  try {
    const file = moduleUrl.startsWith("file:") ? fileURLToPath(moduleUrl) : moduleUrl
    const match = BUNDLE_FILENAME_SHA256.exec(path.basename(file))
    return match?.[1]
  } catch {
    return undefined
  }
}

type Follower = { acknowledged: ReadonlySet<string>; sha256?: string }
type ReadinessWake = (leaseHints?: ReadonlySet<string>) => void
type Snapshot = {
  users: number
  checkedAt: number
  leases: readonly string[]
  pending?: Promise<readonly string[]>
  followers: Set<Follower>
  marked: Set<string>
  markedPayload?: Map<string, string>
  readinessWakes?: Set<ReadinessWake>
  rootWatcher?: fsSync.FSWatcher
  prepareWatchers?: Map<string, fsSync.FSWatcher>
  wakeTimer?: ReturnType<typeof setImmediate>
  pendingLeaseHints?: Set<string>
}

function classifyWatchEvent(filename: string | Buffer | null | undefined, parentLease?: string): { relevant: boolean; lease?: string } {
  if (filename == null) return { relevant: true, lease: parentLease }
  const normalized = String(filename).replaceAll("\\", "/")
  if (!normalized) return { relevant: true, lease: parentLease }
  if (parentLease) {
    return { relevant: normalized.endsWith(".json"), lease: parentLease }
  }
  const match = PREPARE_LEASE.exec(normalized)
  if (!match) return { relevant: false }
  // React to new `.prepare` folders and `.json` challenge requests only; ignore `.ack`/`.scope` writes.
  if (normalized === `${match[1]}.prepare` || normalized.endsWith(".json")) {
    return { relevant: true, lease: match[1] }
  }
  return { relevant: false }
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
  const closePrepareWatchers = () => {
    if (!entry.prepareWatchers) return
    for (const watcher of entry.prepareWatchers.values()) {
      try { watcher.close() } catch {}
    }
    entry.prepareWatchers.clear()
  }
  const closeWatchers = () => {
    if (entry.wakeTimer !== undefined) {
      clearImmediate(entry.wakeTimer)
      entry.wakeTimer = undefined
    }
    entry.pendingLeaseHints?.clear()
    if (entry.rootWatcher) {
      try { entry.rootWatcher.close() } catch {}
      entry.rootWatcher = undefined
    }
    closePrepareWatchers()
  }
  const scheduleWake = (leaseHint?: string) => {
    if (!entry.readinessWakes?.size) return
    if (leaseHint) (entry.pendingLeaseHints ??= new Set()).add(leaseHint)
    if (entry.wakeTimer !== undefined) return
    // Keep this one turn referenced: a lost wake would also swallow every coalesced hint.
    entry.wakeTimer = setImmediate(() => {
      entry.wakeTimer = undefined
      const hints = entry.pendingLeaseHints && entry.pendingLeaseHints.size > 0
        ? new Set(entry.pendingLeaseHints)
        : undefined
      entry.pendingLeaseHints?.clear()
      for (const wake of [...(entry.readinessWakes ?? [])]) wake(hints)
    })
  }
  const watchPrepareDir = (lease: string) => {
    if (WATCH_RECURSIVE || !entry.readinessWakes?.size || !LEASE.test(lease)) return
    const map = entry.prepareWatchers ??= new Map()
    if (map.has(lease)) return
    const target = path.join(directory, `${lease}.prepare`)
    try {
      const watcher = fsSync.watch(target, { persistent: false }, (_event, filename) => {
        const classified = classifyWatchEvent(filename, lease)
        if (classified.relevant) scheduleWake(classified.lease)
      })
      watcher.unref?.()
      watcher.on("error", () => {
        if (map.get(lease) === watcher) map.delete(lease)
        try { watcher.close() } catch {}
      })
      map.set(lease, watcher)
    } catch {}
  }
  const ensureRootWatcher = () => {
    if (!entry.readinessWakes?.size) {
      closeWatchers()
      return
    }
    if (entry.rootWatcher) return
    try {
      const watcher = fsSync.watch(directory, WATCH_RECURSIVE ? { recursive: true, persistent: false } : { persistent: false }, (_event, filename) => {
        const classified = classifyWatchEvent(filename)
        if (!classified.relevant) return
        if (!WATCH_RECURSIVE && classified.lease) watchPrepareDir(classified.lease)
        scheduleWake(classified.lease)
      })
      watcher.unref?.()
      watcher.on("error", () => {
        if (entry.rootWatcher === watcher) entry.rootWatcher = undefined
        try { watcher.close() } catch {}
      })
      entry.rootWatcher = watcher
    } catch {}
  }
  const prunePrepareWatchers = (freshLeases: readonly string[]) => {
    if (WATCH_RECURSIVE || !entry.prepareWatchers) return
    const active = new Set(freshLeases)
    for (const [lease, watcher] of entry.prepareWatchers) {
      if (!active.has(lease)) {
        try { watcher.close() } catch {}
        entry.prepareWatchers.delete(lease)
      }
    }
  }
  const syncPrepareWatchers = (leases: readonly string[]) => {
    if (!entry.readinessWakes?.size) return
    ensureRootWatcher()
    if (WATCH_RECURSIVE) return
    for (const lease of leases) watchPrepareDir(lease)
  }
  return {
    read(): Promise<readonly string[]> {
      if (entry.pending) return entry.pending
      const checkedAt = performance.now()
      if (checkedAt - entry.checkedAt < PRESENCE_INTERVAL_MS) return Promise.resolve(entry.leases)
      entry.pending = activeLeases(directory).then(leases => {
        // Age from scan admission, not completion: a slow scan gets no extra TTL.
        entry.checkedAt = checkedAt
        entry.leases = leases
        prunePrepareWatchers(leases)
        return leases
      }).finally(() => { entry.pending = undefined })
      return entry.pending
    },
    join(follower: Follower) { entry.followers.add(follower) },
    leave(follower: Follower) { entry.followers.delete(follower) },
    watchReadiness(wake: ReadinessWake) {
      const wakes = entry.readinessWakes ??= new Set()
      wakes.add(wake)
      ensureRootWatcher()
      return () => {
        wakes.delete(wake)
        if (wakes.size === 0) closeWatchers()
      }
    },
    syncReadinessWatchers(leases: readonly string[]) { syncPrepareWatchers(leases) },
    // Marks each lease every follower has acknowledged; a failed write is retried
    // on a later reconciliation. A marker never implies a later re-registration.
    acknowledge() {
      const followers = [...entry.followers]
      const markedPayload = entry.markedPayload ??= new Map<string, string>()
      for (const lease of entry.marked) if (!entry.leases.includes(lease)) entry.marked.delete(lease)
      for (const lease of markedPayload.keys()) if (!entry.leases.includes(lease)) markedPayload.delete(lease)
      if (!followers.length) return
      const digests = followers.map(follower => follower.sha256)
      let payload = ""
      if (digests.some(digest => digest !== undefined)) {
        const first = digests[0]
        if (!first || !digests.every(digest => digest === first)) return
        payload = JSON.stringify({ version: 1, sha256: first })
      }
      for (const lease of entry.leases) {
        if (!followers.every(follower => follower.acknowledged.has(lease))) continue
        if (payload ? markedPayload.get(lease) === payload : entry.marked.has(lease)) continue
        entry.marked.add(lease)
        if (payload) markedPayload.set(lease, payload)
        const revert = () => {
          if (payload) {
            if (markedPayload.get(lease) === payload) {
              markedPayload.delete(lease)
              entry.marked.delete(lease)
            }
          } else {
            entry.marked.delete(lease)
          }
        }
        // Registration can outlive the lease in the shared scan.
        const file = path.join(directory, lease)
        const writing = fs.stat(file).then(info => {
          if (isLiveLease(info)) return fs.writeFile(`${file}${PRESENCE_READY_SUFFIX}`, payload)
          revert()
        })
          .catch(() => { revert() })
          .finally(() => { writes.delete(writing) })
        writes.add(writing)
      }
    },
    async drain() { await Promise.all(writes) },
    release() {
      if (--entry.users === 0 && snapshots.get(directory) === entry) {
        closeWatchers()
        snapshots.delete(directory)
      }
    },
  }
}

function isLiveLease(info: fsSync.Stats, now = Date.now()) {
  const age = now - info.mtimeMs
  return info.isFile() && age >= -1_000 && age < PRESENCE_EXPIRY_MS
}

async function activeLeases(directory: string, now = Date.now()): Promise<string[]> {
  const names = await fs.readdir(directory).catch(() => [])
  const active = await Promise.all(names.filter(name => LEASE.test(name)).map(async name => {
    const entry = await fs.stat(path.join(directory, name)).catch(() => undefined)
    return entry && isLiveLease(entry, now) ? name : undefined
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
    if (!isLiveLease(stat) || stat.size <= 0 || stat.size > AGENTS_LEASE_MAX_BYTES) return undefined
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
    if (!entry || !isLiveLease(entry, now) || entry.size <= 0 || entry.size > AGENTS_LEASE_MAX_BYTES) {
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
  bundleSha256?: string,
) {
  const directories = [...new Set(typeof directory === "string" ? [directory] : directory)]
  const readers = directories.map(acquireSnapshot)
  // The first directory is the current backend namespace; older ones are read-only.
  const primary = readers[0]
  const sha256 = bundleSha256 && SHA256_HEX.test(bundleSha256) ? bundleSha256 : undefined
  const follower: Follower = { acknowledged: new Set(), ...(sha256 ? { sha256 } : {}) }
  primary?.join(follower)
  let dispose: (() => void | Promise<void>) | undefined
  let stopped = false
  let started = false
  let pending: Promise<void> | undefined
  let pendingKind: "full" | "readiness" | undefined
  let cleanup: Promise<void> | undefined
  let released = false
  let readiness: ReturnType<typeof registeredReadiness> | undefined
  let lastPrimaryLeases: readonly string[] = []
  let readinessDirty = false
  let fullReconcileDirty = false
  let nextFullReconcile: Promise<void> | undefined
  const pendingHints = new Set<string>()
  let unwatchReadiness: (() => void) | undefined
  const runTrailing = () => {
    if (stopped || !started) return
    if (fullReconcileDirty) {
      if (nextFullReconcile) return
      fullReconcileDirty = false
      readinessDirty = false
      void reconcile().catch(onError)
      return
    }
    if (readinessDirty) {
      readinessDirty = false
      reconcileReadiness()
    }
  }
  const reconcileReadiness = (hints?: ReadonlySet<string>) => {
    if (stopped) return
    if (hints) for (const hint of hints) pendingHints.add(hint)
    if (!started || pending) {
      readinessDirty = true
      return
    }
    if (!dispose || !readiness) {
      pendingHints.clear()
      void reconcile().catch(onError)
      return
    }
    const leases = pendingHints.size > 0
      ? [...new Set([...lastPrimaryLeases, ...pendingHints])]
      : lastPrimaryLeases
    pendingHints.clear()
    if (leases.length === 0) return
    primary?.syncReadinessWatchers(leases)
    pendingKind = "readiness"
    pending = (async () => {
      if (!stopped && Boolean(dispose) && readiness) await readiness.reconcile(leases)
    })().catch(error => {
      if (!stopped) onError(error)
    }).finally(() => {
      pending = undefined
      pendingKind = undefined
      runTrailing()
    })
  }
  let disposing = false
  const unregister = async () => {
    disposing = true
    follower.acknowledged = new Set()
    try { await readiness?.close() }
    finally {
      readiness = undefined
      await dispose?.()
      dispose = undefined
      disposing = false
    }
  }
  const reconcile = (): Promise<void> => {
    if (pending) {
      if (pendingKind === "full") return pending
      // A readiness-only pass is running; wait for it and run (or join) a full pass.
      fullReconcileDirty = true
      return nextFullReconcile ??= pending.catch(() => {}).then(() => {
        nextFullReconcile = undefined
        if (pending && pendingKind === "full") return pending
        return reconcile()
      })
    }
    fullReconcileDirty = false
    readinessDirty = false
    pendingKind = "full"
    pending = (async () => {
      const observed = stopped ? [] : await Promise.all(readers.map(reader => reader.read()))
      lastPrimaryLeases = observed[0] ?? []
      const active = !stopped && observed.some(leases => leases.length > 0)
      // Finish a failed disposal before accepting a returning lease.
      if (disposing) await unregister()
      if ((active || registerWithoutPresence()) && !dispose && !stopped) {
        dispose = await register()
        if (readinessLocation && directories[0]) readiness = registeredReadiness(directories[0], readinessLocation, () => {
          if (stopped || !dispose) throw new Error("Pruning readiness scope disposed")
        }, reconcileReadiness)
      }
      if (dispose && (stopped || (!active && !await retainWithoutPresence() && !registerWithoutPresence()))) {
        await unregister()
      }
      if (!stopped && dispose && readiness) {
        primary?.syncReadinessWatchers(lastPrimaryLeases)
        await readiness.reconcile(lastPrimaryLeases)
      }
      follower.acknowledged = new Set(dispose ? observed[0] : [])
      // Outside the serialized reconciliation: marker IO must not delay or
      // swallow the next presence check.
      if (!stopped) primary?.acknowledge()
    })().finally(() => {
      pending = undefined
      pendingKind = undefined
      runTrailing()
    })
    return pending
  }
  const releaseReaders = () => {
    if (released) return
    released = true
    unwatchReadiness?.()
    unwatchReadiness = undefined
    primary?.leave(follower)
    readers.forEach(reader => reader.release())
  }
  try {
    // Subscribe before the first scan, but replay queued wakes only after successful startup.
    if (readinessLocation && primary) unwatchReadiness = primary.watchReadiness(reconcileReadiness)
    await reconcile()
  } catch (error) {
    stopped = true
    readinessDirty = false
    fullReconcileDirty = false
    try { await unregister() }
    finally { releaseReaders() }
    throw error
  }
  started = true
  runTrailing()
  const timer = setInterval(() => void reconcile().catch(onError), PRESENCE_INTERVAL_MS)
  timer.unref?.()
  const stop = () => cleanup ??= (async () => {
    stopped = true
    readinessDirty = false
    fullReconcileDirty = false
    clearInterval(timer)
    unwatchReadiness?.()
    unwatchReadiness = undefined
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
