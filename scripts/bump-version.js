#!/usr/bin/env bun

import { spawnSync } from "node:child_process"
import { readFileSync, writeFileSync } from "node:fs"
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
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-.*)?$/.exec(current)
  if (match && (spec === "major" || spec === "minor" || spec === "patch")) {
    const [major, minor, patch] = match.slice(1).map(Number)
    if (spec === "major") return `${major + 1}.0.0`
    if (spec === "minor") return `${major}.${minor + 1}.0`
    return `${major}.${minor}.${patch + 1}`
  }
  if (/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(spec)) return spec
  throw new Error(`Unsupported version argument: ${spec}`)
}

const nextVersion = computeNextVersion(rootManifest.version, arg)
const workspaces = rootManifest.workspaces?.packages ?? []

for (const workspace of ["", ...workspaces]) {
  const file = path.join(root, workspace, "package.json")
  const manifest = JSON.parse(readFileSync(file, "utf8"))
  manifest.version = nextVersion
  writeFileSync(file, JSON.stringify(manifest, null, 2) + "\n")
}

const { command, env } = resolveOpencodeBun()
const result = spawnSync(command, ["install", "--lockfile-only", "--ignore-scripts"], {
  cwd: root,
  env: { ...process.env, ...env },
  stdio: "inherit",
  windowsHide: true,
})
if (result.error) {
  console.error(`[bumpVersion] failed updating bun.lock: ${result.error.message}`)
  process.exit(1)
}
process.exit(result.status ?? 0)
