import { fileURLToPath } from "node:url"
import { bundleWithBun, nativePluginBuild } from "./native-plugin-build.mjs"

await bundleWithBun({
  ...nativePluginBuild,
  banner: '// CodeNomad plugin IDs: ["codenomad.automation"]',
  entryPoint: fileURLToPath(new URL("../src/opencode/automation/desktop-plugin.ts", import.meta.url)),
  outfile: fileURLToPath(new URL("../dist/plugins/automation/plugin.mjs", import.meta.url)),
})
