import assert from 'node:assert/strict'
import {execFileSync, spawnSync} from 'node:child_process'
import {copyFile, mkdir, mkdtemp, rm, writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import {fileURLToPath} from 'node:url'

const script = fileURLToPath(new URL('./bundle-android.mjs', import.meta.url))

test('Android packaging forwards release metadata and lets Gradle default local builds', async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'rune-android-package-'))
  try {
    const scripts = path.join(root, 'scripts', 'rune')
    const kotlin = path.join(root, 'android', 'src', 'main', 'java', 'dev', 'rune')
    const lib = path.join(root, 'aarch64-linux-android', 'libandroid.so')
    await Promise.all([scripts, kotlin, path.dirname(lib)].map(dir => mkdir(dir, {recursive: true})))
    const fixture = path.join(scripts, 'bundle-android.mjs')
    await copyFile(script, fixture)
    await writeFile(path.join(scripts, 'source.mjs'), `export const runeSource = root => root\n`)
    await writeFile(path.join(kotlin, 'RuneActivity.kt'), '')
    await writeFile(lib, 'fixture library')
    await writeFile(path.join(root, 'gradle.mjs'), `
      import {mkdirSync, writeFileSync} from 'node:fs'
      import path from 'node:path'
      const args = process.argv.slice(2)
      const output = args.find(arg => arg.startsWith('-Poutput=')).slice('-Poutput='.length)
      const task = args.at(-1)
      const relativeApk = task === 'assembleRelease'
        ? 'outputs/apk/release/codenomad-rune-android-release-unsigned.apk'
        : 'outputs/apk/debug/codenomad-rune-android-debug.apk'
      const apkPath = path.join(output, relativeApk)
      mkdirSync(path.dirname(apkPath), {recursive: true})
      writeFileSync(apkPath, 'fixture APK')
      console.log(JSON.stringify({task, versionArgs: args.filter(arg => arg.startsWith('-PappVersion'))}))
    `)
    const windows = process.platform === 'win32'
    const launcher = windows ? 'fixture-gradle.cmd' : 'fixture-gradle'
    await writeFile(path.join(root, launcher), windows
      ? `@echo off\r\n"%RUNE_TEST_NODE%" gradle.mjs %*\r\n`
      : '#!/bin/sh\nexec "$RUNE_TEST_NODE" gradle.mjs "$@"\n', {mode: 0o755})
    const pathKey = Object.keys(process.env).find(key => key.toLowerCase() === 'path') ?? 'PATH'
    const packageWith = (...extraArgs) => {
      const output = execFileSync(process.execPath, [
        fixture, '--abi', 'arm64-v8a', '--lib', lib, ...extraArgs,
      ], {
        cwd: root,
        env: {
          ...process.env,
          [pathKey]: `${root}${path.delimiter}${process.env[pathKey] ?? ''}`,
          CARGO_TARGET_DIR: root,
          RUNE_GRADLE: windows ? launcher : path.join(root, launcher),
          RUNE_TEST_NODE: process.execPath,
        },
        encoding: 'utf8',
        windowsHide: true,
      })
      const [gradle, apk] = output.trim().split(/\r?\n/)
      const expectedApk = extraArgs.includes('--release')
        ? 'codenomad-rune-android-release-unsigned.apk'
        : 'codenomad-rune-android-debug.apk'
      assert.ok(apk.endsWith(expectedApk), `unexpected APK path: ${apk}`)
      return JSON.parse(gradle)
    }
    assert.deepEqual(packageWith(), {task: 'assembleDebug', versionArgs: []})
    assert.deepEqual(packageWith('--version', '1.2.3-alpha-20261202-aabbccdd', '--version-code', '2100000000'), {
      task: 'assembleDebug',
      versionArgs: [
        '-PappVersionName=1.2.3-alpha-20261202-aabbccdd',
        '-PappVersionCode=2100000000',
      ],
    })
    assert.deepEqual(packageWith('--release', '--version', '1.2.3', '--version-code', '42'), {
      task: 'assembleRelease',
      versionArgs: [
        '-PappVersionName=1.2.3',
        '-PappVersionCode=42',
      ],
    })
  } finally {
    await rm(root, {recursive: true, force: true})
  }
})

test('Android packaging refuses invalid metadata before invoking Gradle', () => {
  for (const [option, invalid] of [
    ['--version', ['', '1.2%PATH%', '1.2"alpha']],
    ['--version-code', ['0', '-1', '1.2', '1e8', '2100000001']],
  ]) {
    for (const value of invalid) {
      const result = spawnSync(process.execPath, [script, `${option}=${value}`], {encoding: 'utf8', windowsHide: true})
      assert.equal(result.status, 1)
      assert.ok(result.stderr.includes(`Pass ${option} with`), result.stderr)
    }
  }
})
