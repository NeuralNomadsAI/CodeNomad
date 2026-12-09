// Bundled plugin payloads of a release, copied from packages/opencode-plugins/dist (after bun run --cwd packages/opencode-plugins build).
//   node install/build-plugins.mjs <output folder>
import assert from "node:assert/strict"
import { cp, mkdir, stat } from "node:fs/promises"
import path from "node:path"
import { fileURLToPath } from "node:url"

assert(process.argv[2], "usage: build-plugins.mjs <output folder>")
const out = path.resolve(process.argv[2])
const plugins = fileURLToPath(new URL("../../opencode-plugins/dist/plugins/", import.meta.url))
await stat(path.join(plugins, "codenomad", "plugin.mjs"))
await cp(path.join(plugins, "codenomad"), path.join(out, "codenomad"), { recursive: true })
const provider = path.join(plugins, "missions", "provider.mjs")
if (await stat(provider).then(() => true, () => false)) {
  await mkdir(path.join(out, "missions"), { recursive: true })
  await cp(provider, path.join(out, "missions", "provider.mjs"))
}
console.log(out)
