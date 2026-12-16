import { fileURLToPath } from "node:url"
import { bundleWithBun, nativePluginBuild } from "./native-plugin-build.mjs"

await bundleWithBun({
  ...nativePluginBuild,
  minify: true,
  entryPoint: fileURLToPath(new URL("../src/opencode/codenomad/plugin.ts", import.meta.url)),
  outfile: fileURLToPath(new URL("../dist/plugins/codenomad/plugin.mjs", import.meta.url)),
  // Application dependencies are bundled; OpenCode supplies its native Effect/SDK.
  banner: '// CodeNomad plugin IDs: ["codenomad","codenomad.missions"]\nimport { createRequire as __createRequire } from "node:module"; const require = __createRequire(import.meta.url);',
})
