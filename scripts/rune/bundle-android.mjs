// Package the compiled application library for direct APK distribution or Google Play.
import assert from 'node:assert/strict'
import {execFileSync, execSync} from 'node:child_process'
import {access, copyFile, mkdir, readFile, readdir, rm, writeFile} from 'node:fs/promises'
import {fileURLToPath} from 'node:url'
import {parseArgs} from 'node:util'
import path from 'node:path'
import sharp from 'sharp'
import {runeSource} from './source.mjs'

const root = fileURLToPath(new URL('../../', import.meta.url))
const {values} = parseArgs({options: {
  lib: {type: 'string'},
  abi: {type: 'string'},
  out: {type: 'string'},
  play: {type: 'boolean', default: false},
  version: {type: 'string'},
  'version-code': {type: 'string'},
  release: {type: 'boolean', default: false},
}})
const version = values.version
const versionCode = values['version-code']
const release = values.release
const play = values.play
assert(!play || (release && version && versionCode && values.abi === 'arm64-v8a'),
  'Play requires --release, --version, --version-code and --abi arm64-v8a')
// Keep version names safe to forward through the Windows Gradle batch launcher.
assert(version === undefined || /^[0-9A-Za-z][0-9A-Za-z._+-]*$/.test(version), 'Pass --version with a valid release label (e.g. 1.2.3-alpha.4)')
assert(versionCode === undefined || (/^[1-9]\d*$/.test(versionCode) && Number(versionCode) <= 2_100_000_000),
  'Pass --version-code with an integer in 1..=2100000000')
const target = process.env.CARGO_TARGET_DIR
assert(target && path.isAbsolute(target), 'Set CARGO_TARGET_DIR to the absolute existing Cargo cache')
const within = (base, file) => {const relative = path.relative(base, file); return relative !== '' && !relative.startsWith(`..${path.sep}`) && relative !== '..' && !path.isAbsolute(relative)}
assert(values.lib && path.isAbsolute(values.lib) && within(target, values.lib), 'Pass --lib with the compiled application library inside CARGO_TARGET_DIR')
const triples = {'arm64-v8a': 'aarch64-linux-android', x86_64: 'x86_64-linux-android'}
assert(Object.hasOwn(triples, values.abi), 'Pass --abi arm64-v8a or x86_64, matching the library target')
assert.equal(path.basename(values.lib), 'libandroid.so', 'Package the application library the android example builds')
assert(path.relative(target, values.lib).split(path.sep).includes(triples[values.abi]), `--abi ${values.abi} packages a library built for ${triples[values.abi]}`)
const out = path.resolve(root, values.out ?? (play ? 'target/rune-play' : 'target/rune-android'))
assert(within(path.join(root, 'target'), out), 'Bundle output must stay inside this checkout target directory')

const libraries = path.join(out, 'jniLibs')
await rm(libraries, {recursive: true, force: true})
await mkdir(path.join(libraries, values.abi), {recursive: true})
// RuneActivity loads the library its manifest names: `main`.
await copyFile(values.lib, path.join(libraries, values.abi, 'libmain.so'))
// If a native dependency links the NDK's shared C++ runtime, ship it beside libmain.so.
const runtime = 'libc++_shared.so'
if ((await readFile(values.lib)).includes(runtime)) {
  const ndk = process.env.ANDROID_NDK_HOME ?? process.env.ANDROID_NDK_ROOT
  assert(ndk, `Set ANDROID_NDK_HOME: the application library needs the NDK's ${runtime}`)
  const prebuilt = path.join(ndk, 'toolchains/llvm/prebuilt')
  const [host] = await readdir(prebuilt)
  const stagedRuntime = path.join(libraries, values.abi, runtime)
  await copyFile(path.join(prebuilt, host, 'sysroot/usr/lib', triples[values.abi], runtime), stagedRuntime)
  // The APK maps this library directly; preserve its loadable segments and remove only debug data.
  const strip = process.platform === 'win32' ? 'llvm-strip.exe' : 'llvm-strip'
  execFileSync(path.join(prebuilt, host, 'bin', strip), ['--strip-debug', stagedRuntime], {windowsHide: true})
}

const resources = path.join(out, 'res')
await rm(resources, {recursive: true, force: true})
const icon = path.join(root, 'images/CodeNomad-Icon.png')
await access(icon).catch(() => assert.fail(`Missing Android launcher icon source: ${icon}`))
const metadata = await sharp(icon).metadata()
assert(metadata.width === metadata.height, `The launcher icon source must be square: ${icon} is ${metadata.width}x${metadata.height}`)
await mkdir(path.join(resources, 'mipmap-anydpi-v26'), {recursive: true})
await writeFile(path.join(resources, 'mipmap-anydpi-v26/ic_launcher.xml'), `<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />
    <monochrome android:drawable="@mipmap/ic_launcher_monochrome" />
</adaptive-icon>
`)
await mkdir(path.join(resources, 'values'), {recursive: true})
await writeFile(path.join(resources, 'values/ic_launcher_background.xml'), `<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">#000000</color>
</resources>
`)
const background = '#000000'
const {channels} = await sharp(icon).stats()
const transparent = channels.length === 4 && channels[3].min < 255
for (const [density, canvas] of Object.entries({mdpi: 108, hdpi: 162, xhdpi: 216, xxhdpi: 324, xxxhdpi: 432})) {
  const directory = path.join(resources, `mipmap-${density}`)
  await mkdir(directory, {recursive: true})
  // Masks crop the rim; 68/108 puts the hexagon tips 34dp from center, 1dp past the 33dp safe circle and 2dp inside the 36dp circle mask.
  const content = Math.round(canvas * 68 / 108)
  const inset = Math.round((canvas - content) / 2)
  const artwork = transparent ? sharp(icon).flatten({background}) : sharp(icon)
  const scaled = await artwork.resize(content, content).png().toBuffer()
  await sharp({create: {width: canvas, height: canvas, channels: 4, background: {r: 0, g: 0, b: 0, alpha: 0}}})
    .composite([{input: scaled, left: inset, top: inset}]).png().toFile(path.join(directory, 'ic_launcher_foreground.png'))
  // Themed icons tint one drawable: white pixels with the artwork's luminance as alpha keep only the line art.
  const luminance = await sharp(scaled).greyscale().raw().toBuffer()
  const silhouette = Buffer.alloc(content * content * 4, 255)
  for (let i = 0; i < content * content; i++) silhouette[i * 4 + 3] = luminance[i]
  await sharp({create: {width: canvas, height: canvas, channels: 4, background: {r: 0, g: 0, b: 0, alpha: 0}}})
    .composite([{input: silhouette, left: inset, top: inset, raw: {width: content, height: content, channels: 4}}])
    .png().toFile(path.join(directory, 'ic_launcher_monochrome.png'))
}

const project = path.join(root, 'packages/rune-app/android')
const gradle = process.env.RUNE_GRADLE ?? 'gradle'
// One build per call: no Gradle or Kotlin daemon stays behind holding the output directory.
const kotlin = path.join(runeSource(root, triples[values.abi]), 'android/src/main/java')
await access(path.join(kotlin, 'dev/rune/RuneActivity.kt')).catch(() => assert.fail('The locked Rune has no Android host: the workspace must follow a Rune that ships one'))
// Gradle's caches and Kotlin's session files stay under the output, out of the source tree.
// Without the stack trace, a failed packaging step does not name its cause.
const args = ['--quiet', '--stacktrace', '--no-daemon', '-Pkotlin.compiler.execution.strategy=in-process', `-Pkotlin.project.persistent.dir=${path.join(out, 'kotlin')}`,
  '--project-dir', project, '--project-cache-dir', path.join(out, 'gradle-cache'),
  `-PruneKotlin=${kotlin}`, `-PappLibraries=${libraries}`, `-PappResources=${resources}`, `-Poutput=${path.join(out, 'build')}`]
if (version !== undefined) args.push(`-PappVersionName=${version}`)
if (versionCode !== undefined) args.push(`-PappVersionCode=${versionCode}`)
args.push(`-PplayStore=${play}`, play ? 'bundleRelease' : release ? 'assembleRelease' : 'assembleDebug')
// Gradle's Windows launcher is a batch file, which Node starts only through a shell. A bare
// name stays unquoted: quoted, the batch file resolves its own directory from the current one.
const quote = text => `"${text}"`
if (process.platform === 'win32') execSync([gradle.includes(' ') ? quote(gradle) : gradle, ...args.map(quote)].join(' '), {cwd: root, stdio: 'inherit', windowsHide: true})
else execFileSync(gradle, args, {cwd: root, stdio: 'inherit'})
const artifact = path.join(out, play
  ? 'build/outputs/bundle/release/codenomad-rune-android-release.aab'
  : release
  ? 'build/outputs/apk/release/codenomad-rune-android-release-unsigned.apk'
  : 'build/outputs/apk/debug/codenomad-rune-android-debug.apk')
await access(artifact).catch(() => assert.fail(`Missing Android artifact: ${artifact}`))
console.log(artifact)
