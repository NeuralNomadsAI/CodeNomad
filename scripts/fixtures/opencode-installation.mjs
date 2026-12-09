import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { existsSync, realpathSync } from "node:fs"
import { mkdir, open, readFile, rm, writeFile } from "node:fs/promises"
import path from "node:path"
import { launchFixture, onFixtureSignal, until } from "../../packages/rune-app/fixtures/fixture-host.mjs"
import { setFixtureToolPath } from "../native-fixture-environment.mjs"
import { fixtureFetch, resolveLocalExecutable } from "../native-fixture-http.mjs"
import { fixtureEnvironment, fixtureParent } from "../native-product-fixture.mjs"
import { temporaryFixtureRoot } from "../native-fixture-root.mjs"
import { startFakeNpmRegistry } from "./fake-npm-registry.mjs"

export const windows = process.platform === "win32"
export const recommended = "2.5.0"
const platform = windows ? "windows" : process.platform
const registryOrigin = "https://registry.npmjs.org"
const repository = path.resolve(import.meta.dirname, "../..")

export async function publishedPackage(registry, name, version) {
  assert.match(version, /^\d+\.\d+\.\d+$/, "Fixture reads one published stable package")
  const response = await fixtureFetch(`${registryOrigin}/${encodeURIComponent(name)}/${version}`,
    { signal: AbortSignal.timeout(30_000) })
  assert.equal(response.status, 200, `read ${name}@${version} published metadata`)
  const manifest = await response.json()
  assert.equal(manifest.name, name)
  assert.equal(manifest.version, version)
  const archive = new URL(manifest.dist.tarball)
  assert.equal(archive.origin, registryOrigin)
  assert.equal(archive.username + archive.password, "")
  const tarball = await fixtureFetch(archive, { signal: AbortSignal.timeout(90_000) })
  assert.equal(tarball.status, 200, `download ${name}@${version}`)
  const bytes = Buffer.from(await tarball.arrayBuffer())
  assert.equal(`sha512-${createHash("sha512").update(bytes).digest("base64")}`, manifest.dist.integrity)
  registry.publish(name, version, bytes, manifest)
  return manifest
}

export async function publishOpenCode(registry, version, name = "@opencode/cli") {
  const manifest = await publishedPackage(registry, name, version)
  const dependencies = Object.entries(manifest.optionalDependencies ?? {}).filter(([dependency]) =>
    dependency.includes(`-${platform}-${process.arch}`))
  assert.ok(dependencies.length, `platform dependency for ${platform}-${process.arch}`)
  for (const [dependency, pinned] of dependencies) await publishedPackage(registry, dependency, pinned)
}

export async function withPublishedRegistry(run) {
  const registry = await startFakeNpmRegistry()
  try { return await run(registry) } finally { await registry.close() }
}

export function installation(root) {
  const prefix = path.join(root, "npm-prefix")
  const commands = windows ? prefix : path.join(prefix, "bin")
  const modules = windows ? path.join(prefix, "node_modules") : path.join(prefix, "lib", "node_modules")
  return { prefix, commands, modules, binary: path.join(modules, "@opencode", "cli", "bin", "opencode.exe") }
}

export function rustServer() {
  return resolveLocalExecutable(process.env.RUNE_SERVER_EXE ??
    path.resolve(repository, process.env.CARGO_TARGET_DIR ?? "packages/server-rs/target", "debug",
      `codenomad-rs${windows ? ".exe" : ""}`), "codenomad-rs executable")
}

export async function installCliEnvironment(root, registry) {
  const { prefix } = installation(root)
  const noTools = path.join(root, "no-system-tools")
  await mkdir(noTools, { recursive: true })
  const env = await fixtureEnvironment(root, {
    npm_config_prefix: prefix, npm_config_registry: registry.url,
    npm_config_audit: "false", npm_config_fund: "false",
    // The Windows registry belongs to the account, even with a private HOME.
    ...(windows ? { CNRS_FIXTURE_NO_USER_PATH: "1" } : {}),
  })
  for (const name of Object.keys(env)) if (name.toLowerCase() === "path") delete env[name]
  env.PATH = noTools
  await writeFile(env.npm_config_userconfig, `@opencode:registry=${registry.url}\n`)
  return env
}

function resolveFixtureNpmCli() {
  if (process.env.CODENOMAD_FIXTURE_NPM_CLI) return process.env.CODENOMAD_FIXTURE_NPM_CLI
  const rel = windows ? "node_modules/npm/bin/npm-cli.js" : "../lib/node_modules/npm/bin/npm-cli.js"
  const sibling = path.resolve(path.dirname(process.execPath), rel)
  if (existsSync(sibling)) return sibling
  const pathEntries = (process.env.PATH || process.env.Path || "")
    .split(path.delimiter)
    .map(entry => entry.trim().replace(/^"+|"+$/g, ""))
    .filter(Boolean)
  const names = windows ? ["npm.cmd", "node.exe"] : ["npm", "node"]
  for (const dir of pathEntries) {
    for (const name of names) {
      const candidate = path.join(dir, name)
      if (!existsSync(candidate)) continue
      try {
        const real = realpathSync(candidate)
        if (real.endsWith("npm-cli.js")) return real
        const beside = path.resolve(path.dirname(real), rel)
        if (existsSync(beside)) return beside
      } catch {}
    }
  }
  throw new Error("seedPublishedNpmPackage requires npm on PATH or CODENOMAD_FIXTURE_NPM_CLI")
}

export async function seedPublishedNpmPackage(root, env, name, release) {
  const npm = resolveFixtureNpmCli()
  const npmEnv = typeof globalThis.Bun !== "undefined" ? { ...env, BUN_BE_BUN: "1" } : env
  await command(process.execPath, [npm, "install", "--global", "--ignore-scripts", `${name}@${release}`], root, npmEnv)
  const directory = path.join(installation(root).modules, name)
  const manifest = JSON.parse(await readFile(path.join(directory, "package.json"), "utf8"))
  assert.equal(manifest.name, name)
  assert.equal(manifest.version, release)
  const postinstall = /^node (?:\.\/)?(postinstall\.m?js)$/.exec(manifest.scripts?.postinstall)?.[1]
  assert.ok(postinstall, "The published package declares a local Node postinstall")
  // Use the verified selector and the system tools it needs for AVX2 and musl.
  const postinstallEnv = { ...env, ...(typeof globalThis.Bun !== "undefined" ? { BUN_BE_BUN: "1" } : {}) }
  setFixtureToolPath(postinstallEnv)
  if (windows) postinstallEnv.PATH = path.dirname(env.SHELL) + path.delimiter + postinstallEnv.PATH
  await command(process.execPath, [path.join(directory, postinstall)], directory, postinstallEnv)
  return { directory, manifest }
}

export async function withOwnedFixtureDirectory(root, run) {
  let work, removal
  const remove = () => removal ??= rm(root, { recursive: true, force: true, maxRetries: 5 })
  const untrack = onFixtureSignal(async () => {
    // Let fixture-specific cleanup close its processes and finish profile writes first.
    await work?.catch(() => {})
    await remove()
  }, undefined, { untilSettled: true })
  try {
    work = Promise.resolve().then(() => run(root))
    return await work
  } finally { try { await remove() } finally { untrack() } }
}

export async function withInstallRoot(run) {
  return withOwnedFixtureDirectory(temporaryFixtureRoot(path.join(await fixtureParent(), "install-native-")), run)
}

export async function command(file, args, cwd, env, code = 0) {
  const child = launchFixture(file, args, { cwd, env })
  try {
    const timer = AbortSignal.timeout(120_000)
    const timedOut = new Promise((_, reject) => timer.addEventListener("abort",
      () => reject(Error(`Timed out: ${path.basename(file)} ${args[0]}`)), { once: true }))
    assert.equal(await Promise.race([child.closed, timedOut]), code, child.output())
    return child.stdout().trim()
  } finally { await child.stop() }
}

export async function runInstaller(root, env, args, code) {
  return JSON.parse(await command(rustServer(), ["opencode", ...args], root, env, code))
}

export async function waitForWritableImage(binary) {
  await until(async () => {
    let handle
    try { handle = await open(binary, "r+") } catch (error) {
      if (["EACCES", "EBUSY", "EPERM"].includes(error.code)) return false
      throw error
    }
    await handle.close()
    return true
  }, `Windows releases ${path.basename(binary)}`, 10_000)
}

export async function version(binary, root, env) {
  return reportedVersion(await command(binary, ["--version"], root, env))
}

export function reportedVersion(stdout) {
  return stdout.replace(/^(?:opencode2? )?v?/, "")
}

export async function terminalVersion(name, root, env) {
  return windows
    ? reportedVersion(await command(env.COMSPEC, ["/d", "/s", "/c", name, "--version"], root, env))
    : version(name, root, env)
}

export async function minimumVersion() {
  const admission = await readFile(path.join(repository, "packages/server-rs/src/opencode/admission.rs"), "utf8")
  return admission.match(/pub const MINIMUM_VERSION: &str = "(\d+\.\d+\.\d+)"/)[1]
}
