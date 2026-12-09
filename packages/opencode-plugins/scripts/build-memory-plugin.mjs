import { fileURLToPath } from "node:url"
import { bundleWithBun, nativePluginBuild } from "./native-plugin-build.mjs"

await bundleWithBun({
  ...nativePluginBuild,
  banner: '// CodeNomad plugin IDs: ["codenomad.memory"]',
  entryPoint: fileURLToPath(new URL("../src/opencode/memory/desktop-plugin.ts", import.meta.url)),
  outfile: fileURLToPath(new URL("../dist/plugins/memory/plugin.mjs", import.meta.url)),
})
