// Resolve the pinned OpenCode CLI executable exposed as Bun via BUN_BE_BUN=1.
import { existsSync, readFileSync, statSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { fileURLToPath } from "node:url"

const REPO_ROOT = fileURLToPath(new URL("../../..", import.meta.url))
const MANIFEST_PATH = path.join(REPO_ROOT, ".opencode-bun")

function detectTarget() {
  const arch = process.arch === "arm64" ? "arm64" : process.arch === "x64" ? "x64" : process.arch
  if (process.platform === "win32") return `windows-${arch}`
  if (process.platform === "darwin") return `darwin-${arch}`
  if (process.platform === "linux") {
    const glibc = typeof process.report?.getReport === "function"
      ? process.report.getReport()?.header?.glibcVersionRuntime
      : undefined
    const isMusl = !glibc && (existsSync("/lib/ld-musl-x86_64.so.1") || existsSync("/lib/ld-musl-aarch64.so.1"))
    return `linux-${arch}${isMusl ? "-musl" : ""}`
  }
  throw new Error(`Unsupported platform: ${process.platform}-${process.arch}`)
}

export function readOpencodeBunManifest() {
  const lines = readFileSync(MANIFEST_PATH, "utf8").split(/\r?\n/)
  let version = ""
  const targets = {}
  for (const raw of lines) {
    const line = raw.trim()
    if (!line || line.startsWith("#")) continue
    const [key, col2, col3] = line.split(/\s+/)
    if (key === "version") version = col2
    else if (col2 && col3) targets[key] = { tarball: col2, integrity: col3 }
  }
  return { version, targets }
}

function defaultCacheRoot(env) {
  if (env.CODENOMAD_OPENCODE_BUN_CACHE) return env.CODENOMAD_OPENCODE_BUN_CACHE
  if (env.RUNNER_TOOL_CACHE) return path.join(env.RUNNER_TOOL_CACHE, "codenomad-opencode-bun")
  if (env.XDG_CACHE_HOME) return path.join(env.XDG_CACHE_HOME, "codenomad", "opencode-bun")
  if (process.platform === "win32" && env.LOCALAPPDATA) {
    return path.join(env.LOCALAPPDATA, "codenomad", "opencode-bun")
  }
  return path.join(os.homedir(), ".cache", "codenomad", "opencode-bun")
}

export function resolveOpencodeBun(env = process.env) {
  if (typeof globalThis.Bun !== "undefined") {
    return { command: process.execPath, env: { BUN_BE_BUN: "1" } }
  }
  if (env.CODENOMAD_OPENCODE_BUN) {
    if (!existsSync(env.CODENOMAD_OPENCODE_BUN) || !statSync(env.CODENOMAD_OPENCODE_BUN).isFile()) {
      throw new Error(`CODENOMAD_OPENCODE_BUN does not point to an executable file: ${env.CODENOMAD_OPENCODE_BUN}`)
    }
    return { command: env.CODENOMAD_OPENCODE_BUN, env: { BUN_BE_BUN: "1" } }
  }
  const { version, targets } = readOpencodeBunManifest()
  const target = detectTarget()
  const spec = targets[target]
  if (version && spec) {
    const dir = path.join(defaultCacheRoot(env), version, target)
    const exe = path.join(dir, process.platform === "win32" ? "opencode.exe" : "opencode")
    const stamp = path.join(dir, ".integrity")
    if (existsSync(exe) && existsSync(stamp) && readFileSync(stamp, "utf8").trim() === spec.integrity) {
      return { command: exe, env: { BUN_BE_BUN: "1" } }
    }
  }
  const pathEntries = (env.PATH || env.Path || "").split(path.delimiter).filter(Boolean)
  const exeName = process.platform === "win32" ? "opencode.exe" : "opencode"
  for (const dir of pathEntries) {
    const candidate = path.join(dir, exeName)
    const stamp = path.join(dir, ".integrity")
    if (!existsSync(candidate) || !existsSync(stamp)) continue
    if (!spec || readFileSync(stamp, "utf8").trim() !== spec.integrity) continue
    return { command: candidate, env: { BUN_BE_BUN: "1" } }
  }
  const setupHint = process.platform === "win32"
    ? "pwsh -NoProfile -File scripts/setup-opencode-bun.ps1"
    : "bash scripts/setup-opencode-bun.sh"
  throw new Error(`Pinned OpenCode Bun (${version || "unknown"}) not found. Run \`${setupHint}\`.`)
}
