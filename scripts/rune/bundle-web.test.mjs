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

test('web boot self-heals from a legacy service worker before importing the bundle', async () => {
  const bootstrap = await readFile(new URL('./web-bootstrap.mjs', import.meta.url), 'utf8')
  assert.equal(bootstrap.split('__RUNE_WEB_MESSAGES__').length, 2)
  assert.match(bootstrap, /OWN_SERVICE_WORKERS\s*=\s*\[\]/) // allowlist constant, empty today
  assert.match(bootstrap, /codenomadRuneSwHeal/) // sessionStorage loop guard key
  assert.match(bootstrap, /getRegistrations\(\)/) // enumerates registrations
  assert.match(bootstrap, /\.unregister\(\)/) // removes each foreign registration
  assert.match(bootstrap, /caches\.keys\(\)/) // clears legacy CacheStorage
  assert.match(bootstrap, /caches\.delete\(/)
  assert.match(bootstrap, /controller[^]*?scriptURL/) // foreign controller check feeds the reload decision
  // guard ordering: the reload is skipped once the guard key is set
  const guardIndex = bootstrap.indexOf('codenomadRuneSwHeal')
  const reloadIndex = bootstrap.lastIndexOf('location.reload()') // the heal's reload; an earlier one belongs to the retry button
  const guardCheck = bootstrap.indexOf('sessionStorage.getItem')
  assert.ok(guardIndex >= 0 && reloadIndex > guardCheck && guardCheck > guardIndex, 'guard check must precede reload')
  // availability guards: silent skip when serviceWorker or caches are missing;
  // caches must go through globalThis so an unexposed global cannot throw a
  // ReferenceError that aborts the heal between unregister and reload
  assert.match(bootstrap, /serviceWorker\?\./)
  assert.match(bootstrap, /globalThis\.caches\?\./)
  assert.doesNotMatch(bootstrap, /[^.\w'"]caches\s*&&/)
  // final-review minors: resilient unregistration, the full reload condition,
  // the owned-worker cache gate, and an escape from the reload parking
  assert.match(bootstrap, /Promise\.allSettled\(/)
  assert.match(bootstrap, /\(foreign\.length \|\| controlled\) && !ownedRegistrations\.length && globalThis\.caches\?\./)
  assert.match(bootstrap, /!ownedRegistrations\.length && globalThis\.caches\?\./)
  assert.match(bootstrap, /setTimeout\(resolve, 5000\)/)
})
