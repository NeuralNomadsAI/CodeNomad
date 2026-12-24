// Package standalone `codenomad-rs` + `public/` into a `.tar.gz` (Unix) or `.zip` (Windows).
// Uses Node built-ins and the platform `tar` for Unix archives.
import { execFileSync } from "node:child_process"
import { createHash, randomUUID } from "node:crypto"
import {
  chmodSync,
  copyFileSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs"
import os from "node:os"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { parseArgs } from "node:util"
import { assertServerPayload } from "./package-payload.mjs"
import { encodePayloadZip } from "./package-windows-installer.mjs"

function copyTreeWithoutSymlinks(srcDir, stage, relative, files) {
  mkdirSync(path.join(stage, relative), { recursive: true })
  for (const entry of readdirSync(srcDir)) {
    const src = path.join(srcDir, entry)
    const dest = `${relative}/${entry}`
    const info = lstatSync(src)
    if (info.isSymbolicLink()) {
      throw new Error(`Refusing symlink inside standalone server bundle: ${src}`)
    }
    if (info.isDirectory()) {
      copyTreeWithoutSymlinks(src, stage, dest, files)
    } else if (info.isFile()) {
      copyFileSync(src, path.join(stage, dest))
      files.push(dest)
    }
  }
}

// The updaters up to 2.0.7 and the install scripts they shipped with refuse an archive without this file.
const PLACEHOLDER = "plugins/codenomad/plugin.mjs"

export function packageStandaloneServer({ serverExe, publicDir, outPath }) {
  if (!serverExe || !publicDir || !outPath) {
    throw new Error("Usage: package-server.mjs --server-exe <path> --public-dir <dir> --out <archive>")
  }
  const exeInfo = lstatSync(serverExe)
  if (!exeInfo.isFile() || exeInfo.isSymbolicLink()) {
    throw new Error(`Server binary must be a regular file: ${serverExe}`)
  }
  if (!lstatSync(publicDir).isDirectory()) throw new Error(`Expected a directory: ${publicDir}`)

  const isZip = outPath.toLowerCase().endsWith(".zip")
  const isTarGz = outPath.toLowerCase().endsWith(".tar.gz")
  if (!isZip && !isTarGz) {
    throw new Error(`Unsupported server archive extension (expected .tar.gz or .zip): ${outPath}`)
  }

  const absOut = path.resolve(outPath)
  const tmp = `${absOut}.tmp-${randomUUID()}`
  const stage = mkdtempSync(path.join(os.tmpdir(), "cn-server-pkg-"))
  try {
    const binName = isZip ? "codenomad-rs.exe" : "codenomad-rs"
    const stagedBin = path.join(stage, binName)
    copyFileSync(serverExe, stagedBin)
    if (!isZip && process.platform !== "win32") {
      chmodSync(stagedBin, 0o755)
    }
    const files = [binName]
    copyTreeWithoutSymlinks(publicDir, stage, "public", files)
    mkdirSync(path.dirname(path.join(stage, PLACEHOLDER)), { recursive: true })
    writeFileSync(path.join(stage, PLACEHOLDER), "// CodeNomad ships no OpenCode plugin.\n")
    files.push(PLACEHOLDER)
    assertServerPayload(stage, files, true)

    mkdirSync(path.dirname(absOut), { recursive: true })
    let bytes
    if (isZip) {
      bytes = encodePayloadZip(stage, files, process.env.SOURCE_DATE_EPOCH)
      writeFileSync(tmp, bytes)
    } else {
      // GNU tar reads a drive letter in the archive name as `host:file`: name it from its folder.
      // bsdtar would add macOS metadata entries to the archive.
      const bare = process.platform === "darwin" ? ["--no-xattrs", "--no-mac-metadata"] : []
      execFileSync("tar", [...bare, "-czf", `./${path.basename(tmp)}`, "-C", path.resolve(stage), binName, "public", "plugins"], {
        cwd: path.dirname(absOut),
        windowsHide: true,
      })
      bytes = readFileSync(tmp)
    }

    const sha256 = createHash("sha256").update(bytes).digest("hex")
    renameSync(tmp, absOut)
    return { outPath: absOut, size: bytes.length, sha256 }
  } finally {
    rmSync(tmp, { force: true })
    rmSync(stage, { recursive: true, force: true })
  }
}

function runCli(argv) {
  const { values } = parseArgs({
    args: argv,
    options: {
      "server-exe": { type: "string" },
      "public-dir": { type: "string" },
      out: { type: "string" },
    },
  })
  const result = packageStandaloneServer({
    serverExe: values["server-exe"],
    publicDir: values["public-dir"],
    outPath: values.out,
  })
  console.log(`Packaged ${path.basename(result.outPath)} (${result.size} bytes, sha256:${result.sha256})`)
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  runCli(process.argv.slice(2))
}
