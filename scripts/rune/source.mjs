import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {copyFile, rm} from 'node:fs/promises'
import path from 'node:path'

export function runeSource(root = path.resolve(import.meta.dirname, '../..'), platform = 'wasm32-unknown-unknown') {
  const args = ['metadata', '--locked', '--format-version', '1', '--filter-platform', platform]
  const opts = {cwd: root, windowsHide: true, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024}
  let raw
  try {
    raw = execFileSync('cargo', [...args, '--offline'], opts)
  } catch {
    raw = execFileSync('cargo', args, opts)
  }
  const metadata = JSON.parse(raw)
  const packages = metadata.packages.filter(pkg => pkg.name === 'rune')
  assert.equal(packages.length, 1, 'Expected one resolved Rune package')
  return path.dirname(packages[0].manifest_path)
}

export async function bundleMermaid(run, rune, target, staging) {
  const runeRoot = path.resolve(rune, '../..')
  const guest = path.join(runeRoot, 'tools/mermaid-wasm')
  // Cargo releases its build lock before we copy the WASM. Share only intermediates.
  const guestTarget = path.join(staging, 'mermaid-target')
  const env = {...process.env, CARGO_BUILD_BUILD_DIR: path.join(target, 'mermaid-wasm')}
  await run(process.env.CARGO || 'cargo', ['rustc', '--release', '--locked', '--target', 'wasm32-unknown-unknown',
    '--target-dir', guestTarget, '--', `--remap-path-prefix=${runeRoot}=/rune`, '-C', 'link-arg=--max-memory=67108864'], guest, env)
  await copyFile(path.join(guestTarget, 'wasm32-unknown-unknown/release/mermaid_wasm.wasm'), path.join(staging, 'mermaid.wasm'))
  await rm(guestTarget, {recursive: true})
}
