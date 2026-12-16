import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, mkdtemp, readFile, readdir, rm } from 'node:fs/promises'
import path from 'node:path'
import { test } from 'node:test'
import { privateEnvironment } from '../../packages/rune-app/fixtures/private-profile.mjs'
import { privatePath, runDirectory } from './isolation.mjs'
import { preparePruning } from './pruning.mjs'

test('pruning installs the benchmark plugin before daemon startup and releases its lease', async () => {
  await mkdir(privatePath(runDirectory), { recursive: true })
  const root = await mkdtemp(path.join(runDirectory, 'trial-pruning-'))
  const config = path.join(root, 'config')
  const leases = path.join(root, 'pruning-data', 'codenomad', 'presence')
  try {
    // Run the real Bun build without requiring a native process supervisor in this unit test.
    const pruning = await preparePruning(root, config, await privateEnvironment(root), { spawnBuilder: spawn })
    try {
      assert.equal((await readdir(leases)).filter(name => name.endsWith('.lease')).length, 1)
      assert.match(await readFile(path.join(config, 'plugins', 'codenomad.ts'), 'utf8'), /desktopPlugin/)
    } finally {
      await pruning.close()
    }
    assert.deepEqual(await readdir(leases), [])
    const proof = JSON.parse(await readFile(path.join(root, 'pruning-proof.json'), 'utf8'))
    assert.equal(proof.closed, true)
    const installed = await readFile(path.join(root, 'pruning-data', 'codenomad', `${proof.bundleSha256}.mjs`))
    assert.equal(createHash('sha256').update(installed).digest('hex'), proof.bundleSha256)
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})
