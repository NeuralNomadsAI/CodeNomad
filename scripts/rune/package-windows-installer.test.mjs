import assert from "node:assert/strict"
import { execFileSync, spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { closeSync, openSync } from "node:fs"
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { fileURLToPath } from "node:url"
import { brotliCompressSync } from "node:zlib"
import {
  REQUIRED_PLUGIN_FEATURES,
  assertStaticCrtPe,
  createDeterministicZip,
  encodeDosDateTime,
  inspectPeImports,
  listZipEntries,
  packageWindowsInstaller,
  validateCargoProfile,
} from "./package-windows-installer.mjs"

const SCRIPT_PATH = fileURLToPath(new URL("./package-windows-installer.mjs", import.meta.url))

/**
 * Synthesizes a minimal valid PE32+ executable with one `.rdata` section containing
 * an IMAGE_IMPORT_DESCRIPTOR table for `dllNames`.
 */
function buildSyntheticPe(dllNames, { delayDllNames = [], subsystem = 2 } = {}) {
  const peOffset = 0x80
  const optSize = 0xf0 // standard PE32+ optional header (112 + 16*8)
  const secOffset = peOffset + 24 + optSize
  const rawPtr = 0x200
  const sectionRva = 0x1000

  const descSize = (dllNames.length + 1) * 20
  const delayDescOffset = descSize
  const delayDescSize = delayDllNames.length > 0 ? (delayDllNames.length + 1) * 32 : 0
  const names = dllNames.map((n) => Buffer.from(`${n}\0`, "ascii"))
  const delayNames = delayDllNames.map((n) => Buffer.from(`${n}\0`, "ascii"))
  const stringsStart = delayDescOffset + delayDescSize
  const namesTotal = [...names, ...delayNames].reduce((sum, b) => sum + b.length, 0)
  const totalRdata = Math.max(0x200, stringsStart + namesTotal)
  const buf = Buffer.alloc(rawPtr + totalRdata)

  // DOS header
  buf.writeUInt16LE(0x5a4d, 0) // MZ
  buf.writeUInt32LE(peOffset, 0x3c)

  // PE + COFF header
  buf.writeUInt32LE(0x00004550, peOffset) // PE\0\0
  buf.writeUInt16LE(0x8664, peOffset + 4) // AMD64
  buf.writeUInt16LE(1, peOffset + 6) // 1 section
  buf.writeUInt16LE(optSize, peOffset + 20)

  // Optional header (PE32+)
  const opt = peOffset + 24
  buf.writeUInt16LE(0x20b, opt)
  buf.writeUInt16LE(subsystem, opt + 68) // 2 window program, 3 console program
  buf.writeUInt32LE(16, opt + 108) // NumberOfRvaAndSizes
  if (dllNames.length > 0) {
    buf.writeUInt32LE(sectionRva, opt + 112 + 8) // Import Table RVA
    buf.writeUInt32LE(descSize, opt + 112 + 12) // Import Table Size
  }
  if (delayDllNames.length > 0) {
    buf.writeUInt32LE(sectionRva + delayDescOffset, opt + 112 + 13 * 8) // Delay Import RVA
    buf.writeUInt32LE(delayDescSize, opt + 112 + 13 * 8 + 4) // Delay Import Size
  }

  // Section header `.rdata`
  buf.write(".rdata\0\0", secOffset, "ascii")
  buf.writeUInt32LE(totalRdata, secOffset + 8) // VirtualSize
  buf.writeUInt32LE(sectionRva, secOffset + 12) // VirtualAddress
  buf.writeUInt32LE(totalRdata, secOffset + 16) // SizeOfRawData
  buf.writeUInt32LE(rawPtr, secOffset + 20) // PointerToRawData

  // Standard + delay-load import descriptors + DLL name strings
  let strCursor = stringsStart
  for (let i = 0; i < dllNames.length; i++) {
    const desc = rawPtr + i * 20
    buf.writeUInt32LE(sectionRva + strCursor, desc + 12) // Name RVA
    buf.writeUInt32LE(sectionRva + 4, desc + 16) // non-zero FirstThunk
    names[i].copy(buf, rawPtr + strCursor)
    strCursor += names[i].length
  }
  for (let i = 0; i < delayDllNames.length; i++) {
    const desc = rawPtr + delayDescOffset + i * 32
    buf.writeUInt32LE(1, desc) // RVA-based delay descriptor
    buf.writeUInt32LE(sectionRva + strCursor, desc + 4) // szName RVA
    buf.writeUInt32LE(sectionRva + 8, desc + 12) // non-zero IAT RVA
    delayNames[i].copy(buf, rawPtr + strCursor)
    strCursor += delayNames[i].length
  }
  return buf
}

async function createFakeSource(root, { includePublic = true, includeProvider = false, dlls = ["KERNEL32.dll", "ucrtbase.dll"] } = {}) {
  const fromDir = path.join(root, "from")
  await mkdir(fromDir, { recursive: true })
  const pe = buildSyntheticPe(dlls)
  await writeFile(path.join(fromDir, "codenomad-rune.exe"), pe)
  await writeFile(path.join(fromDir, "codenomad-rs.exe"), pe)
  // Stray Cargo artifacts beside binaries in --from-dir must be ignored (only the two exes are copied).
  await writeFile(path.join(fromDir, "codenomad-rune.pdb"), "debug-symbols")

  const pluginsDir = path.join(fromDir, "plugins")
  for (const feature of REQUIRED_PLUGIN_FEATURES) {
    await mkdir(path.join(pluginsDir, feature), { recursive: true })
    await writeFile(path.join(pluginsDir, feature, "plugin.mjs"), `export const feature = "${feature}";\n`)
  }
  if (includeProvider) {
    await mkdir(path.join(pluginsDir, "missions"), { recursive: true })
    await writeFile(path.join(pluginsDir, "missions", "provider.mjs"), "export const provider = true;\n")
  }

  if (includePublic) {
    const publicDir = path.join(fromDir, "public")
    await mkdir(path.join(publicDir, "snippets"), { recursive: true })
    await writeFile(path.join(publicDir, "index.html"), "<!doctype html><title>CodeNomad</title>\n")
    await writeFile(path.join(publicDir, "boot.js"), "import './app.js'\n")
    await writeFile(path.join(publicDir, "app.js"), "export default function init() {}\n")
    await writeFile(path.join(publicDir, "app_bg.wasm"), Buffer.from([0x00, 0x61, 0x73, 0x6d, 1, 0, 0, 0]))
    await writeFile(path.join(publicDir, "app.d.ts"), "export default function init(): Promise<void>;\n")
    await writeFile(path.join(publicDir, "app.d.ts.br"), Buffer.from([0x1b, 0x00, 0x01]))
    await writeFile(path.join(publicDir, "bundle-manifest.json"), JSON.stringify({ testSupport: false }) + "\n")
    await writeFile(path.join(publicDir, "snippets", "glue.js"), "export {}\n")
  }
  return fromDir
}

test("refuses an application built as a console program, which opens a terminal beside its window", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "cn-pe-subsystem-"))
  try {
    const fromDir = await createFakeSource(root, { includePublic: false })
    const stageDir = path.join(root, "stage")
    await packageWindowsInstaller({ fromDir, stageOnly: true, stageDir })

    await writeFile(
      path.join(fromDir, "codenomad-rune.exe"),
      buildSyntheticPe(["KERNEL32.dll", "ucrtbase.dll"], { subsystem: 3 }),
    )
    await assert.rejects(
      () => packageWindowsInstaller({ fromDir, stageOnly: true, stageDir, cleanStage: true }),
      /codenomad-rune\.exe is not a window program \(PE subsystem 3\)/,
    )
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})

test("PE import inspector accepts +crt-static binaries and rejects dynamic/debug MSVC CRT", async () => {
  const clean = buildSyntheticPe(["KERNEL32.dll", "ucrtbase.dll", "WS2_32.dll"])
  assert.deepEqual(inspectPeImports(clean), ["KERNEL32.dll", "WS2_32.dll", "ucrtbase.dll"])

  const root = await mkdtemp(path.join(os.tmpdir(), "cn-pe-test-"))
  try {
    const cleanPath = path.join(root, "clean.exe")
    await writeFile(cleanPath, clean)
    await assertStaticCrtPe(cleanPath)

    for (const badDll of ["VCRUNTIME140.dll", "VCRUNTIME140_1.dll", "MSVCP140.dll", "ucrtbased.dll"]) {
      const badPath = path.join(root, `${badDll}.exe`)
      await writeFile(badPath, buildSyntheticPe(["KERNEL32.dll", badDll]))
      await assert.rejects(
        () => assertStaticCrtPe(badPath),
        (err) => err instanceof Error && err.message.includes(badDll) && err.message.includes("+crt-static"),
      )
    }

    const delayBadPath = path.join(root, "delay-bad.exe")
    await writeFile(
      delayBadPath,
      buildSyntheticPe(["KERNEL32.dll"], { delayDllNames: ["VCRUNTIME140.dll"] }),
    )
    await assert.rejects(() => assertStaticCrtPe(delayBadPath), /VCRUNTIME140\.dll/)

    const notPe = path.join(root, "not-pe.exe")
    await writeFile(notPe, "not a pe binary")
    await assert.rejects(() => assertStaticCrtPe(notPe), /MZ header/)
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})

test("stages deterministic payload.zip with root layout, POSIX paths and reproducible bytes", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "cn-pkg-test-"))
  try {
    const fromDir = await createFakeSource(root, { includePublic: true, includeProvider: true })
    const outA = path.join(root, "out-a", "payload.zip")
    const outB = path.join(root, "out-b", "payload.zip")

    const resA = await packageWindowsInstaller({ fromDir, out: outA, sourceDateEpoch: 1764000000 })
    const resB = await packageWindowsInstaller({ fromDir, out: outB, sourceDateEpoch: 1764000000 })
    const outC = path.join(root, "out-c", "payload.zip")
    await packageWindowsInstaller({ fromDir, out: outC, sourceDateEpoch: 1764086400 })
    const bytesA = await readFile(outA)
    const bytesB = await readFile(outB)
    const bytesC = await readFile(outC)
    assert.equal(bytesA.equals(bytesB), true, "identical inputs and epoch must produce reproducible payload.zip")
    assert.equal(bytesA.equals(bytesC), false, "different release epochs must update ZIP mtimes")
    assert.equal(resA.payloadBytes, bytesA.length)
    assert.equal(resB.publicFilesCount, 6) // app.d.ts and app.d.ts.br are omitted automatically
    assert.deepEqual(encodeDosDateTime(undefined), { dosTime: 0x0000, dosDate: 0x0021 })
    assert.throws(() => encodeDosDateTime("1e9"), /Invalid sourceDateEpoch/)
    assert.throws(() => encodeDosDateTime("99999999999999"), /out of DOS range|Invalid sourceDateEpoch/)
    assert.equal(validateCargoProfile("dist"), "dist")
    assert.throws(() => validateCargoProfile("../bad"), /Invalid --profile/)

    const entries = listZipEntries(bytesA)
    assert.deepEqual(
      entries.map((e) => e.name),
      [
        "codenomad-rs.exe",
        "codenomad-rune.exe",
        "plugins/codenomad/plugin.mjs",
        "plugins/missions/provider.mjs",
        "public/app.js",
        "public/app_bg.wasm",
        "public/boot.js",
        "public/bundle-manifest.json",
        "public/index.html",
        "public/snippets/glue.js",
      ],
    )
    const pluginEntry = entries.find((e) => e.name === "plugins/codenomad/plugin.mjs")
    assert.equal(pluginEntry.data.toString("utf8"), 'export const feature = "codenomad";\n')

    // On Windows, verify real System32\tar.exe -xf - with a seekable file stdin
    // (the exact command codenomad-rune-setup/src/install.rs uses) extracts it cleanly.
    if (process.platform === "win32") {
      const tarExe = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe")
      const unpacked = path.join(root, "unpacked")
      await mkdir(unpacked, { recursive: true })
      const fd = openSync(outA, "r")
      let tarRes
      try {
        tarRes = spawnSync(tarExe, ["-xf", "-"], {
          cwd: unpacked,
          stdio: [fd, "pipe", "pipe"],
          windowsHide: true,
        })
      } finally {
        closeSync(fd)
      }
      assert.equal(tarRes.status, 0, `tar.exe -xf - failed: ${tarRes.stderr?.toString("utf8")}`)
      assert.equal(
        await readFile(path.join(unpacked, "plugins", "codenomad", "plugin.mjs"), "utf8"),
        'export const feature = "codenomad";\n',
      )
      assert.equal(
        await readFile(path.join(unpacked, "public", "index.html"), "utf8"),
        "<!doctype html><title>CodeNomad</title>\n",
      )
    }
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})

test("stages a Brotli-only Rune module and refuses a missing or incomplete one", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "cn-pkg-brotli-"))
  try {
    const fromDir = await createFakeSource(root)
    const publicDir = path.join(fromDir, "public")
    const file = path.join(publicDir, "app_bg.wasm.br")
    const raw = Buffer.alloc(1024)
    const compressed = brotliCompressSync(raw)
    await rm(path.join(publicDir, "app_bg.wasm"))
    const manifestFile = path.join(publicDir, "bundle-manifest.json")
    const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex")
    const glue = await readFile(path.join(publicDir, "snippets", "glue.js"))
    const declaration = await readFile(path.join(publicDir, "app.d.ts"))
    const manifest = JSON.stringify({
      wasmStorage: "brotli",
      files: [
        { file: "app_bg.wasm", raw: raw.length, brotli: compressed.length, sha256: sha256(raw) },
        { file: "app.d.ts", raw: declaration.length, sha256: sha256(declaration) },
        { file: "snippets/glue.js", raw: glue.length, sha256: sha256(glue) },
      ],
      compressed: [{ file: "app_bg.wasm.br", encoding: "br", for: "app_bg.wasm", bytes: compressed.length, sha256: sha256(compressed) }],
    })
    await writeFile(manifestFile, manifest)
    const stage = (dir) => packageWindowsInstaller({ fromDir, stageOnly: true, stageDir: path.join(root, dir) })
    await assert.rejects(() => stage("missing"), /app_bg\.wasm\.br/)
    await writeFile(file, compressed.subarray(0, -1))
    await assert.rejects(() => stage("truncated"), /Invalid Brotli WASM/)
    const corrupted = Buffer.from(compressed)
    corrupted[0] ^= 1
    await writeFile(file, corrupted)
    await assert.rejects(() => stage("corrupted"), /Invalid Brotli WASM/)
    await writeFile(file, compressed)
    await writeFile(manifestFile, manifest + " ".repeat(64 * 1024))
    await assert.rejects(() => stage("oversized"), /Invalid Brotli WASM/)
    await writeFile(manifestFile, manifest)
    await stage("complete")
    assert.deepEqual(await readFile(path.join(root, "complete", "public", "app_bg.wasm.br")), compressed)
    await assert.rejects(readFile(path.join(root, "complete", "public", "app_bg.wasm")), { code: "ENOENT" })
    await writeFile(path.join(publicDir, "snippets", "glue.js"), Buffer.alloc(glue.length))
    await assert.rejects(() => stage("corrupted-snippet"), /Invalid raw.*snippets\/glue\.js/)
    await writeFile(path.join(publicDir, "snippets", "glue.js"), glue)
    await rm(path.join(publicDir, "app.js"))
    await assert.rejects(() => stage("missing-glue"), /app\.js/)
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})

test("rejects missing required binaries, missing plugins, forbidden junk/PDB files and incomplete public bundles", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "cn-pkg-err-"))
  try {
    // Missing server binary
    const missingServer = await createFakeSource(path.join(root, "case-server"))
    await rm(path.join(missingServer, "codenomad-rs.exe"))
    await assert.rejects(
      () => packageWindowsInstaller({ fromDir: missingServer, out: path.join(root, "a.zip") }),
      /Missing required file: codenomad-rs\.exe/,
    )

    // Missing required plugin
    const missingPlugin = await createFakeSource(path.join(root, "case-plugin"))
    await rm(path.join(missingPlugin, "plugins", "codenomad", "plugin.mjs"))
    await assert.rejects(
      () => packageWindowsInstaller({ fromDir: missingPlugin, out: path.join(root, "b.zip") }),
      /Missing required plugin payload: plugins\/codenomad\/plugin\.mjs/,
    )

    // Forbidden .pdb inside public/
    const dirtyPublic = await createFakeSource(path.join(root, "case-pdb"))
    await writeFile(path.join(dirtyPublic, "public", "leftover.pdb"), "pdb")
    await assert.rejects(
      () => packageWindowsInstaller({ fromDir: dirtyPublic, out: path.join(root, "c.zip") }),
      /Forbidden debug\/cache file in public\/: public\/leftover\.pdb/,
    )

    // Unexpected stray file inside plugins/
    const dirtyPlugin = await createFakeSource(path.join(root, "case-stray-plugin"))
    await writeFile(path.join(dirtyPlugin, "plugins", "codenomad", "extra.map"), "{}")
    await assert.rejects(
      () => packageWindowsInstaller({ fromDir: dirtyPlugin, out: path.join(root, "d.zip") }),
      /Forbidden entry in plugins\/codenomad: extra\.map/,
    )

    // Incomplete Rune web bundle (boot.js without app_bg.wasm)
    const halfRune = await createFakeSource(path.join(root, "case-half-rune"))
    await rm(path.join(halfRune, "public", "app_bg.wasm"))
    await assert.rejects(
      () => packageWindowsInstaller({ fromDir: halfRune, out: path.join(root, "e.zip") }),
      /Incomplete Rune web bundle/,
    )

    // Test-support Rune web bundle rejected
    const testSupportWeb = await createFakeSource(path.join(root, "case-test-support"))
    await writeFile(
      path.join(testSupportWeb, "public", "bundle-manifest.json"),
      JSON.stringify({ testSupport: true }),
    )
    await assert.rejects(
      () => packageWindowsInstaller({ fromDir: testSupportWeb, out: path.join(root, "ts.zip") }),
      /test-support/,
    )

    // Dynamic CRT executable rejected by default
    const dynCrt = await createFakeSource(path.join(root, "case-crt"), {
      dlls: ["KERNEL32.dll", "vcruntime140.dll"],
    })
    await assert.rejects(
      () => packageWindowsInstaller({ fromDir: dynCrt, out: path.join(root, "f.zip") }),
      /vcruntime140\.dll/,
    )
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})

test("CLI supports --stage-only, --no-public, and refuses to clobber non-empty stage dir without --clean-stage", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "cn-pkg-cli-"))
  try {
    const fromDir = await createFakeSource(root, { includePublic: true })
    const stageDir = path.join(root, "stage")
    const stdout = execFileSync(
      process.execPath,
      [SCRIPT_PATH, "--from-dir", fromDir, "--no-public", "--stage-only", "--stage-dir", stageDir],
      { encoding: "utf8", windowsHide: true },
    )
    const summary = JSON.parse(stdout.trim())
    assert.equal(summary.payloadZip, null)
    assert.equal(summary.publicFiles, 0)
    assert.equal(summary.files, 3) // 2 exes + 1 codenomad/plugin.mjs

    // Re-running on non-empty stageDir without --clean-stage fails closed.
    const failed = spawnSync(
      process.execPath,
      [SCRIPT_PATH, "--from-dir", fromDir, "--no-public", "--stage-only", "--stage-dir", stageDir],
      { encoding: "utf8", windowsHide: true },
    )
    assert.notEqual(failed.status, 0)
    assert.match(failed.stderr, /not empty/)

    // Zipping the staged directory directly produces valid entries without public/.
    const zipBytes = await createDeterministicZip(stageDir)
    const names = listZipEntries(zipBytes).map((e) => e.name)
    assert.equal(names.some((n) => n.startsWith("public/")), false)
    assert.ok(names.includes("codenomad-rune.exe"))
    assert.ok(names.includes("codenomad-rs.exe"))

    // Symlink check on Unix (and Windows if Developer Mode permits symlink creation).
    const linkCase = await createFakeSource(path.join(root, "case-link"))
    let symlinkCreated = false
    try {
      await symlink(path.join(linkCase, "public", "index.html"), path.join(linkCase, "public", "alias.html"))
      symlinkCreated = true
    } catch {
      symlinkCreated = false
    }
    if (symlinkCreated) {
      await assert.rejects(
        () => packageWindowsInstaller({ fromDir: linkCase, out: path.join(root, "link.zip") }),
        /Symlink not allowed/,
      )
    }
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})
