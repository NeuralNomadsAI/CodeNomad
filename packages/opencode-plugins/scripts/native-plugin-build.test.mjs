import assert from "node:assert/strict"
import { test } from "node:test"
import { fileURLToPath } from "node:url"
import { bundleWithBun, nativePluginBuild } from "./native-plugin-build.mjs"

test("native plugin builds never embed a second Effect runtime or OpenCode adapter", async () => {
  for (const entry of ["codenomad/plugin", "session-pruning/plugin", "automation/desktop-plugin", "missions/managed-owner-plugin", "memory/desktop-plugin"]) {
    const result = await bundleWithBun({
      ...nativePluginBuild,
      entryPoint: fileURLToPath(new URL(`../src/opencode/${entry}.ts`, import.meta.url)),
      write: false,
      metafile: true,
    })
    const inputs = result.inputs.map(value => value.replaceAll("\\", "/"))
    assert.equal(inputs.some(value => /node_modules\/(?:effect|@opencode\/plugin)\//.test(value)), false, entry)
    if (entry !== "session-pruning/plugin") assert(result.text.includes("desktopPlugin"), entry)
    if (entry === "codenomad/plugin") {
      assert(result.text.includes("missionsPlugin"), entry)
      assert(/export\s*\{[^}]*\bdesktopPlugin\b[^}]*\}/.test(result.text), "unified bundle exports desktopPlugin")
      assert(/export\s*\{[^}]*\bmissionsPlugin\b[^}]*\}/.test(result.text), "unified bundle exports missionsPlugin")
      assert(result.text.includes('name: "session_search"'))
      assert(result.text.includes("codemode: true"))
      assert.equal(inputs.some(value => /node_modules\/npm-package-arg\//.test(value)), false, "unified bundle stays free of npm-package-arg")
      assert.equal(inputs.some(value => value.endsWith("workspaces/spawn.ts")), false, "unified bundle stays free of workspaces/spawn.ts")
      assert.equal(inputs.some(value => value.endsWith("missions/mission-document-state.ts")), false, "unified bundle stays free of mission-document-state.ts")
    }
    if (entry === "session-pruning/plugin") {
      assert(result.text.includes('name: "session_search"'))
      assert(result.text.includes("codemode: true"))
      assert.equal(inputs.some(value => value.endsWith("workspaces/git-process.ts")), false, "Ranked ownership stays filesystem-only")
    }
  }
})
