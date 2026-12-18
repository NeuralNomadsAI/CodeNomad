// Stage and validate Windows installer payload files (executables, plugins and optional public/).
import { copyFile, lstat, mkdir, readdir, rm } from "node:fs/promises"
import path from "node:path"
import { assertServerPayload, REQUIRED_PLUGIN_FEATURES } from "../package-payload.mjs"
import { assertStaticCrtPe, assertWindowSubsystemPe } from "./pe.mjs"

export const REQUIRED_EXECUTABLES = ["CodeNomad.exe", "codenomad-rs.exe"]
const OPTIONAL_PLUGIN_FILES = new Map([["missions", new Set(["provider.mjs"])]])
const FORBIDDEN_EXTENSIONS = new Set([
  ".pdb", ".d", ".ilk", ".exp", ".lib", ".obj", ".o", ".rlib", ".rmeta",
  ".map", ".log", ".tmp", ".bak", ".ts", ".tsx", ".mts", ".cts",
])
const FORBIDDEN_NAMES = new Set([
  "thumbs.db", "desktop.ini", ".ds_store", "__macosx", "node_modules", ".git", ".cache",
])

function isForbiddenEntryName(name) {
  const lower = name.toLowerCase()
  if (lower.startsWith(".") || FORBIDDEN_NAMES.has(lower) || lower.endsWith(".d.ts")) return true
  const ext = path.extname(lower)
  return ext !== "" && FORBIDDEN_EXTENSIONS.has(ext)
}

export async function assertRegularNonEmptyFile(filePath, label) {
  let info
  try {
    info = await lstat(filePath)
  } catch (error) {
    if (error && error.code === "ENOENT") throw new Error(`Missing required file: ${label} (${filePath})`)
    throw error
  }
  if (info.isSymbolicLink()) throw new Error(`Symlink not allowed for ${label}: ${filePath}`)
  if (!info.isFile()) throw new Error(`Expected a regular file for ${label}: ${filePath}`)
  if (info.size === 0) throw new Error(`Required file is empty: ${label} (${filePath})`)
  return info.size
}

async function assertPlainDirectory(dirPath, label) {
  let info
  try {
    info = await lstat(dirPath)
  } catch (error) {
    if (error && error.code === "ENOENT") throw new Error(`Missing required directory: ${label} (${dirPath})`)
    throw error
  }
  if (info.isSymbolicLink()) throw new Error(`Symlink not allowed for ${label}: ${dirPath}`)
  if (!info.isDirectory()) throw new Error(`Expected a directory for ${label}: ${dirPath}`)
}

async function copyPublicTree(sourceDir, destDir, rel = "") {
  const current = rel ? path.join(sourceDir, rel) : sourceDir
  const entries = (await readdir(current, { withFileTypes: true })).sort((a, b) =>
    a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
  )
  await mkdir(rel ? path.join(destDir, rel) : destDir, { recursive: true })
  let count = 0
  for (const entry of entries) {
    const childRel = rel ? `${rel}/${entry.name}` : entry.name
    const srcPath = path.join(current, entry.name)
    if (entry.isSymbolicLink()) throw new Error(`Symlink not allowed in public/: public/${childRel}`)
    // wasm-bindgen emits .d.ts (and bundle-web.mjs may compress them to .d.ts.br); omit declarations.
    const lowerName = entry.name.toLowerCase()
    if (entry.isFile() && (lowerName.endsWith(".d.ts") || lowerName.endsWith(".d.ts.br"))) continue
    if (isForbiddenEntryName(entry.name)) {
      throw new Error(`Forbidden debug/cache file in public/: public/${childRel}`)
    }
    if (entry.isDirectory()) {
      count += await copyPublicTree(sourceDir, destDir, childRel)
    } else if (entry.isFile()) {
      await assertRegularNonEmptyFile(srcPath, `public/${childRel}`)
      await copyFile(srcPath, path.join(destDir, childRel))
      count++
    } else {
      throw new Error(`Unsupported entry in public/: public/${childRel}`)
    }
  }
  return count
}

async function stagePlugins(pluginsDir, destPluginsDir) {
  await assertPlainDirectory(pluginsDir, "plugins")
  const topEntries = await readdir(pluginsDir, { withFileTypes: true })
  const requiredFeatures = new Set(REQUIRED_PLUGIN_FEATURES)
  const allowedFeatures = new Set([...REQUIRED_PLUGIN_FEATURES, ...OPTIONAL_PLUGIN_FILES.keys()])
  const presentOptional = new Set()
  for (const entry of topEntries) {
    if (entry.isSymbolicLink()) throw new Error(`Symlink not allowed in plugins/: ${entry.name}`)
    if (isForbiddenEntryName(entry.name) || !entry.isDirectory() || !allowedFeatures.has(entry.name)) {
      throw new Error(`Unexpected entry in plugins/: ${entry.name}`)
    }
    if (!requiredFeatures.has(entry.name)) presentOptional.add(entry.name)
  }
  const featuresToStage = [
    ...REQUIRED_PLUGIN_FEATURES,
    ...[...presentOptional].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)),
  ]
  const staged = []
  for (const feature of featuresToStage) {
    const required = requiredFeatures.has(feature)
    const srcFeatureDir = path.join(pluginsDir, feature)
    await assertPlainDirectory(srcFeatureDir, `plugins/${feature}`)
    const files = (await readdir(srcFeatureDir, { withFileTypes: true })).sort((a, b) =>
      a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
    )
    const optionalSet = OPTIONAL_PLUGIN_FILES.get(feature) ?? new Set()
    const destFeatureDir = path.join(destPluginsDir, feature)
    await mkdir(destFeatureDir, { recursive: true })
    for (const entry of files) {
      if (entry.isSymbolicLink()) {
        throw new Error(`Symlink not allowed in plugins/${feature}: ${entry.name}`)
      }
      if (!entry.isFile() || isForbiddenEntryName(entry.name)) {
        throw new Error(`Forbidden entry in plugins/${feature}: ${entry.name}`)
      }
      if ((!required || entry.name !== "plugin.mjs") && !optionalSet.has(entry.name)) {
        throw new Error(`Unexpected file in plugins/${feature}: ${entry.name}`)
      }
      const srcFile = path.join(srcFeatureDir, entry.name)
      await assertRegularNonEmptyFile(srcFile, `plugins/${feature}/${entry.name}`)
      await copyFile(srcFile, path.join(destFeatureDir, entry.name))
      staged.push(`plugins/${feature}/${entry.name}`)
    }
  }
  return staged
}

export async function collectFilesSorted(rootDir, rel = "") {
  const current = rel ? path.join(rootDir, rel) : rootDir
  const entries = (await readdir(current, { withFileTypes: true })).sort((a, b) =>
    a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
  )
  const out = []
  for (const entry of entries) {
    if (entry.isSymbolicLink()) throw new Error(`Symlink found in staged payload: ${rel}/${entry.name}`)
    if (isForbiddenEntryName(entry.name)) {
      throw new Error(`Forbidden file found in staged payload: ${rel ? `${rel}/` : ""}${entry.name}`)
    }
    const posixRel = rel ? `${rel}/${entry.name}` : entry.name
    if (entry.isDirectory()) {
      out.push(...(await collectFilesSorted(rootDir, posixRel)))
    } else if (entry.isFile()) {
      out.push(posixRel)
    } else {
      throw new Error(`Unsupported file type in staged payload: ${posixRel}`)
    }
  }
  return out
}

export function pathsOverlap(a, b) {
  const norm = (p) => {
    const resolved = path.resolve(p)
    return process.platform === "win32" ? resolved.toLowerCase() : resolved
  }
  const pa = norm(a)
  const pb = norm(b)
  const relAB = path.relative(pa, pb)
  const relBA = path.relative(pb, pa)
  return (
    relAB === "" ||
    (!relAB.startsWith("..") && !path.isAbsolute(relAB)) ||
    (!relBA.startsWith("..") && !path.isAbsolute(relBA))
  )
}

/**
 * Stages and validates the Windows installer directory (`codenomad-rune.exe`, `codenomad-rs.exe`,
 * `plugins/`, optional `public/`).
 */
export async function stageInstallerPayload(options) {
  const {
    runeExe,
    serverExe,
    pluginsDir,
    publicDir = null,
    stageDir,
    cleanStage = false,
    skipPeCheck = false,
  } = options
  if (!runeExe) throw new Error("Missing --rune-exe (or --from-dir containing CodeNomad.exe or codenomad-rune.exe)")
  if (!serverExe) throw new Error("Missing --server-exe (or --from-dir containing codenomad-rs.exe)")
  if (!pluginsDir) throw new Error("Missing --plugins-dir (or --from-dir containing plugins/)")
  if (!stageDir) throw new Error("Missing stageDir")
  for (const [label, src] of [
    ["--rune-exe", runeExe],
    ["--server-exe", serverExe],
    ["--plugins-dir", pluginsDir],
    ...(publicDir ? [["--public-dir", publicDir]] : []),
  ]) {
    if (pathsOverlap(stageDir, src)) {
      throw new Error(`Stage directory (${stageDir}) must not overlap ${label} (${src})`)
    }
  }

  await assertRegularNonEmptyFile(runeExe, "CodeNomad.exe")
  await assertRegularNonEmptyFile(serverExe, "codenomad-rs.exe")

  const peImports = {}
  if (!skipPeCheck) {
    peImports["CodeNomad.exe"] = await assertStaticCrtPe(runeExe, "CodeNomad.exe")
    await assertWindowSubsystemPe(runeExe, "CodeNomad.exe")
    peImports["codenomad-rs.exe"] = await assertStaticCrtPe(serverExe, "codenomad-rs.exe")
  }

  let existingStage = null
  try {
    existingStage = await lstat(stageDir)
  } catch (error) {
    if (!error || error.code !== "ENOENT") throw error
  }
  if (existingStage) {
    if (existingStage.isSymbolicLink()) throw new Error(`Stage path must not be a symlink: ${stageDir}`)
    if (!existingStage.isDirectory()) throw new Error(`Stage path is not a directory: ${stageDir}`)
    const existingEntries = await readdir(stageDir)
    if (existingEntries.length > 0 && !cleanStage) {
      throw new Error(`Stage directory is not empty: ${stageDir} (pass --clean-stage to replace)`)
    }
    if (cleanStage) {
      for (const name of existingEntries) {
        await rm(path.join(stageDir, name), { recursive: true, force: true })
      }
    }
  } else {
    await mkdir(stageDir, { recursive: true })
  }

  await copyFile(runeExe, path.join(stageDir, "CodeNomad.exe"))
  await copyFile(serverExe, path.join(stageDir, "codenomad-rs.exe"))
  const stagedPlugins = await stagePlugins(pluginsDir, path.join(stageDir, "plugins"))

  let publicFilesCount = 0
  if (publicDir) {
    await assertPlainDirectory(publicDir, "public")
    publicFilesCount = await copyPublicTree(publicDir, path.join(stageDir, "public"))
  }
  const files = await collectFilesSorted(stageDir)
  assertServerPayload(stageDir, files, Boolean(publicDir))
  return { stageDir, files, plugins: stagedPlugins, publicFilesCount, peImports }
}
