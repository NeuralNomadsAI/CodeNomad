import assert from "node:assert/strict"
import { readFile } from "node:fs/promises"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { build, stop } from "esbuild"
import { nativePluginBuild } from "../../packages/opencode-plugins/scripts/native-plugin-build.mjs"

const entry = fileURLToPath(new URL("../../packages/opencode-plugins/src/opencode/memory/desktop-plugin.ts", import.meta.url))
const call = "const context = await requestMemoryContext(event.sessionID, signal)"

async function buildTimedMemoryPlugin(assets, samplesFile) {
  const options = {
    ...nativePluginBuild,
    entryPoints: [entry],
    outfile: path.join(assets, "memory", "plugin.mjs"),
    banner: { js: `// CodeNomad plugin IDs: ["codenomad.memory"]
import { appendFileSync as appendMemoryTiming } from "node:fs"
async function timeMemoryRead(sessionID, signal, read) {
  const started = performance.now()
  let outcome = "error"
  try {
    const result = await read()
    outcome = result.value == null ? "empty" : "context"
    return result
  } finally {
    const sample = JSON.stringify({ sessionID, ms: performance.now() - started, outcome, aborted: signal.aborted })
    setImmediate(() => appendMemoryTiming(${JSON.stringify(samplesFile)}, sample + "\\n"))
  }
}` },
    plugins: [{
      name: "fixture-memory-admission-timing",
      setup(plugin) {
        plugin.onLoad({ filter: /[/\\]memory[/\\]desktop-plugin\.ts$/ }, async args => {
          if (args.path !== entry) return
          const source = await readFile(entry, "utf8")
          const parts = source.split(call)
          assert.equal(parts.length, 2, "instrument exactly the shipped prompt hook's context call")
          return {
            loader: "ts",
            resolveDir: path.dirname(entry),
            contents: parts.join("const context = await timeMemoryRead(event.sessionID, signal, () => requestMemoryContext(event.sessionID, signal))"),
          }
        })
      },
    }],
  }
  try { await build(options) } finally { await stop() }
}

await buildTimedMemoryPlugin(process.argv[2], process.argv[3])
