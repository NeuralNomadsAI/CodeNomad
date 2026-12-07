import assert from "node:assert/strict"
import { mkdir, symlink } from "node:fs/promises"
import path from "node:path"
import { tsImport } from "tsx/esm/api"

const { bundledNpm } = await tsImport("../packages/server/src/opencode-update/npm-runtime.ts", import.meta.url)

// Select the runtime's Node and the npm beside it or in its resources.
export async function fixtureRuntime(root) {
  const node = process.env.CODENOMAD_FIXTURE_NODE || process.execPath
  const resources = process.env.CODENOMAD_FIXTURE_RESOURCES
  const npm = bundledNpm(node, resources)
  assert.ok(npm, "Fixture requires npm beside its runtime or in its resources")
  const tools = path.join(root, "tools")
  await mkdir(tools, { recursive: true })
  if (process.platform !== "win32") await symlink("/bin/sh", path.join(tools, "sh"))
  // Tauri starts its backend with ELECTRON_RUN_AS_NODE=1.
  return { node, npm, env: { ELECTRON_RUN_AS_NODE: "1" },
    path: process.platform === "win32" ? `${process.env.SystemRoot}/System32` : `${path.dirname(node)}:/usr/bin:/bin` }
}
