// Package standalone `codenomad-rs` + `public/` + `plugins/` into a `.tar.gz` (Unix) or `.zip` (Windows).
// Zero external dependencies: uses Node built-ins plus platform `tar` / PowerShell `Compress-Archive`.
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import {
  chmodSync,
  copyFileSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
} from "node:fs"
import os from "node:os"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { parseArgs } from "node:util"

function copyTreeWithoutSymlinks(srcDir, dstDir) {
  mkdirSync(dstDir, { recursive: true })
  for (const entry of readdirSync(srcDir)) {
    const src = path.join(srcDir, entry)
    const dst = path.join(dstDir, entry)
    const info = lstatSync(src)
    if (info.isSymbolicLink()) {
      throw new Error(`Refusing symlink inside standalone server bundle: ${src}`)
    }
    if (info.isDirectory()) {
      copyTreeWithoutSymlinks(src, dst)
    } else if (info.isFile()) {
      copyFileSync(src, dst)
    }
  }
}

export function packageStandaloneServer({ serverExe, publicDir, pluginsDir, outPath }) {
  if (!serverExe || !publicDir || !pluginsDir || !outPath) {
    throw new Error("Usage: package-server.mjs --server-exe <path> --public-dir <dir> --plugins-dir <dir> --out <archive>")
  }
  const exeInfo = lstatSync(serverExe)
  if (!exeInfo.isFile() || exeInfo.isSymbolicLink()) {
    throw new Error(`Server binary must be a regular file: ${serverExe}`)
  }
  if (!statSync(path.join(publicDir, "index.html")).isFile()) {
    throw new Error(`WebAssembly UI bundle missing index.html: ${publicDir}`)
  }
  if (!statSync(pluginsDir).isDirectory()) {
    throw new Error(`Bundled plugins directory missing: ${pluginsDir}`)
  }

  const isZip = outPath.toLowerCase().endsWith(".zip")
  const isTarGz = outPath.toLowerCase().endsWith(".tar.gz")
  if (!isZip && !isTarGz) {
    throw new Error(`Unsupported server archive extension (expected .tar.gz or .zip): ${outPath}`)
  }

  const stage = mkdtempSync(path.join(os.tmpdir(), "cn-server-pkg-"))
  try {
    const binName = isZip ? "codenomad-rs.exe" : "codenomad-rs"
    const stagedBin = path.join(stage, binName)
    copyFileSync(serverExe, stagedBin)
    if (!isZip && process.platform !== "win32") {
      chmodSync(stagedBin, 0o755)
    }
    copyTreeWithoutSymlinks(publicDir, path.join(stage, "public"))
    copyTreeWithoutSymlinks(pluginsDir, path.join(stage, "plugins"))

    const absOut = path.resolve(outPath)
    mkdirSync(path.dirname(absOut), { recursive: true })
    rmSync(absOut, { force: true })

    if (isZip) {
      const psExe = process.platform === "win32" ? "powershell.exe" : "pwsh"
      const psScript = [
        "$ErrorActionPreference = 'Stop'",
        "Add-Type -AssemblyName System.IO.Compression.FileSystem",
        "[System.IO.Compression.ZipFile]::CreateFromDirectory($env:CN_ZIP_SRC, $env:CN_ZIP_OUT, [System.IO.Compression.CompressionLevel]::Optimal, $false)",
      ].join("; ")
      execFileSync(psExe, ["-NoProfile", "-Command", psScript], {
        env: { ...process.env, CN_ZIP_SRC: stage, CN_ZIP_OUT: absOut },
        windowsHide: true,
      })
    } else {
      // GNU tar reads a drive letter in the archive name as `host:file`: name it from its folder.
      execFileSync("tar", ["-czf", `./${path.basename(absOut)}`, "-C", path.resolve(stage), binName, "public", "plugins"], {
        cwd: path.dirname(absOut),
        windowsHide: true,
      })
    }

    const bytes = readFileSync(absOut)
    const sha256 = createHash("sha256").update(bytes).digest("hex")
    return { outPath: absOut, size: bytes.length, sha256 }
  } finally {
    rmSync(stage, { recursive: true, force: true })
  }
}

function runCli(argv) {
  const { values } = parseArgs({
    args: argv,
    options: {
      "server-exe": { type: "string" },
      "public-dir": { type: "string" },
      "plugins-dir": { type: "string" },
      out: { type: "string" },
    },
  })
  const result = packageStandaloneServer({
    serverExe: values["server-exe"],
    publicDir: values["public-dir"],
    pluginsDir: values["plugins-dir"],
    outPath: values.out,
  })
  console.log(`Packaged ${path.basename(result.outPath)} (${result.size} bytes, sha256:${result.sha256})`)
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  runCli(process.argv.slice(2))
}
