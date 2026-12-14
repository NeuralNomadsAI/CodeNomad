import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { bundleWithBun, nativePluginBuild } from '../../packages/opencode-plugins/scripts/native-plugin-build.mjs'
import { assertWorktreeModuleResolution, worktreeDependencyRoots } from '../native-fixture-http.mjs'
import { privatePath } from './isolation.mjs'

const folder = privatePath(process.argv[2])
const { repoRootReal, nodeModulesReal } = worktreeDependencyRoots()
const boundaryRoots = [repoRootReal, nodeModulesReal]
const source = path.join(repoRootReal, 'packages/opencode-plugins/src/opencode')
assertWorktreeModuleResolution('effect', path.join(source, 'session-pruning/navigation-contract.ts'))

// Only the daemon plugin uses the host's Effect and SDK. The driver also runs under plain Node.
await bundleWithBun({
  ...nativePluginBuild,
  boundaryRoots,
  entryPoint: path.join(source, 'codenomad/plugin.ts'),
  outfile: path.join(folder, 'plugin.mjs'),
  banner: '// CodeNomad plugin IDs: ["codenomad","codenomad.missions"]\nimport { createRequire as __createRequire } from "node:module"; const require = __createRequire(import.meta.url);',
})
await bundleWithBun({
  boundaryRoots,
  entryPoint: fileURLToPath(new URL('./pruning-runtime.mjs', import.meta.url)),
  outfile: path.join(folder, 'runtime.mjs'),
})
