import { existsSync, readdirSync, realpathSync } from "node:fs"
import { basename, join, dirname } from "node:path"
import { fileURLToPath } from "node:url"
import { configHome } from "./sync-store"

/**
 * Find opencode.json by searching upward from process.cwd() and from the
 * compiled server directory. Returns the first match or null.
 *
 * SCR-2026-12-05-001 (T4): a workspace-local `opencode.json` at the workspace
 * root is the preferred persistence target, because it is the file the running
 * engine actually loads for that workspace. `~/starworld/opencode.json` and the
 * compiled-server ancestors are fallbacks only (TECH_NOTES §2 Q2, R3). The
 * workspace root defaults to `process.cwd()` and may be overridden (for tests
 * and for the `persist-and-reload` route).
 */
// ESM module: __dirname doesn't exist here
const MODULE_DIR = dirname(fileURLToPath(import.meta.url))

export function findOpencodeJson(workspaceRoot: string = process.cwd()): string | null {
  const searchDirs = [
    // Workspace-local preference (T4): checked first, but only returned when it
    // actually exists — otherwise we fall through to the shared fallbacks.
    workspaceRoot,
    join(configHome(), "starworld"),
    // From compiled JS: dist/model-sync/service.js → go up 5 levels to starworld root
    join(MODULE_DIR, "..", "..", "..", "..", ".."),
    join(MODULE_DIR, "..", "..", "..", "..", "..", ".."),
  ]
  for (const dir of searchDirs) {
    const candidate = join(dir, "opencode.json")
    if (existsSync(candidate)) return candidate
  }
  return null
}

/**
 * Every opencode.json instance on this host that model-sync must keep in
 * sync when a model is removed. Provider-side removal used to delete only
 * from findOpencodeJson() (first match), so ghost entries survived in the
 * shared per-user configs the OpenCode engines actually load
 * (~/.config/opencode/opencode.json → /Users/Shared/opencode/config/*).
 * Deduplicated by realpath (user configs are symlinks into the shared dir),
 * existing files only. All candidates derive from configHome() so a
 * redirected test HOME (tmp) never reaches the real /Users tree.
 */
export function findAllOpencodeJsonPaths(workspaceRoot: string = process.cwd()): string[] {
  const home = configHome()
  const usersRoot = dirname(home)
  const candidates: string[] = []
  const primary = findOpencodeJson(workspaceRoot)
  if (primary) candidates.push(primary)
  candidates.push(join(home, "starworld", "opencode.json"))
  candidates.push(join(home, ".config", "opencode", "opencode.json"))
  candidates.push(join(usersRoot, "Shared", "opencode", "config", "opencode.json"))
  candidates.push(join(usersRoot, "Shared", "opencode", "config", "opencode.prestix.json"))
  const workspaceEnv = process.env.CODENOMAD_WORKSPACE_ROOT
  if (workspaceEnv) candidates.push(join(workspaceEnv, "opencode.json"))
  // Sibling users on multi-user hosts (e.g. /Users/stas/.config/opencode,
  // a real file that no symlink dedupes away). Gated to a real users root
  // so redirected test homes under tmp never glob sibling directories.
  const rootName = basename(usersRoot)
  if (rootName === "Users" || rootName === "home") {
    try {
      for (const entry of readdirSync(usersRoot)) {
        candidates.push(join(usersRoot, entry, ".config", "opencode", "opencode.json"))
      }
    } catch {
      // Best effort: sibling discovery must never break removal.
    }
  }
  const seen = new Set<string>()
  const paths: string[] = []
  for (const candidate of candidates) {
    if (!existsSync(candidate)) continue
    let key = candidate
    try {
      key = realpathSync(candidate)
    } catch {
      // Keep the raw candidate as its identity.
    }
    if (seen.has(key)) continue
    seen.add(key)
    paths.push(key)
  }
  return paths
}
