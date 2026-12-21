// Every vendored crate selected by [patch.crates-io] must be the one Cargo.lock
// resolves. A dependency update past a vendored version leaves the patch unused
// and silently builds the unpatched registry crate instead.
import assert from "node:assert/strict"
import { mkdtempSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { spawnSync } from "node:child_process"
import { test } from "node:test"
import { fileURLToPath } from "node:url"

const workspace = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..")
const read = file => readFileSync(path.join(workspace, file), "utf8").replaceAll("\r\n", "\n")

export function patchedCrates(manifest) {
  const section = manifest.match(/^\[patch\.crates-io\]\n([\s\S]*?)(?=^\[|(?![\s\S]))/m)
  assert.ok(section, "missing [patch.crates-io]")
  return [...section[1].matchAll(/^([\w-]+)\s*=\s*\{\s*path\s*=\s*"([^"]+)"\s*\}/gm)].map(([, name, dir]) => ({ name, dir }))
}

export function packageIdentity(manifest) {
  const section = manifest.match(/^\[package\]\n([\s\S]*?)(?=^\[)/m)?.[1] ?? ""
  return { name: section.match(/^name = "([^"]+)"/m)?.[1], version: section.match(/^version = "([^"]+)"/m)?.[1] }
}

const packageEntries = lock => lock.split("\n[[package]]\n").slice(1)

export function lockedPackages(lock, name) {
  return packageEntries(lock)
    .map(entry => ({
      name: entry.match(/^name = "([^"]+)"/m)?.[1],
      version: entry.match(/^version = "([^"]+)"/m)?.[1],
      source: entry.match(/^source = "([^"]+)"/m)?.[1],
    }))
    .filter(entry => entry.name === name)
}

test("vendored crates are the resolved implementations", () => {
  const lock = read("Cargo.lock")
  assert.doesNotMatch(lock, /^\[\[patch\.unused\]\]/m, "Cargo.lock records an unused vendored patch")
  const patches = patchedCrates(read("Cargo.toml"))
  assert.ok(patches.length > 0)
  for (const { name, dir } of patches) {
    const identity = packageIdentity(read(path.join(dir, "Cargo.toml")))
    assert.equal(identity.name, name)
    assert.equal(path.basename(dir), `${name}-${identity.version}`, `${dir} must be named after its crate version`)
    const packages = lockedPackages(lock, name)
    if (name === "glib") {
      // The native audio pipeline has its own GLib bindings; GTK and WebKit
      // consumers must continue to use the patched bindings.
      for (const entry of packages.filter(entry => entry.version !== identity.version)) {
        const consumers = packageEntries(lock)
          .filter(pkg => pkg.includes(`\n "glib ${entry.version}",\n`))
          .map(pkg => pkg.match(/^name = "([^"]+)"/m)?.[1])
        assert.ok(consumers.length && consumers.every(consumer => /^gstreamer(?:-|$)/.test(consumer)),
          `only GStreamer can use an unpatched GLib; ${entry.version} consumers: ${consumers.join(", ")}`)
      }
    }
    assert.deepEqual(name === "glib" ? packages.filter(entry => entry.version === identity.version) : packages,
      [{ name, version: identity.version, source: undefined }],
      `${name} must resolve to ${dir}; re-vendor it for the dependency update (vendor/README.md)`)
  }
})

test("an update past the vendored version is detected", () => {
  const lock = '\n[[package]]\nname = "tao"\nversion = "9.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n'
  assert.deepEqual(lockedPackages(lock, "tao"), [{ name: "tao", version: "9.0.0", source: "registry+https://github.com/rust-lang/crates.io-index" }])
  assert.deepEqual(patchedCrates('[patch.crates-io]\ntao = { path = "vendor/tao-1.0.0" }\n'), [{ name: "tao", dir: "vendor/tao-1.0.0" }])
})

const glibRegressionCargoTimeoutMs = 300_000

test("GLib string variant iterators preserve borrowed strings in optimized builds", {
  skip: process.platform !== "linux",
  timeout: glibRegressionCargoTimeoutMs + 30_000,
}, () => {
  const target = mkdtempSync(path.join(tmpdir(), "codenomad-glib-regression-"))
  try {
    const result = spawnSync("cargo", ["test", "--release", "--locked", "--jobs", "1", "--target-dir", target,
      "-p", "codenomad-glib-variant-str-regression"], { cwd: workspace, encoding: "utf8", windowsHide: true, timeout: glibRegressionCargoTimeoutMs })
    assert.ifError(result.error)
    assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`)
  } finally {
    rmSync(target, { recursive: true, force: true })
  }
})