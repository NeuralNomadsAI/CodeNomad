import { fileURLToPath } from "node:url"
import { bundleWithBun, nativePluginBuild } from "./native-plugin-build.mjs"

await bundleWithBun({
  ...nativePluginBuild,
  banner: '// CodeNomad plugin IDs: ["codenomad.missions"]',
  entryPoint: fileURLToPath(new URL("../src/opencode/missions/managed-owner-plugin.ts", import.meta.url)),
  outfile: fileURLToPath(new URL("../dist/plugins/missions/plugin.mjs", import.meta.url)),
})
