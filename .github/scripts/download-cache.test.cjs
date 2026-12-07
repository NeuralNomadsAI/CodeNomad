const assert = require("node:assert/strict")
const crypto = require("node:crypto")
const fs = require("node:fs")
const os = require("node:os")
const path = require("node:path")
const test = require("node:test")
const yaml = require("yaml")

const { cargoLock, outputs, spec, verifyCrates } = require("./download-cache.cjs")

const sha256 = (data) => crypto.createHash("sha256").update(data).digest("hex")
const workflow = (name) => yaml.parse(fs.readFileSync(path.join(__dirname, "../workflows", name), "utf8"), { strict: true, uniqueKeys: true })
const packageLock = JSON.stringify({ packages: {
  "node_modules/@tauri-apps/cli": { version: "2.12.4" },
} })
const crate = (name, version, checksum, source = "registry+https://github.com/rust-lang/crates.io-index") =>
  `[[package]]\nname = "${name}"\nversion = "${version}"\nsource = "${source}"\nchecksum = "${checksum}"\n`
const linux = { env: {}, platform: "linux", arch: "x64", home: "/home/runner" }
const windows = { env: { LOCALAPPDATA: "C:\\Users\\runneradmin\\AppData\\Local" }, platform: "win32", arch: "x64", home: "C:\\Users\\runneradmin" }
const mac = { env: {}, platform: "darwin", arch: "x64", home: "/Users/runner" }

test("Cargo caches only download directories, keyed by the lockfile whatever its line endings", () => {
  const lock = crate("serde", "1.0.0", "aa")
  const result = spec("cargo", linux, { cargoLock: lock })
  assert.deepEqual(result.paths, [
    path.join("/home/runner", ".cargo", "registry", "index"), path.join("/home/runner", ".cargo", "registry", "cache"),
  ])
  assert.equal(result.key, `cargo-linux-x64-${sha256(lock)}`)
  assert.equal(result.restoreKeys, "cargo-linux-x64-")
  assert.equal(spec("cargo", linux, { cargoLock: lock.replace(/\n/g, "\r\n") }).key, result.key)
  assert.equal(spec("cargo", { ...linux, env: { CARGO_HOME: "/opt/cargo" } }, { cargoLock: lock }), null)
  const git = spec("cargo", linux, { cargoLock: lock + crate("x", "0.1.0", "bb", "git+https://example.invalid/x#abc") })
  assert.ok(git.paths.includes(path.join("/home/runner", ".cargo", "git", "db")))
})

test("Tauri and AppImage runtime caches exist only where the bundler downloads", () => {
  const digest = "a".repeat(64)
  assert.deepEqual(spec("tauri", linux, { packageLock, pluginDigest: digest }), {
    key: `tauri-linux-x64-2.12.4-${digest}`, paths: [path.join("/home/runner/.cache", "tauri")],
  }, "the continuous AppImage plugin's digest keys the Linux tools")
  assert.equal(spec("tauri", linux, { packageLock }), null)
  assert.deepEqual(spec("tauri", windows, { packageLock }), {
    key: "tauri-win32-x64-2.12.4", paths: [path.join(windows.env.LOCALAPPDATA, "tauri")],
  })
  assert.equal(spec("tauri", mac, { packageLock }), null)
  assert.equal(spec("appimage-runtime", linux, { runtimeDigest: digest }).key, `appimage-runtime-x86_64-${digest}`)
  assert.equal(spec("appimage-runtime", linux, { runtimeDigest: undefined }), null, "no digest, no cache")
  assert.equal(spec("appimage-runtime", windows, { runtimeDigest: digest }), null)
  assert.equal(outputs(null), "")
  assert.equal(outputs({ key: "k", paths: ["a", "b"], restoreKeys: "k-" }), "key=k\npath<<__PATHS__\na\nb\n__PATHS__\nrestore-keys=k-\n")
})

test("restored crates that Cargo.lock does not verify are removed", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "download-cache-"))
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }))
  const registry = path.join(dir, "index.crates.io-1949cf8c6b5b557f")
  fs.mkdirSync(registry)
  const files = { "good-1.0.0.crate": "good", "tampered-1.0.0.crate": "tampered", "unlocked-1.0.0.crate": "x" }
  for (const [name, data] of Object.entries(files)) fs.writeFileSync(path.join(registry, name), data)
  const crates = cargoLock(crate("good", "1.0.0", sha256("good")) + crate("tampered", "1.0.0", sha256("original"))
    + crate("local", "0.1.0", "cc", "path+file:///x"))
  assert.deepEqual([...crates.keys()], ["good-1.0.0.crate", "tampered-1.0.0.crate"])
  assert.equal(verifyCrates(path.join(dir, "cache"), crates), 0, "a missing cache is empty")
  assert.equal(verifyCrates(dir, crates), 2)
  assert.deepEqual(fs.readdirSync(registry), ["good-1.0.0.crate"])
})

test("only trusted dev runs write caches, and jobs restore before downloading", () => {
  for (const name of ["pr-build.yml", "signpath-test-signing.yml"]) {
    assert.equal(workflow(name)["cache-mode"], "read", name)
  }
  const seed = workflow("download-cache.yml")
  assert.deepEqual(Object.keys(seed.on), ["push", "schedule", "workflow_dispatch"])
  assert.deepEqual(seed.on.push.branches, ["dev"])
  assert.equal(seed.jobs.seed.if, "github.ref == 'refs/heads/dev'")
  assert.deepEqual(seed.permissions, { contents: "read" })
  for (const name of fs.readdirSync(path.join(__dirname, "../workflows"))) {
    for (const [id, job] of Object.entries(workflow(name).jobs ?? {})) {
      const steps = job.steps ?? []
      steps.forEach((step, index) => {
        const where = `${name} ${id}: ${step.name ?? step.uses}`
        if (/^actions\/cache(\/save)?@/.test(step.uses ?? "")) {
          assert.ok(name === "download-cache.yml" || step.if?.includes("github.event_name == 'schedule' && github.ref == 'refs/heads/dev'"), where)
        }
        assert.doesNotMatch(step.uses ?? "", /^actions\/cache(\/restore|\/save)?@(?!v6\.1\.0$)/, where)
        // A pull request branch without these files runs exactly as before them.
        if (name !== "download-cache.yml" && (step.uses === "./.github/actions/download-cache" || /download-cache\.cjs/.test(step.run ?? ""))) {
          assert.ok(step.if?.includes("hashFiles('.github/actions/download-cache/action.yml') != ''"), `${where} is guarded`)
          assert.ok(steps.slice(0, index).some((s) => s.uses?.startsWith("actions/checkout@")), `${where} follows checkout`)
        }
      })
    }
  }
})

test("Rune native validation restores Cargo cache before compiling", () => {
  const { steps } = workflow("rune-native.yml").jobs.headless
  const guard = "hashFiles('.github/actions/download-cache/action.yml') != ''"
  const rust = steps.findIndex((step) => step.uses?.startsWith("dtolnay/rust-toolchain@"))
  const cargo = steps.findIndex((step) => step.uses === "./.github/actions/download-cache" && step.with?.kind === "cargo")
  assert.ok(rust >= 0 && cargo > rust, "Cargo restores after Rust setup")
  assert.equal(steps[cargo].if, "${{ " + guard + " }}")
})
