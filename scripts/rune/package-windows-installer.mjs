// Assemble, verify and zip the Windows installer payload (`payload.zip`) for `codenomad-rune-setup`.
import { spawnSync } from "node:child_process"
import { randomUUID } from "node:crypto"
import { lstat, mkdir, mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import { REQUIRED_PLUGIN_FEATURES } from "./package-payload.mjs"
import { assertStaticCrtPe, assertWindowSubsystemPe, inspectPeImports } from "./windows-installer/pe.mjs"
import {
  REQUIRED_EXECUTABLES,
  assertRegularNonEmptyFile,
  pathsOverlap,
  stageInstallerPayload,
} from "./windows-installer/staging.mjs"
import {
  createDeterministicZip,
  encodeDosDateTime,
  encodePayloadZip,
  listZipEntries,
} from "./windows-installer/zip.mjs"

const REPO_ROOT = fileURLToPath(new URL("../../", import.meta.url))

export {
  REQUIRED_EXECUTABLES,
  REQUIRED_PLUGIN_FEATURES,
  assertStaticCrtPe,
  assertWindowSubsystemPe,
  createDeterministicZip,
  encodeDosDateTime,
  encodePayloadZip,
  inspectPeImports,
  listZipEntries,
  stageInstallerPayload,
}

async function atomicWriteFile(destPath, buffer) {
  await mkdir(path.dirname(destPath), { recursive: true })
  const tmp = `${destPath}.tmp-${randomUUID()}`
  try {
    await writeFile(tmp, buffer)
    await rename(tmp, destPath)
  } catch (error) {
    await rm(tmp, { force: true })
    throw error
  }
}

async function resolveInputs(opts) {
  const fromDir = opts.fromDir ? path.resolve(opts.fromDir) : null
  let runeExe = opts.runeExe ? path.resolve(opts.runeExe) : null
  if (!runeExe && fromDir) {
    const renamed = path.join(fromDir, "CodeNomad.exe")
    const hasRenamed = await lstat(renamed).then(() => true, () => false)
    runeExe = hasRenamed ? renamed : path.join(fromDir, "codenomad-rune.exe")
  }
  const serverExe = opts.serverExe
    ? path.resolve(opts.serverExe)
    : fromDir
      ? path.join(fromDir, "codenomad-rs.exe")
      : null
  const pluginsDir = opts.pluginsDir
    ? path.resolve(opts.pluginsDir)
    : fromDir
      ? path.join(fromDir, "plugins")
      : null
  let publicDir = null
  if (!opts.noPublic) {
    if (opts.publicDir) {
      publicDir = path.resolve(opts.publicDir)
    } else if (fromDir) {
      const candidate = path.join(fromDir, "public")
      const exists = await lstat(candidate).then(() => true, () => false)
      if (exists) publicDir = candidate
    }
  }
  return { runeExe, serverExe, pluginsDir, publicDir }
}

async function repoConfigEnablesStaticCrt() {
  try {
    const cfg = await readFile(path.join(REPO_ROOT, ".cargo", "config.toml"), "utf8")
    return cfg.includes("target-feature=+crt-static")
  } catch {
    return false
  }
}

async function ensureStaticCrtFlags(env) {
  if (env.CARGO_ENCODED_RUSTFLAGS && /\+crt-static\b/.test(env.CARGO_ENCODED_RUSTFLAGS)) return
  if (env.RUSTFLAGS !== undefined) {
    if (!/\+crt-static\b/.test(env.RUSTFLAGS)) {
      env.RUSTFLAGS = env.RUSTFLAGS.trim()
        ? `${env.RUSTFLAGS} -C target-feature=+crt-static`
        : "-C target-feature=+crt-static"
    }
    return
  }
  if (await repoConfigEnablesStaticCrt()) return
  for (const key of [
    "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS",
    "CARGO_TARGET_AARCH64_PC_WINDOWS_MSVC_RUSTFLAGS",
  ]) {
    const existing = env[key] ?? ""
    if (!/\+crt-static\b/.test(existing)) {
      env[key] = existing ? `${existing} -C target-feature=+crt-static` : "-C target-feature=+crt-static"
    }
  }
}

export function validateCargoProfile(profile) {
  const value = (profile ?? "release").trim()
  if (!/^[a-zA-Z0-9][a-zA-Z0-9_-]*$/.test(value)) {
    throw new Error(`Invalid --profile name: ${profile}`)
  }
  return value
}

async function buildSetupBinary({ payloadZip, version, setupOut, skipPeCheck, offline, profile }) {
  if (process.platform !== "win32") {
    throw new Error("--build-setup must run on a Windows host (winresource embeds the setup manifest)")
  }
  const cargoProfile = validateCargoProfile(profile)
  const env = { ...process.env, CODENOMAD_RUNE_SETUP_PAYLOAD: payloadZip }
  if (!skipPeCheck) await ensureStaticCrtFlags(env)
  if (version !== undefined) {
    const trimmed = version.trim()
    if (!trimmed) throw new Error("--version must not be empty")
    env.CODENOMAD_RUNE_VERSION = trimmed
  }
  const cargoArgs = [
    "build",
    "--profile",
    cargoProfile,
    "--locked",
    ...(offline ? ["--offline"] : []),
    "--message-format=json-render-diagnostics",
    "-p",
    "codenomad-rune-setup",
  ]
  const res = spawnSync("cargo", cargoArgs, {
    cwd: REPO_ROOT,
    env,
    stdio: ["ignore", "pipe", "inherit"],
    encoding: "utf8",
    windowsHide: true,
    maxBuffer: 16 * 1024 * 1024,
  })
  if (res.error) throw res.error
  if (res.status !== 0) {
    throw new Error(`cargo ${cargoArgs.join(" ")} exited with status ${res.status}`)
  }
  let builtExe = null
  for (const line of (res.stdout ?? "").split(/\r?\n/)) {
    if (!line.startsWith("{")) continue
    let msg
    try {
      msg = JSON.parse(line)
    } catch {
      continue
    }
    if (
      msg.reason === "compiler-artifact" &&
      msg.target?.name === "codenomad-rune-setup" &&
      Array.isArray(msg.target?.kind) &&
      msg.target.kind.includes("bin") &&
      typeof msg.executable === "string"
    ) {
      builtExe = msg.executable
    }
  }
  if (!builtExe) {
    throw new Error("Cargo build succeeded without reporting a codenomad-rune-setup executable artifact")
  }
  return { builtExe, setupOut: setupOut ? path.resolve(setupOut) : null, skipPeCheck }
}

export async function packageWindowsInstaller(opts) {
  const inputs = await resolveInputs(opts)
  if (opts.stageOnly) {
    if (!opts.stageDir) throw new Error("--stage-only requires --stage-dir <path>")
    if (opts.buildSetup || opts.out || opts.setupOut) {
      throw new Error("--stage-only cannot be combined with --out, --build-setup or --setup-out")
    }
    return await stageInstallerPayload({
      ...inputs,
      stageDir: path.resolve(opts.stageDir),
      cleanStage: Boolean(opts.cleanStage),
      skipPeCheck: Boolean(opts.skipPeCheck),
    })
  }

  const sourceDateEpoch = opts.sourceDateEpoch ?? process.env.SOURCE_DATE_EPOCH
  encodeDosDateTime(sourceDateEpoch)
  if (opts.buildSetup) validateCargoProfile(opts.profile)
  const outZip = path.resolve(opts.out ?? path.join(REPO_ROOT, "target/rune-windows-installer/payload.zip"))
  const setupOutPath = opts.setupOut ? path.resolve(opts.setupOut) : null
  for (const [label, src] of [
    ["--rune-exe", inputs.runeExe],
    ["--server-exe", inputs.serverExe],
    ["--plugins-dir", inputs.pluginsDir],
    ...(inputs.publicDir ? [["--public-dir", inputs.publicDir]] : []),
  ]) {
    if (src && pathsOverlap(outZip, src)) {
      throw new Error(`Output archive (${outZip}) must not overlap ${label} (${src})`)
    }
    if (setupOutPath && src && pathsOverlap(setupOutPath, src)) {
      throw new Error(`Setup output (${setupOutPath}) must not overlap ${label} (${src})`)
    }
  }
  if (setupOutPath && pathsOverlap(setupOutPath, outZip)) {
    throw new Error(`Setup output (${setupOutPath}) must not overlap --out (${outZip})`)
  }
  const ownedTemp = !opts.stageDir
  const stageDir = ownedTemp
    ? await mkdtemp(path.join(os.tmpdir(), "codenomad-rune-stage-"))
    : path.resolve(opts.stageDir)

  try {
    const staged = await stageInstallerPayload({
      ...inputs,
      stageDir,
      cleanStage: ownedTemp ? true : Boolean(opts.cleanStage),
      skipPeCheck: Boolean(opts.skipPeCheck),
    })
    const zipBuffer = encodePayloadZip(stageDir, staged.files, sourceDateEpoch)
    await atomicWriteFile(outZip, zipBuffer)

    let setupExe = null
    if (opts.buildSetup) {
      const built = await buildSetupBinary({
        payloadZip: outZip,
        version: opts.version,
        setupOut: setupOutPath,
        skipPeCheck: Boolean(opts.skipPeCheck),
        offline: Boolean(opts.offline),
        profile: opts.profile,
      })
      await assertRegularNonEmptyFile(built.builtExe, "codenomad-rune-setup.exe")
      if (!built.skipPeCheck) await assertStaticCrtPe(built.builtExe, "codenomad-rune-setup.exe")
      if (built.setupOut && built.setupOut !== built.builtExe) {
        await atomicWriteFile(built.setupOut, await readFile(built.builtExe))
      }
      setupExe = built.setupOut || built.builtExe
    }
    return { ...staged, payloadZip: outZip, payloadBytes: zipBuffer.length, setupExe }
  } finally {
    if (ownedTemp) await rm(stageDir, { recursive: true, force: true })
  }
}

const USAGE = `Usage: node scripts/rune/package-windows-installer.mjs [options]

Inputs:
  --from-dir <dir>       Folder holding codenomad-rune.exe, codenomad-rs.exe, plugins/, [public/]
  --rune-exe <path>      Explicit path to codenomad-rune.exe
  --server-exe <path>    Explicit path to codenomad-rs.exe
  --plugins-dir <dir>    Explicit path to bundled OpenCode plugins directory
  --public-dir <dir>     Optional Web/WASM UI bundle directory (included as public/)
  --no-public            Omit public/ even when present under --from-dir

Outputs & actions:
  --stage-only           Populate and verify --stage-dir without creating payload.zip
  --stage-dir <dir>      Explicit staging directory (use --clean-stage to replace contents)
  --clean-stage          Clear an existing non-empty --stage-dir before staging
  --out <path>           Output path for payload.zip (default: target/rune-windows-installer/payload.zip)
  --build-setup          Build codenomad-rune-setup.exe embedding payload.zip via Cargo
  --profile <name>       Cargo profile for --build-setup (default: release; use dist for LTO+strip)
  --setup-out <path>     Copy the built codenomad-rune-setup.exe to this path
  --version <semver>     Version passed to CODENOMAD_RUNE_VERSION when building setup
  --source-date-epoch N  UTC Unix seconds for ZIP entry mtimes (defaults to SOURCE_DATE_EPOCH or 1980-01-01)
  --offline              Pass --offline to Cargo when --build-setup is set
  --skip-pe-check        Skip the PE +crt-static import table check
  -h, --help             Show this help
`

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const { values } = parseArgs({
    options: {
      "from-dir": { type: "string" },
      "rune-exe": { type: "string" },
      "server-exe": { type: "string" },
      "plugins-dir": { type: "string" },
      "public-dir": { type: "string" },
      "no-public": { type: "boolean", default: false },
      "stage-only": { type: "boolean", default: false },
      "stage-dir": { type: "string" },
      "clean-stage": { type: "boolean", default: false },
      out: { type: "string" },
      "build-setup": { type: "boolean", default: false },
      profile: { type: "string" },
      "setup-out": { type: "string" },
      version: { type: "string" },
      "source-date-epoch": { type: "string" },
      offline: { type: "boolean", default: false },
      "skip-pe-check": { type: "boolean", default: false },
      help: { type: "boolean", short: "h", default: false },
    },
  })
  if (values.help) {
    process.stdout.write(USAGE)
    process.exit(0)
  }
  const result = await packageWindowsInstaller({
    fromDir: values["from-dir"],
    runeExe: values["rune-exe"],
    serverExe: values["server-exe"],
    pluginsDir: values["plugins-dir"],
    publicDir: values["public-dir"],
    noPublic: values["no-public"],
    stageOnly: values["stage-only"],
    stageDir: values["stage-dir"],
    cleanStage: values["clean-stage"],
    out: values.out,
    buildSetup: values["build-setup"],
    profile: values.profile,
    setupOut: values["setup-out"],
    version: values.version,
    sourceDateEpoch: values["source-date-epoch"],
    offline: values.offline,
    skipPeCheck: values["skip-pe-check"],
  })
  console.log(
    JSON.stringify({
      payloadZip: result.payloadZip ?? null,
      payloadBytes: result.payloadBytes ?? null,
      stageDir: values["stage-only"] || values["stage-dir"] ? result.stageDir : null,
      files: result.files.length,
      plugins: result.plugins.length,
      publicFiles: result.publicFilesCount,
      setupExe: result.setupExe ?? null,
    }),
  )
}
