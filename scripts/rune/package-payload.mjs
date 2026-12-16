import { createHash } from "node:crypto"
import { lstatSync, readFileSync } from "node:fs"
import path from "node:path"

export const REQUIRED_PLUGIN_FEATURES = ["codenomad"]

function fileSize(file) {
  const info = lstatSync(file, { throwIfNoEntry: false })
  if (!info) return 0
  if (!info.isFile() || !info.size) throw new Error(`Expected a non-empty regular file: ${file}`)
  return info.size
}

function matchesDigest(file, size, sha256) {
  const bytes = readFileSync(file)
  return bytes.length === size && createHash("sha256").update(bytes).digest("hex") === sha256
}

// Inspect the staged copies: these are the bytes both packagers actually ship.
export function assertServerPayload(stageDir, files, hasPublic) {
  for (const feature of REQUIRED_PLUGIN_FEATURES) {
    const plugin = `plugins/${feature}/plugin.mjs`
    if (!fileSize(path.join(stageDir, plugin))) throw new Error(`Missing required plugin payload: ${plugin}`)
  }
  if (!hasPublic) return

  const dir = path.join(stageDir, "public")
  const size = (name) => fileSize(path.join(dir, name))
  if (!size("index.html")) throw new Error("Missing required file: public/index.html")
  const manifestSize = size("bundle-manifest.json")
  const manifest = manifestSize ? JSON.parse(readFileSync(path.join(dir, "bundle-manifest.json"), "utf8")) : null
  if (manifest?.testSupport === true) {
    throw new Error("Refusing to package a test-support Rune web bundle in public/")
  }
  const packed = manifest?.wasmStorage === "brotli"
  const raw = size("app_bg.wasm")
  const br = size("app_bg.wasm.br")
  const boot = size("boot.js")
  if (Boolean(boot) !== Boolean(raw || packed) || (br && !raw && !packed)) {
    throw new Error("Incomplete Rune web bundle in public/: boot.js and the WASM module must both be present")
  }
  if (boot && !size("app.js")) throw new Error("Incomplete Rune web bundle: missing public/app.js")
  if (packed) {
    if (!br) throw new Error("Missing required file: public/app_bg.wasm.br")
    const entry = manifest.files?.find((row) => row.file === "app_bg.wasm")
    if (manifestSize > 64 * 1024 || raw || entry?.brotli !== br ||
        !Number.isSafeInteger(entry.raw) || entry.raw <= br) {
      throw new Error("Invalid Brotli WASM representation in public/")
    }
  }

  // Only open paths found in the stage, never paths supplied by the manifest.
  const staged = new Set(files)
  for (const entry of manifest?.files ?? []) {
    if (packed && entry.file === "app_bg.wasm") continue
    const relative = `public/${entry.file}`
    if (!staged.has(relative)) {
      if (entry.file.endsWith(".d.ts")) continue // Windows omits wasm-bindgen declarations.
      throw new Error(`Missing required file: ${relative}`)
    }
    if (!matchesDigest(path.join(stageDir, relative), entry.raw, entry.sha256)) {
      throw new Error(`Invalid raw representation in ${relative}`)
    }
  }
  const compressed = new Map(manifest?.compressed?.map((row) => [row.file, row]))
  for (const relative of files) {
    if (!relative.startsWith("public/") || !relative.endsWith(".br")) continue
    const name = relative.slice("public/".length)
    const entry = compressed.get(name)
    if (entry?.encoding !== "br" || entry.for !== name.slice(0, -3) ||
        !matchesDigest(path.join(stageDir, relative), entry.bytes, entry.sha256)) {
      const label = name === "app_bg.wasm.br" ? "Brotli WASM" : "Brotli"
      throw new Error(`Invalid ${label} representation in public/${name}`)
    }
  }
}
