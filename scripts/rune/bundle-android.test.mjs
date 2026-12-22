import assert from 'node:assert/strict'
import {execFileSync, spawnSync} from 'node:child_process'
import {existsSync} from 'node:fs'
import {copyFile, mkdir, mkdtemp, readFile, rm, symlink, writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import {fileURLToPath} from 'node:url'
import sharp from 'sharp'

const script = fileURLToPath(new URL('./bundle-android.mjs', import.meta.url))
const icon = fileURLToPath(new URL('../../images/CodeNomad-Icon.png', import.meta.url))
// Linked worktrees inherit dependencies from the main checkout's node_modules above them.
const findNodeModules = () => {
  for (let dir = path.dirname(fileURLToPath(import.meta.url)); ; dir = path.dirname(dir)) {
    const candidate = path.join(dir, 'node_modules')
    if (existsSync(path.join(candidate, 'sharp'))) return candidate
    if (path.dirname(dir) === dir) return fileURLToPath(new URL('../../node_modules', import.meta.url))
  }
}
const modules = findNodeModules()
const densities = {mdpi: [108, 68], hdpi: [162, 102], xhdpi: [216, 136], xxhdpi: [324, 204], xxxhdpi: [432, 272]}

const alphaBounds = async file => {
  const {data, info} = await sharp(file).raw().toBuffer({resolveWithObject: true})
  assert.equal(info.channels, 4)
  let minX = info.width, minY = info.height, maxX = -1, maxY = -1
  for (let y = 0; y < info.height; y++) for (let x = 0; x < info.width; x++) {
    if (data[(y * info.width + x) * 4 + 3] > 0) {
      if (x < minX) minX = x
      if (x > maxX) maxX = x
      if (y < minY) minY = y
      if (y > maxY) maxY = y
    }
  }
  return [minX, minY, maxX, maxY]
}

const stagePackage = async iconBuffer => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'rune-android-package-'))
  const scripts = path.join(root, 'scripts', 'rune')
  const kotlin = path.join(root, 'android', 'src', 'main', 'java', 'dev', 'rune')
  const lib = path.join(root, 'aarch64-linux-android', 'libandroid.so')
  await Promise.all([scripts, kotlin, path.dirname(lib)].map(dir => mkdir(dir, {recursive: true})))
  const fixture = path.join(scripts, 'bundle-android.mjs')
  await copyFile(script, fixture)
  await writeFile(path.join(scripts, 'source.mjs'), `export const runeSource = root => root\n`)
  await writeFile(path.join(kotlin, 'RuneActivity.kt'), '')
  await writeFile(lib, 'fixture library')
  await mkdir(path.join(root, 'images'), {recursive: true})
  await writeFile(path.join(root, 'images', 'CodeNomad-Icon.png'), iconBuffer)
  await symlink(modules, path.join(root, 'node_modules'), process.platform === 'win32' ? 'junction' : 'dir')
  await writeFile(path.join(root, 'gradle.mjs'), `
    import {mkdirSync, writeFileSync} from 'node:fs'
    import path from 'node:path'
    import {fileURLToPath} from 'node:url'
    const args = process.argv.slice(2)
    // The packaging script and this fixture resolve import.meta.url identically, so relative to
    // the fixture's own root the recorded path is spelling-independent (Windows 8.3 short names).
    const fixtureRoot = path.dirname(fileURLToPath(import.meta.url))
    const output = args.find(arg => arg.startsWith('-Poutput=')).slice('-Poutput='.length)
    const task = args.at(-1)
    if (!args.includes('-PplayStore=' + (task === 'bundleRelease'))) throw Error('channel mismatch')
    const relativeApk = task === 'bundleRelease'
      ? 'outputs/bundle/release/codenomad-rune-android-release.aab'
      : task === 'assembleRelease'
      ? 'outputs/apk/release/codenomad-rune-android-release-unsigned.apk'
      : 'outputs/apk/debug/codenomad-rune-android-debug.apk'
    const apkPath = path.join(output, relativeApk)
    mkdirSync(path.dirname(apkPath), {recursive: true})
    writeFileSync(apkPath, 'fixture APK')
    const appResources = args.find(arg => arg.startsWith('-PappResources='))
    console.log(JSON.stringify({task, versionArgs: args.filter(arg => arg.startsWith('-PappVersion')),
      appResources: appResources === undefined ? undefined
        : path.relative(fixtureRoot, appResources.slice('-PappResources='.length)).replaceAll(path.sep, '/')}))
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
      // Keep expected packaging failures on error.stderr for the assertion.
      stdio: 'pipe',
      encoding: 'utf8',
      windowsHide: true,
    })
    const [gradle, apk] = output.trim().split(/\r?\n/)
    const expectedApk = extraArgs.includes('--play')
      ? 'codenomad-rune-android-release.aab'
      : extraArgs.includes('--release')
      ? 'codenomad-rune-android-release-unsigned.apk'
      : 'codenomad-rune-android-debug.apk'
    assert.ok(apk.endsWith(expectedApk), `unexpected APK path: ${apk}`)
    return JSON.parse(gradle)
  }
  return {root, resources: path.join(root, 'target', 'rune-android', 'res'), packageWith}
}

test('Android packaging forwards release metadata, stages the launcher icon and lets Gradle default local builds', async () => {
  const {root, resources, packageWith} = await stagePackage(await readFile(icon))
  try {
    assert.deepEqual(packageWith(), {task: 'assembleDebug', versionArgs: [], appResources: 'target/rune-android/res'})
    const adaptive = await readFile(path.join(resources, 'mipmap-anydpi-v26', 'ic_launcher.xml'), 'utf8')
    assert.ok(adaptive.includes('<background android:drawable="@color/ic_launcher_background" />'))
    assert.ok(adaptive.includes('<foreground android:drawable="@mipmap/ic_launcher_foreground" />'))
    assert.ok(adaptive.includes('<monochrome android:drawable="@mipmap/ic_launcher_monochrome" />'))
    assert.ok((await readFile(path.join(resources, 'values', 'ic_launcher_background.xml'), 'utf8')).includes('#000000'))
    for (const [density, [canvas, content]] of Object.entries(densities)) {
      const inset = (canvas - content) / 2
      const foreground = path.join(resources, `mipmap-${density}`, 'ic_launcher_foreground.png')
      const metadata = await sharp(foreground).metadata()
      assert.deepEqual([metadata.width, metadata.height], [canvas, canvas])
      // The flattened artwork fills the content square exactly; the transparent rim pins the safe-zone inset.
      assert.deepEqual(await alphaBounds(foreground), [inset, inset, inset + content - 1, inset + content - 1])
    }
    assert.deepEqual(packageWith('--version', '1.2.3-alpha-20261202-aabbccdd', '--version-code', '2100000000'), {
      task: 'assembleDebug',
      versionArgs: [
        '-PappVersionName=1.2.3-alpha-20261202-aabbccdd',
        '-PappVersionCode=2100000000',
      ],
      appResources: 'target/rune-android/res',
    })
    assert.deepEqual(packageWith('--release', '--version', '1.2.3', '--version-code', '42'), {
      task: 'assembleRelease',
      versionArgs: [
        '-PappVersionName=1.2.3',
        '-PappVersionCode=42',
      ],
      appResources: 'target/rune-android/res',
    })
    assert.deepEqual(packageWith('--play', '--release', '--version', '2.0.0', '--version-code', '1'), {
      task: 'bundleRelease',
      versionArgs: [
        '-PappVersionName=2.0.0',
        '-PappVersionCode=1',
      ],
      appResources: 'target/rune-play/res',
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
  for (const args of [
    ['--play', '--abi', 'arm64-v8a', '--version', '2.0.0', '--version-code', '1'],
    ['--play', '--release', '--abi', 'x86_64', '--version', '2.0.0', '--version-code', '1'],
    ['--play', '--release', '--abi', 'arm64-v8a', '--version', '2.0.0'],
  ]) {
    const result = spawnSync(process.execPath, [script, ...args], {encoding: 'utf8', windowsHide: true})
    assert.equal(result.status, 1)
    assert.ok(result.stderr.includes('Play requires --release, --version, --version-code and --abi arm64-v8a'), result.stderr)
  }
})

test('the Android application declares the adaptive launcher icon and keeps APK installer permissions in direct builds only', async () => {
  const mainManifest = await readFile(fileURLToPath(new URL('../../packages/rune-app/android/src/main/AndroidManifest.xml', import.meta.url)), 'utf8')
  assert.match(mainManifest, /android:icon="@mipmap\/ic_launcher"/)
  assert.match(mainManifest, /android:roundIcon="@mipmap\/ic_launcher"/)
  assert.doesNotMatch(mainManifest, /REQUEST_INSTALL_PACKAGES|UPDATE_PACKAGES_WITHOUT_USER_ACTION|ApkUpdateProvider|ApkInstallReceiver/)
  const directManifest = await readFile(fileURLToPath(new URL('../../packages/rune-app/android/src/direct/AndroidManifest.xml', import.meta.url)), 'utf8')
  assert.match(directManifest, /REQUEST_INSTALL_PACKAGES/)
  assert.match(directManifest, /ApkUpdateProvider/)
  assert.match(directManifest, /ApkInstallReceiver/)
})

test('Android packaging stages an opaque icon source without flattening it onto the background', async () => {
  const artwork = await sharp({create: {width: 256, height: 256, channels: 3, background: {r: 51, g: 102, b: 153}}}).png().toBuffer()
  const {root, resources, packageWith} = await stagePackage(artwork)
  try {
    assert.deepEqual(packageWith(), {task: 'assembleDebug', versionArgs: [], appResources: 'target/rune-android/res'})
    for (const [density, [canvas, content]] of Object.entries(densities)) {
      const inset = (canvas - content) / 2
      const {data, info} = await sharp(path.join(resources, `mipmap-${density}`, 'ic_launcher_foreground.png')).raw().toBuffer({resolveWithObject: true})
      assert.deepEqual([info.width, info.height], [canvas, canvas])
      assert.equal(info.channels, 4)
      let foreign = 0
      for (let y = 0; y < info.height; y++) for (let x = 0; x < info.width; x++) {
        const i = (y * info.width + x) * 4
        const inside = x >= inset && x < inset + content && y >= inset && y < inset + content
        if (inside ? data[i + 3] !== 255 || data[i] !== 51 || data[i + 1] !== 102 || data[i + 2] !== 153 : data[i + 3] !== 0) foreign++
      }
      assert.equal(foreign, 0, `${density} foreground must keep the unflattened artwork inset ${inset}px on the transparent rim`)
    }
  } finally {
    await rm(root, {recursive: true, force: true})
  }
})

test('Android packaging refuses a non-square launcher icon source', async () => {
  const artwork = await sharp({create: {width: 256, height: 128, channels: 3, background: {r: 51, g: 102, b: 153}}}).png().toBuffer()
  const {root, packageWith} = await stagePackage(artwork)
  try {
    assert.throws(() => packageWith(), error => {
      assert.ok(String(error.stderr).includes('The launcher icon source must be square'), String(error.stderr))
      return true
    })
  } finally {
    await rm(root, {recursive: true, force: true})
  }
})

test('the staged monochrome layer is the line-art silhouette', async () => {
  const {root, resources, packageWith} = await stagePackage(await readFile(icon))
  try {
    assert.deepEqual(packageWith(), {task: 'assembleDebug', versionArgs: [], appResources: 'target/rune-android/res'})
    for (const [density, [canvas, content]] of Object.entries(densities)) {
      const inset = (canvas - content) / 2
      const {data, info} = await sharp(path.join(resources, `mipmap-${density}`, 'ic_launcher_monochrome.png')).raw().toBuffer({resolveWithObject: true})
      assert.deepEqual([info.width, info.height], [canvas, canvas])
      assert.equal(info.channels, 4)
      let minY = canvas, maxY = -1, ink = 0, foreign = 0
      for (let y = 0; y < canvas; y++) for (let x = 0; x < canvas; x++) {
        const i = (y * canvas + x) * 4
        if (data[i + 3] === 0) continue
        ink++
        if (data[i] !== 255 || data[i + 1] !== 255 || data[i + 2] !== 255
          || x < inset || x >= inset + content || y < inset || y >= inset + content) foreign++
        if (y < minY) minY = y
        if (y > maxY) maxY = y
      }
      assert.equal(foreign, 0, `${density} monochrome must be white, and only inside the safe-zone inset`)
      assert.deepEqual([minY, maxY], [inset, inset + content - 1], `${density} monochrome must span the artwork height`)
      assert.ok(ink > 0 && content * content - ink > content * content / 8, `${density} monochrome must be the line-art silhouette, not a solid square`)
    }
  } finally {
    await rm(root, {recursive: true, force: true})
  }
})
