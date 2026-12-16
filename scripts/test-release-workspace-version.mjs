import assert from "node:assert/strict"
import { copyFileSync, mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { spawnSync } from "node:child_process"
import { fileURLToPath } from "node:url"
import { resolveOpencodeBun } from "../packages/opencode-plugins/scripts/opencode-bun.mjs"

const root = fileURLToPath(new URL("../", import.meta.url))
const readJson = (file) => JSON.parse(readFileSync(file, "utf8"))
function readBunLock(file) {
  const raw = readFileSync(file, "utf8")
  if (typeof globalThis.Bun !== "undefined") return Bun.JSONC.parse(raw)
  return JSON.parse(raw.replace(/,(\s*[}\]])/g, "$1"))
}
const manifest = readJson(path.join(root, "package.json"))
const workspaces = manifest.workspaces.packages
const committedLock = readBunLock(path.join(root, "bun.lock"))
for (const workspace of workspaces) {
  assert.equal(readJson(path.join(root, workspace, "package.json")).version, manifest.version, `${workspace} version`)
  assert.equal(committedLock.workspaces[workspace].version, manifest.version, `${workspace} lock version`)
}

const { command, env } = resolveOpencodeBun()
const directory = mkdtempSync(path.join(tmpdir(), "codenomad-release-version-"))

function bun(args, expectedStatus = 0) {
  const result = spawnSync(command, args, {
    cwd: directory,
    env: { ...process.env, ...env },
    encoding: "utf8",
    timeout: 60_000,
    windowsHide: true,
  })
  assert.equal(result.status, expectedStatus, `${args.join(" ")}\n${result.error ?? ""}\n${result.stdout}\n${result.stderr}`)
}

try {
  const bump = "scripts/bump-version.js"
  for (const file of ["bunfig.toml", bump, "packages/opencode-plugins/scripts/opencode-bun.mjs"]) {
    mkdirSync(path.dirname(path.join(directory, file)), { recursive: true })
    copyFileSync(path.join(root, file), path.join(directory, file))
  }
  for (const version of [manifest.version, `${manifest.version}-dev-20261124-1d6c3888`]) {
    writeFileSync(path.join(directory, "package.json"), JSON.stringify({
      name: manifest.name, version, private: true, workspaces: manifest.workspaces,
    }))
    for (const workspace of workspaces) {
      const source = readJson(path.join(root, workspace, "package.json"))
      const target = { name: source.name, version, private: true }
      mkdirSync(path.join(directory, workspace), { recursive: true })
      writeFileSync(path.join(directory, workspace, "package.json"), JSON.stringify(target))
    }
    bun(["install", "--ignore-scripts", "--offline"])
    const lock = readBunLock(path.join(directory, "bun.lock"))
    for (const workspace of workspaces) {
      assert.equal(readJson(path.join(directory, workspace, "package.json")).version, version)
      assert.equal(lock.workspaces[workspace].version, version)
    }
    rmSync(path.join(directory, "node_modules"), { recursive: true, force: true })
    bun(["install", "--frozen-lockfile", "--ignore-scripts", "--offline"])
    for (const workspace of workspaces) {
      const { name } = readJson(path.join(directory, workspace, "package.json"))
      assert.equal(realpathSync(path.join(directory, "node_modules", name)), realpathSync(path.join(directory, workspace)))
    }
  }

  // Promote the preview fixture through the real CLI, including its lockfile update.
  bun([bump, manifest.version])
  const packages = ["", ...workspaces].map(workspace => path.join(directory, workspace, "package.json"))
  const lockfile = path.join(directory, "bun.lock")
  for (const file of packages) assert.equal(readJson(file).version, manifest.version)
  for (const workspace of workspaces) assert.equal(readBunLock(lockfile).workspaces[workspace].version, manifest.version)

  const snapshot = () => [...packages, lockfile].map(file => readFileSync(file, "utf8"))
  for (const invalid of ["02.0.0", "2.0.0+build", "2.0.0-dev", "18446744073709551616.0.0"]) {
    const before = snapshot()
    bun([bump, invalid], 1)
    assert.deepEqual(snapshot(), before, invalid)
  }
  const maxPatch = "2.0.18446744073709551615"
  bun([bump, maxPatch])
  for (const workspace of workspaces) assert.equal(readBunLock(lockfile).workspaces[workspace].version, maxPatch)
  const maximum = snapshot()
  bun([bump, "patch"], 1)
  assert.deepEqual(snapshot(), maximum, "patch must not overflow u64")
  bun([bump, manifest.version])

  // Simulate a child interrupted mid-write, including on Windows.
  const intact = snapshot()
  writeFileSync(path.join(directory, "interrupt.mjs"), `
    import childProcess from "node:child_process"
    import { writeFileSync } from "node:fs"
    childProcess.spawnSync = () => {
      writeFileSync("bun.lock", "partial")
      writeFileSync("interrupted", "SIGTERM")
      return { status: null, signal: "SIGTERM" }
    }
  `)
  bun(["--preload", "./interrupt.mjs", bump, "patch"], 1)
  assert.equal(readFileSync(path.join(directory, "interrupted"), "utf8"), "SIGTERM")
  assert.deepEqual(snapshot(), intact, "interrupted update must restore the manifests and lockfile")

  const broken = { ...readJson(packages[0]), dependencies: { missing: "file:./absent.tgz" } }
  writeFileSync(packages[0], JSON.stringify(broken))
  const before = snapshot()
  bun([bump, "patch"], 1)
  assert.deepEqual(snapshot(), before, "failed lockfile update must preserve the workspace")
  console.log("Stable and prerelease versioning + clean install retain the local workspaces, offline.")
} finally {
  rmSync(directory, { recursive: true, force: true })
}
