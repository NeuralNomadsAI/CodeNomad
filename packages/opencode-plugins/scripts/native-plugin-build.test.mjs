import assert from "node:assert/strict"
import { test } from "node:test"
import { fileURLToPath } from "node:url"
import { bundleWithBun, nativePluginBuild } from "./native-plugin-build.mjs"

test("native plugin builds never embed a second Effect runtime or OpenCode adapter", async () => {
  for (const entry of ["session-pruning/desktop-plugin", "automation/desktop-plugin", "missions/managed-owner-plugin", "memory/desktop-plugin"]) {
    const result = await bundleWithBun({
      ...nativePluginBuild,
      entryPoint: fileURLToPath(new URL(`../src/opencode/${entry}.ts`, import.meta.url)),
      write: false,
      metafile: true,
    })
    const inputs = result.inputs.map(value => value.replaceAll("\\", "/"))
    assert.equal(inputs.some(value => /node_modules\/(?:effect|@opencode\/plugin)\//.test(value)), false, entry)
    assert(result.text.includes("desktopPlugin"), entry)
    if (entry === "session-pruning/desktop-plugin") {
      assert(result.text.includes('name: "session_search"'))
      assert(result.text.includes("codemode: true"))
      assert.equal(inputs.some(value => value.endsWith("workspaces/git-process.ts")), false, "Ranked ownership stays filesystem-only")
    }
  }
})
