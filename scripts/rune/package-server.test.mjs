import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { brotliCompressSync } from "node:zlib"
import { packageStandaloneServer } from "./package-server.mjs"
import { listZipEntries } from "./package-windows-installer.mjs"

function withServer(run) {
  const root = mkdtempSync(path.join(os.tmpdir(), "cn-pkg-srv-test-"))
  try {
    const bin = path.join(root, "codenomad-rs")
    const pub = path.join(root, "public")
    const plugins = path.join(root, "plugins", "codenomad")
    mkdirSync(pub, { recursive: true })
    mkdirSync(plugins, { recursive: true })
    writeFileSync(bin, "binary-payload")
    writeFileSync(path.join(pub, "index.html"), "<!doctype html>")
    writeFileSync(path.join(plugins, "plugin.mjs"), "export default {}")

    run({ serverExe: bin, publicDir: pub, pluginsDir: path.join(root, "plugins") }, root)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
}

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex")

test("packageStandaloneServer creates verified .zip and .tar.gz archives", () => withServer((inputs, root) => {
  for (const ext of ["tar.gz", "zip"]) {
    const outPath = path.join(root, "out", `server.${ext}`)
    const result = packageStandaloneServer({ ...inputs, outPath })
    const bytes = readFileSync(outPath)
    assert.ok(bytes.length > 0)
    assert.equal(result.size, bytes.length)
    assert.equal(result.sha256, sha256(bytes))
    if (ext === "zip") {
      assert.deepEqual(listZipEntries(bytes).map((entry) => entry.name),
        ["codenomad-rs.exe", "plugins/codenomad/plugin.mjs", "public/index.html"])
      assert.equal(packageStandaloneServer({ ...inputs, outPath }).sha256, result.sha256)
    }
  }
}))

for (const ext of ["tar.gz", "zip"]) {
  test(`${ext} rejects same-size raw app.js corruption and preserves the verified archive`, () => withServer((inputs, root) => {
    const { publicDir } = inputs
    const outPath = path.join(root, `server.${ext}`)
    const app = Buffer.from("export default function init() {}")
    writeFileSync(path.join(publicDir, "boot.js"), "import './app.js'")
    writeFileSync(path.join(publicDir, "app_bg.wasm"), Buffer.from("0061736d01000000", "hex"))
    writeFileSync(path.join(publicDir, "app.js"), app)
    writeFileSync(path.join(publicDir, "bundle-manifest.json"), JSON.stringify({
      files: [{ file: "app.js", raw: app.length, sha256: sha256(app) }],
    }))
    const previous = packageStandaloneServer({ ...inputs, outPath })
    app[0] ^= 1
    writeFileSync(path.join(publicDir, "app.js"), app)
    assert.throws(() => packageStandaloneServer({ ...inputs, outPath }), /Invalid raw.*app\.js/)
    assert.equal(sha256(readFileSync(outPath)), previous.sha256)
  }))

  for (const [label, change, error] of [
    ["missing WASM", ({ publicDir }) => {
      writeFileSync(path.join(publicDir, "boot.js"), "import './app.js'")
      writeFileSync(path.join(publicDir, "app.js"), "export default function init() {}")
    }, /Incomplete Rune/],
    ["missing app.js", ({ publicDir }) => {
      writeFileSync(path.join(publicDir, "boot.js"), "import './app.js'")
      writeFileSync(path.join(publicDir, "app_bg.wasm"), Buffer.from("0061736d01000000", "hex"))
    }, /app\.js/],
    ["test bundle", ({ publicDir }) => writeFileSync(path.join(publicDir, "bundle-manifest.json"),
      JSON.stringify({ testSupport: true })), /test-support/],
    ["missing plugin", ({ pluginsDir }) => rmSync(path.join(pluginsDir, "codenomad", "plugin.mjs")), /plugin\.mjs/],
    ["same-size Brotli corruption", ({ publicDir }) => {
      const raw = Buffer.alloc(1024)
      const br = brotliCompressSync(raw)
      writeFileSync(path.join(publicDir, "boot.js"), "import './app.js'")
      writeFileSync(path.join(publicDir, "app.js"), "export default function init() {}")
      writeFileSync(path.join(publicDir, "bundle-manifest.json"), JSON.stringify({
        wasmStorage: "brotli",
        files: [{ file: "app_bg.wasm", raw: raw.length, brotli: br.length, sha256: sha256(raw) }],
        compressed: [{ file: "app_bg.wasm.br", encoding: "br", for: "app_bg.wasm", bytes: br.length, sha256: sha256(br) }],
      }))
      br[0] ^= 1
      writeFileSync(path.join(publicDir, "app_bg.wasm.br"), br)
    }, /Invalid Brotli WASM/],
  ]) {
    test(`${ext} rejects ${label}`, () => withServer((inputs, root) => {
      const outPath = path.join(root, `server.${ext}`)
      writeFileSync(outPath, "previous")
      change(inputs)
      assert.throws(() => packageStandaloneServer({ ...inputs, outPath }), error)
      assert.equal(readFileSync(outPath, "utf8"), "previous")
    }))
  }
}

test("missing tar leaves the previous archive intact", () => withServer((inputs, root) => {
  const outPath = path.join(root, "server.tar.gz")
  writeFileSync(outPath, "previous")
  const previous = process.env.PATH
  try {
    process.env.PATH = root
    assert.throws(() => packageStandaloneServer({ ...inputs, outPath }), { code: "ENOENT" })
  } finally {
    process.env.PATH = previous
  }
  assert.equal(readFileSync(outPath, "utf8"), "previous")
}))
