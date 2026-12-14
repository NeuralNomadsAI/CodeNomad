import assert from 'node:assert/strict'
import {copyFile, mkdir, mkdtemp, readFile, rm} from 'node:fs/promises'
import {dirname, join, resolve} from 'node:path'
import test from 'node:test'
import {pathToFileURL} from 'node:url'

test('regenerating reader content preserves the default gallery source', async () => {
  const root = resolve(import.meta.dirname, '../../..')
  const generator = 'packages/rune-app/fixtures/reader-content.mjs'
  await mkdir(join(root, 'target'), {recursive: true})
  const scratch = await mkdtemp(join(root, 'target/trial-reader-'))
  try {
    for (const file of [generator, 'crates/rune-theme-codenomad/assets/theme.json']) {
      await mkdir(dirname(join(scratch, file)), {recursive: true})
      await copyFile(join(root, file), join(scratch, file))
    }
    await import(pathToFileURL(join(scratch, generator)).href)
    const output = join(scratch, 'packages/rune-app/tests/fixtures/reader-content.json')
    const {documents} = JSON.parse(await readFile(output, 'utf8'))
    const source = documents.find(doc => doc.name === 'reader.rs')
    assert.ok(source, 'missing reader.rs')
    assert.equal(Buffer.from(source.base64, 'base64').toString('utf8'), 'fn main() {\n    println!("été 日本語 🦀");\n}\n')
  } finally {
    await rm(scratch, {recursive: true, force: true})
  }
})
