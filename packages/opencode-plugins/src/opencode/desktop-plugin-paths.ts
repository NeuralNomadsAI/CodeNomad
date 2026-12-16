import path from "node:path"
import fs from "node:fs/promises"
import { createHash } from "node:crypto"
import type { ServiceConnection } from "../workspaces/opencode-service"
import type { ServiceLaunchSpec } from "../workspaces/spawn"
import type { DesktopPluginPaths } from "./desktop-plugin-installation"
import { assertNativePluginPath, resolveDesktopPluginWslPath, type WslPathExecutor } from "./desktop-plugin-wsl-paths"

// Resolve aliases before comparing depth: the namespace or its lease directory
// may not exist yet, and a junction can change the number of parent components.
async function physicalPath(directory: string): Promise<string> {
  try { return await fs.realpath(directory) }
  catch (error) {
    const parent = path.dirname(directory)
    if ((error as NodeJS.ErrnoException).code !== "ENOENT" || parent === directory) throw error
    return path.join(await physicalPath(parent), path.basename(directory))
  }
}

async function directoryIdentity(dir: string) {
  try { return await fs.stat(dir, { bigint: true }) }
  catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error
  }
}

async function sameDirectory(root: string, ancestor: string): Promise<boolean> {
  if (root === ancestor) return true
  const [watched, candidate] = await Promise.all([directoryIdentity(root), directoryIdentity(ancestor)])
  if (watched && candidate) return watched.dev === candidate.dev && watched.ino === candidate.ino
  if (watched || candidate) return false
  // Uppercase missing components to avoid context-dependent lowercase mappings.
  if (path.dirname(root) === root || path.basename(root).toUpperCase() !== path.basename(ancestor).toUpperCase()) return false
  return sameDirectory(path.dirname(root), path.dirname(ancestor))
}

export async function watchedPluginStorage(config: string, ...directories: string[]): Promise<boolean> {
  const [root, ...targets] = await Promise.all([config, ...directories].map(physicalPath))
  if (path.dirname(root) === root) throw new Error("OpenCode discovery root has no unwatched parent")
  const depth = root.split(path.sep).length
  const ancestors = new Set(targets.map(target => target.split(path.sep).slice(0, depth).join(path.sep)))
  for (const ancestor of ancestors) if (await sameDirectory(root, ancestor)) return true
  return false
}

// Native config.get returns discovery sources in precedence order. The first
// directory is the global discovery root, including OPENCODE_CONFIG_DIR when
// set in the *running daemon*. CLI debug paths describes the caller instead.
export async function resolveDesktopPluginPaths(
  connection: Pick<ServiceConnection, "client" | "assertCurrent">,
  launch: ServiceLaunchSpec,
  deadlineAt = Date.now() + 15_000,
  executeWslPath?: WslPathExecutor,
): Promise<DesktopPluginPaths> {
  if (deadlineAt <= Date.now()) throw new Error("Desktop plugin path resolution timed out")
  const entries: unknown = await connection.client.config.get(undefined, {
    signal: AbortSignal.timeout(Math.max(1, deadlineAt - Date.now())),
  })
  connection.assertCurrent()
  if (deadlineAt <= Date.now()) throw new Error("Desktop plugin path resolution timed out")
  const directory = Array.isArray(entries)
    ? entries.find(entry => entry?.type === "directory")?.path
    : undefined
  const paths = launch.kind === "wsl" || launch.platform !== "win32" ? path.posix : path.win32
  if (typeof directory !== "string" || !paths.isAbsolute(directory) || directory.includes("\0")) {
    throw new Error("Connected OpenCode daemon did not report an absolute global plugin discovery directory")
  }
  if (launch.kind === "wsl") assertNativePluginPath(directory)
  let config = paths.normalize(directory)
  if (paths.dirname(config) === config) throw new Error("OpenCode discovery root has no unwatched parent")
  const resolveNativePath = launch.kind === "wsl"
    ? (directory: string, assertCurrent: () => void) => resolveDesktopPluginWslPath(directory, launch.distro, deadlineAt, assertCurrent, executeWslPath)
    : undefined
  const resolvedConfig = await resolveNativePath?.(config, connection.assertCurrent)
  connection.assertCurrent()
  if (resolvedConfig) config = resolvedConfig.native
  // OpenCode recursively watches the entire discovery root, not just plugins/.
  // A lease heartbeat inside it reloads configuration in every loaded location.
  // Derive a sibling namespace from the authenticated root, never our process's
  // environment. The hash keeps distinct discovery roots independent.
  if (paths.dirname(config) === config) throw new Error("OpenCode discovery root has no unwatched parent")
  const identity = launch.kind !== "wsl" && launch.platform === "win32" ? config.toLowerCase() : config
  const namespace = createHash("sha256").update(identity).digest("hex")
  const sibling = paths.basename(config).toLowerCase() === ".codenomad" ? ".codenomad-plugins" : ".codenomad"
  const data = paths.join(paths.dirname(config), sibling, namespace)
  if (launch.kind !== "wsl") {
    if (paths === path && await watchedPluginStorage(config, data)) {
      throw new Error("OpenCode plugin storage must stay outside the discovery root")
    }
    connection.assertCurrent()
    if (deadlineAt <= Date.now()) throw new Error("Desktop plugin path resolution timed out")
    return { config, data }
  }
  const resolvedData = await resolveNativePath!(data, connection.assertCurrent)
  connection.assertCurrent()
  const relative = path.posix.relative(config, resolvedData.native)
  if (!relative || (!relative.startsWith("../") && relative !== ".." && !path.posix.isAbsolute(relative))) {
    throw new Error("OpenCode plugin storage must stay outside the discovery root")
  }
  return { config: resolvedConfig!.host, data: resolvedData.host, nativeData: resolvedData.native, resolveNativePath }
}
