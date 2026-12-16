#!/usr/bin/env bun

import childProcess from "node:child_process"
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { resolveOpencodeBun } from "../packages/opencode-plugins/scripts/opencode-bun.mjs"

const arg = process.argv[2]
if (!arg) {
  console.error("[bumpVersion] missing version argument (example: bun run bumpVersion -- patch)")
  process.exit(1)
}

const root = fileURLToPath(new URL("../", import.meta.url))
const rootManifestPath = path.join(root, "package.json")
const rootManifest = JSON.parse(readFileSync(rootManifestPath, "utf8"))

function computeNextVersion(current, spec) {
  // Release workflows append their own preview suffix to this base version.
  const base = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/
  if (base.test(spec)) return spec
  const match = base.exec(current)
  if (!match) throw new Error(`Invalid release base version: ${current}`)
  const [major, minor, patch] = match.slice(1).map(BigInt)
  if (spec === "major") return `${major + 1n}.0.0`
  if (spec === "minor") return `${major}.${minor + 1n}.0`
  if (spec === "patch") return `${major}.${minor}.${patch + 1n}`
  throw new Error(`Unsupported version argument: ${spec}`)
}

const nextVersion = computeNextVersion(rootManifest.version, arg)
// Rust semver stores each component as u64; Bun silently drops overflowing workspace versions.
if (nextVersion.split(".").some(part => BigInt(part) > 0xffff_ffff_ffff_ffffn)) {
  throw new Error(`Release version exceeds u64: ${nextVersion}`)
}
const workspaces = rootManifest.workspaces?.packages ?? []

const { command, env } = resolveOpencodeBun()
const lockfile = path.join(root, "bun.lock")
const lock = existsSync(lockfile) ? readFileSync(lockfile) : null
const originals = new Map()
let result
try {
  for (const workspace of ["", ...workspaces]) {
    const file = path.join(root, workspace, "package.json")
    const source = readFileSync(file, "utf8")
    const manifest = JSON.parse(source)
    manifest.version = nextVersion
    originals.set(file, source)
    writeFileSync(file, JSON.stringify(manifest, null, 2) + "\n")
  }
  result = childProcess.spawnSync(command, ["install", "--lockfile-only", "--ignore-scripts"], {
    cwd: root,
    env: { ...process.env, ...env },
    stdio: "inherit",
    windowsHide: true,
  })
} finally {
  if (result?.status !== 0 || result.error || result.signal) {
    for (const [file, source] of originals) writeFileSync(file, source)
    if (lock) writeFileSync(lockfile, lock)
    else rmSync(lockfile, { force: true })
  }
}
if (result.error) {
  console.error(`[bumpVersion] failed updating bun.lock: ${result.error.message}`)
  process.exit(1)
}
process.exit(result.signal ? 1 : (result.status ?? 1))
