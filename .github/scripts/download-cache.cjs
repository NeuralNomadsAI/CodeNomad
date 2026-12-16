// Keys, paths and integrity checks of the CI download caches
// (.github/actions/download-cache, .github/workflows/download-cache.yml).
"use strict"

const crypto = require("node:crypto")
const fs = require("node:fs")
const os = require("node:os")
const path = require("node:path")

const root = path.resolve(__dirname, "../..")
const sha256 = (data) => crypto.createHash("sha256").update(data).digest("hex")
const read = (file) => fs.readFileSync(path.join(root, file), "utf8")

function cargoLock(text) {
  const crates = new Map()
  for (const block of text.replace(/\r\n/g, "\n").split("[[package]]").slice(1)) {
    const field = (name) => block.match(new RegExp(`^${name} = "([^"]+)"$`, "m"))?.[1]
    if (field("source")?.startsWith("registry+") && field("checksum")) {
      crates.set(`${field("name")}-${field("version")}.crate`, field("checksum"))
    }
  }
  return crates
}

function spec(kind, host, inputs) {
  const { env, platform, arch, home } = host
  const id = `${platform}-${arch}`
  if (kind === "cargo") {
    const cargoHome = path.join(home, ".cargo")
    if (env.CARGO_HOME && path.resolve(env.CARGO_HOME) !== cargoHome) return null
    const text = inputs.cargoLock.replace(/\r\n/g, "\n")
    // Download caches only: registry/src and target/ are rebuilt by every job.
    const paths = [path.join(cargoHome, "registry", "index"), path.join(cargoHome, "registry", "cache")]
    if (/^source = "git\+/m.test(text)) paths.push(path.join(cargoHome, "git", "db"))
    return { key: `cargo-${id}-${sha256(text)}`, paths, restoreKeys: `cargo-${id}-` }
  }
  throw new Error(`Unknown download cache kind: ${kind}`)
}

function outputs(result) {
  if (!result) return ""
  const lines = [`key=${result.key}`, "path<<__PATHS__", ...result.paths, "__PATHS__"]
  if (result.restoreKeys) lines.push(`restore-keys=${result.restoreKeys}`)
  return `${lines.join("\n")}\n`
}

// Cargo does not re-check a .crate it finds in registry/cache against Cargo.lock;
// a crate that does not match is removed so Cargo downloads and verifies it.
function verifyCrates(cacheDir, crates) {
  let removed = 0
  const registries = fs.existsSync(cacheDir) ? fs.readdirSync(cacheDir, { withFileTypes: true }) : []
  for (const registry of registries.filter((entry) => entry.isDirectory())) {
    const dir = path.join(cacheDir, registry.name)
    for (const name of fs.readdirSync(dir)) {
      const file = path.join(dir, name)
      if (crates.get(name) === sha256(fs.readFileSync(file))) continue
      fs.rmSync(file, { force: true })
      removed++
    }
  }
  return removed
}

async function main([command, kind]) {
  const host = { env: process.env, platform: process.platform, arch: process.arch, home: os.homedir() }
  const inputs = () => ({ cargoLock: read("Cargo.lock") })
  if (command === "spec") {
    process.stdout.write(outputs(spec(kind, host, inputs())))
  } else if (command === "verify" && kind === "cargo") {
    const removed = verifyCrates(path.join(host.home, ".cargo", "registry", "cache"), cargoLock(inputs().cargoLock))
    if (removed) console.log(`::warning::Removed ${removed} cached crates that Cargo.lock does not verify`)
  } else {
    throw new Error(`Usage: download-cache.cjs spec|verify cargo`)
  }
}

if (require.main === module) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(error)
    process.exit(1)
  })
}

module.exports = { cargoLock, outputs, spec, verifyCrates }
