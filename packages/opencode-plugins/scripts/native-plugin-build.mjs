// Native plugins must share the daemon's Effect fibers, Schema parsers and SDK adapter.
// Bundle application dependencies with OpenCode's embedded Bun, resolving these public modules in OpenCode.
import { spawn } from "node:child_process"
import { realpathSync } from "node:fs"
import { mkdir, writeFile } from "node:fs/promises"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { resolveOpencodeBun } from "./opencode-bun.mjs"

const SCRIPT_PATH = fileURLToPath(import.meta.url)
const PACKAGE_ROOT = fileURLToPath(new URL("..", import.meta.url))

export const nativePluginBuild = {
  target: "node",
  format: "esm",
  external: ["effect", "@opencode/plugin"],
  // The UMD entry hides its relative requires from bundlers; use the ESM entry.
  jsoncParserEsm: true,
}

function isWithin(base, target) {
  const rel = path.relative(base, target)
  return rel === "" || (Boolean(rel) && !path.isAbsolute(rel) && rel.split(path.sep)[0] !== "..")
}

function normalizeBanner(banner) {
  if (!banner) return undefined
  return typeof banner === "string" ? banner : banner.js
}

function createPlugins(options) {
  const plugins = [...(options.plugins ?? [])]
  if (options.jsoncParserEsm) {
    plugins.push({
      name: "jsonc-parser-esm",
      setup(build) {
        build.onResolve({ filter: /^jsonc-parser$/ }, () => ({
          path: Bun.resolveSync("jsonc-parser/lib/esm/main.js", PACKAGE_ROOT),
        }))
      },
    })
  }
  if (Array.isArray(options.boundaryRoots) && options.boundaryRoots.length > 0) {
    const roots = options.boundaryRoots.map(root => realpathSync(root))
    plugins.push({
      name: "codenomad-worktree-boundary",
      setup(build) {
        build.onLoad({ filter: /.*/, namespace: "file" }, args => {
          const resolved = realpathSync(args.path)
          if (!roots.some(root => isWithin(root, resolved))) {
            throw new Error(`Bundle input resolved outside boundary: ${resolved}`)
          }
          return undefined
        })
      },
    })
  }
  return plugins
}

async function runBunBuild(options) {
  let entrypoints
  let files
  if (options.stdin) {
    const ext = options.stdin.loader === "js" ? "mjs" : (options.stdin.loader || "ts")
    const virtualPath = path.join(path.resolve(options.stdin.resolveDir), `__codenomad_virtual__.${ext}`)
    entrypoints = [virtualPath]
    files = { [virtualPath]: options.stdin.contents }
  } else {
    const raw = options.entryPoint ? [options.entryPoint] : (options.entryPoints ?? [])
    if (raw.length === 0) throw new Error("bundleWithBun requires entryPoint, entryPoints, or stdin")
    entrypoints = raw
  }

  const bunOptions = {
    entrypoints,
    ...(files ? { files } : {}),
    target: options.target ?? "node",
    format: options.format ?? "esm",
    ...(options.minify ? { minify: options.minify } : {}),
    ...(options.external?.length ? { external: options.external } : {}),
    ...(options.loader ? { loader: options.loader } : {}),
    ...(options.metafile ? { metafile: true } : {}),
    ...(normalizeBanner(options.banner) ? { banner: normalizeBanner(options.banner) } : {}),
  }
  const plugins = createPlugins(options)
  if (plugins.length > 0) bunOptions.plugins = plugins

  const result = await Bun.build(bunOptions)
  if (!result.success) {
    const details = result.logs.map(log => String(log)).join("\n")
    throw new Error(`Bun.build failed:\n${details}`)
  }
  const text = await result.outputs[0].text()
  const shouldWrite = options.write ?? Boolean(options.outfile)
  if (shouldWrite && options.outfile) {
    await mkdir(path.dirname(options.outfile), { recursive: true })
    await writeFile(options.outfile, text, "utf8")
  }
  const inputs = result.metafile ? Object.keys(result.metafile.inputs) : []
  return { text, inputs }
}

function serializableOptions(options) {
  if (options.plugins?.length) {
    throw new Error("Custom Bun plugins require running directly under OpenCode Bun")
  }
  const { plugins: _ignored, ...rest } = options
  return rest
}

export async function bundleWithBun(options) {
  if (typeof globalThis.Bun !== "undefined") {
    return runBunBuild(options)
  }
  const { command, env } = resolveOpencodeBun()
  const payload = JSON.stringify(serializableOptions(options))
  return new Promise((resolve, reject) => {
    const child = spawn(command, [SCRIPT_PATH, "--bundle-stdin"], {
      env: { ...process.env, ...env },
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    })
    const stdoutChunks = []
    const stderrChunks = []
    child.stdout.on("data", chunk => { stdoutChunks.push(Buffer.from(chunk)) })
    child.stderr.on("data", chunk => { stderrChunks.push(Buffer.from(chunk)) })
    child.once("error", reject)
    child.once("close", code => {
      const stdout = Buffer.concat(stdoutChunks).toString("utf8")
      const stderr = Buffer.concat(stderrChunks).toString("utf8")
      if (code !== 0) {
        reject(new Error(`OpenCode Bun bundler exited ${code}: ${stderr.trim() || stdout.trim()}`))
        return
      }
      try {
        resolve(JSON.parse(stdout))
      } catch (error) {
        reject(new Error(`Invalid bundler response: ${error.message}\n${stderr}`))
      }
    })
    child.stdin.on("error", () => {})
    child.stdin.end(payload)
  })
}

if (process.argv[1] && path.resolve(process.argv[1]) === path.resolve(SCRIPT_PATH) && (process.argv[2] === "--bundle-stdin" || process.argv[2] === "--bundle-file")) {
  let raw
  if (process.argv[2] === "--bundle-file") {
    const { readFile } = await import("node:fs/promises")
    raw = await readFile(process.argv[3], "utf8")
  } else {
    const chunks = []
    for await (const chunk of process.stdin) chunks.push(Buffer.from(chunk))
    raw = Buffer.concat(chunks).toString("utf8")
  }
  const options = JSON.parse(raw)
  const output = await runBunBuild(options)
  const shouldWrite = options.write ?? Boolean(options.outfile)
  const response = shouldWrite && options.outfile
    ? { inputs: output.inputs }
    : output
  process.stdout.write(JSON.stringify(response))
}
