import assert from 'node:assert/strict'
import {mkdir, mkdtemp, readFile, readdir, rm, writeFile} from 'node:fs/promises'
import path from 'node:path'
import test from 'node:test'
import {bundleMermaid} from './source.mjs'

test('overlapping web bundles keep their own Mermaid module while sharing the build cache', async () => {
  const target = path.resolve(import.meta.dirname, '../../target')
  await mkdir(target, {recursive: true})
  const root = await mkdtemp(path.join(target, 'web-mermaid-'))
  const cache = path.join(root, 'cache')
  const builds = new Set()
  async function bundle(revision, afterCompile) {
    const staging = await mkdtemp(path.join(root, 'bundle-'))
    const rune = path.join(root, revision, 'crates/rune')
    async function compiler(_binary, args, cwd, env) {
      const output = args[args.indexOf('--target-dir') + 1]
      builds.add(env?.CARGO_BUILD_BUILD_DIR ?? output)
      const wasm = path.join(output, 'wasm32-unknown-unknown/release/mermaid_wasm.wasm')
      await mkdir(path.dirname(wasm), {recursive: true})
      await writeFile(wasm, path.basename(path.resolve(cwd, '../..')))
      await afterCompile?.()
    }
    await bundleMermaid(compiler, rune, cache, staging)
    assert.deepEqual(await readdir(staging), ['mermaid.wasm'])
    assert.equal(await readFile(path.join(staging, 'mermaid.wasm'), 'utf8'), revision)
  }
  try {
    await bundle('A', () => bundle('B'))
    await bundle('A')
    assert.equal(builds.size, 1)
  } finally {
    await rm(root, {recursive: true, force: true})
  }
})

test('web boot self-heal allowlist stays empty and scopes cleanup to legacy CodeNomad artifacts', async () => {
  const bootstrap = await readFile(new URL('./web-bootstrap.mjs', import.meta.url), 'utf8')
  assert.equal(bootstrap.split('__RUNE_WEB_MESSAGES__').length, 2)
  assert.match(bootstrap, /OWN_SERVICE_WORKERS\s*=\s*\[\]/) // no first-party worker is declared today
  // scriptURL lives on the worker slots, never on the registration itself
  assert.match(bootstrap, /entry\?\.active,\s*entry\?\.waiting,\s*entry\?\.installing/)
  assert.match(bootstrap, /resolveUrl\(entry\?\.scope\)\s*===\s*appScope/)
  assert.match(bootstrap, /`workbox-precache-v2-\$\{appScope\}`/)
})
