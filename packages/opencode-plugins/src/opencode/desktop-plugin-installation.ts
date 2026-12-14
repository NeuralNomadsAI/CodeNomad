import { createHash, randomUUID } from "node:crypto"
import fs from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { pathToFileURL } from "node:url"
import { PRESENCE_INTERVAL_MS, PRESENCE_READY_SUFFIX } from "./desktop-plugin-presence"

// Two presence checks plus a scan. Paid in full only when no marker can come:
// no Location loaded yet, or pre-marker plugin copies still loaded after an upgrade.
export const PRESENCE_READY_WAIT_MS = 5_000
const PRESENCE_READY_POLL_MS = 100
import { isLegacyAutomationPlugin } from "./automation-plugin"
import { type DesktopPluginNativePath } from "./desktop-plugin-wsl-paths"
import { installDesktopPluginArtifact } from "./desktop-plugin-artifact"
import { MAX_MANAGED_ENTRY_BYTES, parseManagedDesktopPluginEntry } from "./desktop-plugin-managed"
import { watchedPluginStorage } from "./desktop-plugin-paths"
import { ownReadiness } from "./desktop-plugin-readiness"

export interface DesktopPluginPaths {
  config: string
  data: string
  // WSL entries use Linux paths; filesystem I/O uses translated drive/UNC paths.
  nativeData?: string
  resolveNativePath?: (directory: string, assertCurrent: () => void) => Promise<DesktopPluginNativePath>
}
export type DesktopPluginFeature = "codenomad" | "session-pruning" | "automation" | "missions" | "memory"

// Only parse our exact generated entry shape. Older backend leases remain
// readable during migration, but new heartbeats must leave the watched root.
async function managedStorage(feature: DesktopPluginFeature, existing: string | undefined, marker: string, paths: DesktopPluginPaths, assertCurrent: () => void) {
  if (!existing?.startsWith(marker)) return undefined
  const { nativeDirectory, presenceDirectories } = parseManagedDesktopPluginEntry(feature, existing, paths.nativeData ? path.posix : path)!
  if (!paths.nativeData) return { directory: nativeDirectory, nativeDirectory, presenceDirectories: presenceDirectories as string[] }
  if (!paths.resolveNativePath) throw new Error("Missing managed WSL plugin path resolver")
  const resolved = await paths.resolveNativePath(nativeDirectory, assertCurrent)
  return { directory: resolved.host, nativeDirectory, presenceDirectories: presenceDirectories as string[] }
}

// Atomic replacement: readers see the previous or the next content, never a partial one.
// The temporary name never matches the lease pattern that presence scans.
async function writeLease(lease: string, content: string) {
  const temporary = `${lease}.${randomUUID()}.tmp`
  try {
    await fs.writeFile(temporary, content, { flag: "wx" })
    await fs.rename(temporary, lease)
  } finally { await fs.rm(temporary, { force: true }) }
}

/**
 * `leaseContent` is the backend's current lease state (empty when it requests
 * nothing). The lease is created with it and rewritten only when it changes:
 * at `sync()`, else at the next heartbeat, which also retries a failed write.
 */
export async function installDesktopPluginPresence(
  feature: DesktopPluginFeature,
  bundle: Uint8Array,
  paths: DesktopPluginPaths,
  assertCurrent: () => void = () => {},
  leaseContent: () => string = () => "",
) {
  assertCurrent()
  const marker = `// Managed by CodeNomad: ${feature.replaceAll("-", " ")} lifecycle v1\n`
  const hash = createHash("sha256").update(bundle).digest("hex")
  const entry = path.join(paths.config, "plugins", feature === "codenomad" ? "codenomad.ts" : `codenomad-${feature}.ts`)
  const existing = await fs.readFile(entry, "utf8").catch((error: NodeJS.ErrnoException) => {
    if (error.code !== "ENOENT") throw error
    return undefined
  })
  assertCurrent()
  if (existing !== undefined && !existing.startsWith(marker)
    && !(feature === "automation" && isLegacyAutomationPlugin(existing))) {
    throw new Error(`Existing plugin entry is not managed by CodeNomad: ${entry}`)
  }
  const storage = await managedStorage(feature, existing, marker, paths, assertCurrent)
  assertCurrent()
  const watched = (directory: string) => watchedPluginStorage(paths.config, directory, path.join(directory, "presence"))
  const retainStorage = storage && !await watched(storage.directory)
  const directory = retainStorage ? storage.directory : path.join(paths.data, feature)
  const nativeDirectory = retainStorage ? storage.nativeDirectory : (paths.nativeData ? path.posix.join(paths.nativeData, feature) : directory)
  const leases = path.join(directory, "presence")
  if (!retainStorage && await watched(directory)) {
    throw new Error("OpenCode plugin storage must stay outside the discovery root")
  }
  assertCurrent()
  const nativeLeases = paths.nativeData ? path.posix.join(nativeDirectory, "presence") : leases
  const plugin = path.join(directory, `${hash}.mjs`)
  const pluginUrl = paths.nativeData
    ? pathToFileURL(`${nativeDirectory}/${hash}.mjs`, { windows: false }).href
    : pathToFileURL(plugin).href
  const presenceDirectories = [...new Set([nativeLeases, ...(storage?.presenceDirectories ?? [])])]
  const exportName = feature === "missions" ? "missionsPlugin" : "desktopPlugin"
  const source = `${marker}import { ${exportName} } from ${JSON.stringify(pluginUrl)}\nexport default ${exportName}(${JSON.stringify(presenceDirectories.length === 1 ? nativeLeases : presenceDirectories)})\n`
  // Validate the merged paths before creating a lease; never drop an older reader to make room.
  if (Buffer.byteLength(source) > MAX_MANAGED_ENTRY_BYTES) throw new Error("Managed CodeNomad plugin entry exceeds size limit")
  if (!parseManagedDesktopPluginEntry(feature, source, paths.nativeData ? path.posix : path)) {
    throw new Error("Invalid managed CodeNomad plugin entry")
  }
  await fs.mkdir(leases, { recursive: true })
  assertCurrent()
  await fs.mkdir(path.dirname(entry), { recursive: true })
  assertCurrent()
  // Immutable, content-addressed payloads keep running instances independent of upgrades.
  const assertRuntimePath = await installDesktopPluginArtifact(plugin, bundle, hash, assertCurrent)
  assertCurrent()
  await assertRuntimePath()
  assertCurrent()
  const lease = path.join(leases, `${randomUUID()}.lease`)
  const readiness = ownReadiness(lease)
  let written = leaseContent()
  try {
    await writeLease(lease, written)
    assertCurrent()
    if (existing !== source) {
      const temporary = `${entry}.${randomUUID()}.tmp`
      try {
        await fs.writeFile(temporary, source)
        assertCurrent()
        await assertRuntimePath()
        assertCurrent()
        await fs.rename(temporary, entry)
      } finally { await fs.rm(temporary, { force: true }) }
    }
    assertCurrent()
  } catch (error) {
    await fs.rm(lease, { force: true })
    throw error
  }
  let pending = Promise.resolve()
  let disposed = false
  // Serialized with the heartbeat and disposal, so a rewrite never resurrects a removed lease.
  const sync = (renew: boolean) => pending = pending.then(async () => {
    if (disposed) return
    const content = leaseContent()
    if (content !== written) {
      await writeLease(lease, content)
      written = content
    } else if (renew) {
      const now = new Date()
      await fs.utimes(lease, now, now)
    }
  }).catch(() => {})
  const timer = setInterval(() => { void sync(true) }, PRESENCE_INTERVAL_MS)
  timer.unref()
  // Plugins register at their next presence check; the marker confirms every
  // follower in the daemon process has observed this lease while registered.
  // Bounded: an older plugin without markers only delays the first RPC.
  const readyMarker = `${lease}${PRESENCE_READY_SUFFIX}`
  const readyStop = new AbortController()
  const ready = (async () => {
    for (const deadline = Date.now() + PRESENCE_READY_WAIT_MS; !disposed && Date.now() < deadline;) {
      if (await fs.stat(readyMarker).then(() => true, () => false)) return true
      await delay(PRESENCE_READY_POLL_MS, undefined, { ref: false, signal: readyStop.signal })
        .catch(error => { if (!readyStop.signal.aborted) throw error })
    }
    return false
  })()
  return Object.assign(async () => {
    disposed = true
    readyStop.abort()
    clearInterval(timer)
    await readiness.close()
    await ready
    await pending
    await fs.rm(lease, { force: true })
    await fs.rm(readyMarker, { force: true })
  }, { ready, sync: () => sync(false), prepare: readiness.prepare })
}
