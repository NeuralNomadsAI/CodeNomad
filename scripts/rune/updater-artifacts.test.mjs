import assert from "node:assert/strict"
import { execFileSync, spawnSync } from "node:child_process"
import { createHash, generateKeyPairSync, randomBytes, scryptSync } from "node:crypto"
import { mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { fileURLToPath } from "node:url"
import {
  RUNE_MANIFEST_FILENAME,
  RUNE_TARGETS,
  SERVER_TARGETS,
  blake2b256,
  extractTrustedVersion,
  mergeRuneUpdater,
  parseMinisignSecretKey,
  pickScryptParams,
  signArtifact,
  stageRuneUpdater,
  verifyArtifact,
} from "./updater-artifacts.mjs"

const SCRIPT_PATH = fileURLToPath(new URL("./updater-artifacts.mjs", import.meta.url))

/**
 * Generates a real minisign Ed25519 keypair (encrypted with scrypt+BLAKE2b-256 or unencrypted)
 * in the exact binary format produced by `minisign` / `tauri signer generate`.
 */
function generateMinisignKeypair({ password = "", encrypted = true, outerBase64 = true } = {}) {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519")
  const spki = publicKey.export({ format: "der", type: "spki" })
  const pkcs8 = privateKey.export({ format: "der", type: "pkcs8" })
  const pubBytes = spki.subarray(-32)
  const seed = pkcs8.subarray(-32)
  const keyId = randomBytes(8)

  const sigAlg = Buffer.from("Ed")
  const sk = Buffer.concat([seed, pubBytes])
  const checksum = blake2b256(Buffer.concat([sigAlg, keyId, sk]))
  const plain = Buffer.concat([keyId, sk, checksum])

  const kdfAlg = encrypted ? Buffer.from("Sc") : Buffer.from([0, 0])
  const cksumAlg = Buffer.from("B2")
  const salt = encrypted ? randomBytes(32) : Buffer.alloc(32)
  // Fast interactive-scale test parameters (N=1024, r=8, p=1) for unit tests.
  const opslimit = encrypted ? 32768n : 0n
  const memlimit = encrypted ? 1048576n : 0n

  let keyBox = plain
  if (encrypted) {
    const { N, r, p, maxmem } = pickScryptParams(opslimit, memlimit)
    const stream = scryptSync(Buffer.from(password, "utf8"), salt, 104, { N, r, p, maxmem })
    keyBox = Buffer.alloc(104)
    for (let i = 0; i < 104; i++) keyBox[i] = plain[i] ^ stream[i]
  }

  const limits = Buffer.alloc(16)
  limits.writeBigUInt64LE(opslimit, 0)
  limits.writeBigUInt64LE(memlimit, 8)
  const secPacket = Buffer.concat([sigAlg, kdfAlg, cksumAlg, salt, limits, keyBox])
  const secText = `untrusted comment: minisign encrypted secret key\n${secPacket.toString("base64")}\n`

  const pubPacket = Buffer.concat([sigAlg, keyId, pubBytes])
  const pubText = `untrusted comment: minisign public key: ${keyId.toString("hex").toUpperCase()}\n${pubPacket.toString("base64")}\n`

  return {
    secretKey: outerBase64 ? Buffer.from(secText, "utf8").toString("base64") : secText,
    publicKey: Buffer.from(pubText, "utf8").toString("base64"),
    keyId,
  }
}

test("blake2b256 matches official RFC 7693 test vectors", () => {
  assert.equal(
    blake2b256(Buffer.from("")).toString("hex"),
    "0e5751c026e543b2e8ab2eb06099daa1d1e5df47778f7787faab45cdf12fe3a8",
  )
  assert.equal(
    blake2b256(Buffer.from("abc")).toString("hex"),
    "bddd813c634239723171ef3fee98579b94964e3bb1cb3e427262c8c068d52319",
  )
})

test("pickScryptParams maps libsodium interactive and sensitive limits accurately", () => {
  const interactive = pickScryptParams(524288n, 16777216n)
  assert.equal(interactive.N, 16384)
  assert.equal(interactive.r, 8)
  assert.equal(interactive.p, 1)

  const sensitive = pickScryptParams(33554432n, 1073741824n)
  assert.equal(sensitive.N, 1048576)
  assert.equal(sensitive.r, 8)
  assert.equal(sensitive.p, 1)
  assert.ok(sensitive.maxmem >= 1024 ** 3)
})

for (const version of [
  "02.0.0", "2.0.0-01", "2.0.0-alpha..1", "2.0.0+build.",
  "18446744073709551616.0.0", "0.18446744073709551616.0", "0.0.18446744073709551616",
]) {
  test(`updater rejects ${version} before requiring keys`, () => {
    const options = { version, repository: "owner/repo", tag: `v${version}` }
    assert.throws(() => signArtifact({ version, fileName: "payload" }), /Invalid updater version/)
    assert.throws(() => stageRuneUpdater({ ...options, target: "windows-x86_64-rune" }), /Invalid updater version/)
    assert.throws(() => mergeRuneUpdater(options), /Invalid updater version/)
  })
}

test("updater accepts u64::MAX and larger numeric prerelease identifiers", () => {
  const version = "18446744073709551615.0.0-18446744073709551616+001"
  const { secretKey } = generateMinisignKeypair({ encrypted: false })
  const { trustedComment } = signArtifact({ version, fileName: "payload", bytes: Buffer.from("test"), privateKey: secretKey })
  assert.equal(extractTrustedVersion(trustedComment), version)
})

test("sign and verify CLI reject malformed versions before requiring a key or reading files", () => {
  for (const command of ["sign", "verify"]) {
    const result = spawnSync(process.execPath, [SCRIPT_PATH, command, "payload", "--version", "2.0.0-01"],
      { env: { ...process.env, TAURI_UPDATER_PUBKEY: "" }, encoding: "utf8", windowsHide: true })
    assert.notEqual(result.status, 0)
    assert.match(result.stderr, /Invalid updater version: 2\.0\.0-01/)
  }
})

test("sign and verify work for both scrypt-encrypted and unencrypted minisign keys", () => {
  const payload = Buffer.from("codenomad-rune-installer-binary-bytes")
  const version = "0.22.0-alpha-20261129-08f1a3ea"

  for (const opts of [
    { password: "s3cr3t-password!", encrypted: true, outerBase64: true },
    { password: "plain-text-key-pw", encrypted: true, outerBase64: false },
    { password: "", encrypted: false, outerBase64: true },
  ]) {
    const pair = generateMinisignKeypair(opts)
    const parsed = parseMinisignSecretKey(pair.secretKey, opts.password)
    assert.equal(parsed.publicKeyEncoded, pair.publicKey)

    const { signature, trustedComment } = signArtifact({
      bytes: payload,
      fileName: "codenomad-rune-setup.exe",
      version,
      privateKey: pair.secretKey,
      password: opts.password,
      publicKey: pair.publicKey,
      timestamp: 1764381600,
    })

    const verified = verifyArtifact(payload, signature, pair.publicKey)
    assert.equal(verified, trustedComment)
    assert.equal(extractTrustedVersion(verified), version)
    assert.match(verified, /\tprehashed$/)

    // Tampering with payload bytes must fail verification.
    const tampered = Buffer.from(payload)
    tampered[0] ^= 0xff
    assert.throws(() => verifyArtifact(tampered, signature, pair.publicKey), /verification failed/i)

    // Tampering with trusted comment version must fail global signature verification.
    const rawSig = Buffer.from(signature, "base64").toString("utf8")
    const forgedSig = Buffer.from(rawSig.replace(version, "9.9.9"), "utf8").toString("base64")
    assert.throws(() => verifyArtifact(payload, forgedSig, pair.publicKey), /verification failed/i)

    // Wrong decryption password must fail checksum verification for encrypted keys.
    if (opts.encrypted) {
      assert.throws(() => parseMinisignSecretKey(pair.secretKey, "wrong-password"), /checksum/i)
    }
  }
})

test("stable publication verifies all five signed fragments, payloads and the signed manifest", () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "cn-rune-updater-"))
  try {
    const version = "0.22.0"
    const tag = `rune-v${version}`
    const repository = "NeuralNomadsAI/CodeNomad"
    const keypair = generateMinisignKeypair({ password: "ci-password", encrypted: true })
    const otherKey = generateMinisignKeypair({ password: "other-password", encrypted: true })

    const fragmentsDir = path.join(root, "fragments")
    const payloadsDir = path.join(root, "payloads")
    mkdirSync(payloadsDir)
    const assets = []
    const targets = Object.keys(RUNE_TARGETS)
    assert.equal(targets.length, 5)
    assert.equal(RUNE_TARGETS["linux-aarch64-rune"].assetName(version), "CodeNomad-Rune-linux-arm64-0.22.0.AppImage")
    const verifyEnv = { ...process.env, TAURI_UPDATER_PUBKEY: keypair.publicKey }
    const signEnv = {
      ...verifyEnv,
      TAURI_SIGNING_PRIVATE_KEY: keypair.secretKey,
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "ci-password",
    }

    const stage = (target, extension, assetName) => {
      const payload = Buffer.from(`rune-binary-${target}-${version}`)
      const srcPath = path.join(root, `raw-${target}${extension}`)
      const sigPath = `${srcPath}.sig`
      writeFileSync(srcPath, payload)

      execFileSync(
        process.execPath,
        [SCRIPT_PATH, "sign", srcPath, "--version", version, "--out", sigPath],
        {
          env: signEnv,
          windowsHide: true,
        },
      )

      execFileSync(
        process.execPath,
        [
          SCRIPT_PATH,
          "stage",
          target,
          "--artifact",
          srcPath,
          "--signature",
          sigPath,
          "--version",
          version,
          "--output",
          fragmentsDir,
          "--repository",
          repository,
          "--tag",
          tag,
        ],
        {
          env: verifyEnv,
          windowsHide: true,
        },
      )

      const fragmentPath = path.join(fragmentsDir, `${target}.json`)
      const fragment = JSON.parse(readFileSync(fragmentPath, "utf8"))
      assert.equal(fragment.platform, target)
      assert.equal(fragment.asset, assetName)
      assert.equal(fragment.sha256, createHash("sha256").update(payload).digest("hex"))
      assert.deepEqual(readFileSync(path.join(fragmentsDir, fragment.asset)), payload)
      execFileSync(process.execPath, [SCRIPT_PATH, "sign", fragmentPath, "--version", version], {
        env: signEnv,
        windowsHide: true,
      })
      writeFileSync(path.join(payloadsDir, fragment.asset), payload)
      return { name: fragment.asset, digest: `sha256:${fragment.sha256}`, state: "uploaded" }
    }
    for (const target of targets) {
      assets.push(stage(target, RUNE_TARGETS[target].extension, RUNE_TARGETS[target].assetName(version)))
    }

    // Stage rejects version mismatch between signature and --version.
    const winSrc = path.join(root, "raw-windows-x86_64-rune.exe")
    assert.throws(
      () =>
        stageRuneUpdater({
          target: "windows-x86_64-rune",
          artifactPath: winSrc,
          signaturePath: `${winSrc}.sig`,
          version: "0.99.0-alpha-20261129-00000000",
          outputDir: path.join(root, "bad-version"),
          publicKey: keypair.publicKey,
          repository,
          tag,
        }),
      /does not record version/,
    )

    // Stage rejects mismatched public key.
    assert.throws(
      () =>
        stageRuneUpdater({
          target: "windows-x86_64-rune",
          artifactPath: winSrc,
          signaturePath: `${winSrc}.sig`,
          version,
          outputDir: path.join(root, "bad-key"),
          publicKey: otherKey.publicKey,
          repository,
          tag,
        }),
      /mismatched signing key/i,
    )

    const assetsJsonPath = path.join(root, "release-assets.json")
    writeFileSync(assetsJsonPath, JSON.stringify({ assets }, null, 2))
    const manifestPath = path.join(root, RUNE_MANIFEST_FILENAME)

    execFileSync(
      process.execPath,
      [
        SCRIPT_PATH,
        "merge-signed",
        "--fragments-dir",
        fragmentsDir,
        "--payloads-dir",
        payloadsDir,
        "--assets-json",
        assetsJsonPath,
        "--version",
        version,
        "--repository",
        repository,
        "--tag",
        tag,
        "--output",
        manifestPath,
      ],
      { env: verifyEnv, windowsHide: true },
    )

    const manifest = JSON.parse(readFileSync(manifestPath, "utf8"))
    assert.equal(manifest.version, version)
    assert.deepEqual(Object.keys(manifest.platforms).sort(), [...targets].sort())
    for (const target of targets) {
      const entry = manifest.platforms[target]
      assert.ok(entry.url.startsWith(`https://github.com/${repository}/releases/download/`))
      assert.ok(entry.url.endsWith(encodeURIComponent(RUNE_TARGETS[target].assetName(version))))
      assert.ok(entry.signature.length > 0)
      assert.match(entry.sha256, /^[0-9a-f]{64}$/)
    }

    const merge = (overrides = {}) => mergeRuneUpdater({
      fragmentsDir, payloadsDir, assets, repository, tag, version, publicKey: keypair.publicKey, ...overrides,
    })
    assert.throws(() => merge({ assets: assets.slice(1) }), /digest mismatch/i)
    assert.throws(() => merge({ assets: [...assets, assets[0]] }), /digest mismatch/i)
    assert.throws(() => merge({ publicKey: otherKey.publicKey }), /mismatched signing key/i)
    assert.throws(() => merge({ tag: "rune-v0.22.1" }), /matching tag/i)

    const armFragment = path.join(fragmentsDir, "linux-aarch64-rune.json")
    renameSync(armFragment, `${armFragment}.missing`)
    assert.throws(() => merge(), /for each target/i)
    renameSync(`${armFragment}.missing`, armFragment)
    const original = readFileSync(armFragment)
    writeFileSync(armFragment, Buffer.concat([original, Buffer.from(" ")]))
    assert.throws(() => merge(), /signature verification failed/i)
    writeFileSync(armFragment, original)

    const apkName = `CodeNomad-Rune-android-arm64-${version}.apk`
    const debugApk = { name: apkName.replace(/\.apk$/, "-debug.apk"), state: "uploaded" }
    assert.deepEqual(merge({ assets: [...assets, debugApk] }), manifest)
    assert.throws(() => merge({ assets: [...assets, { name: apkName }] }), /for each target/i)
    const apk = stage("android-arm64", ".apk", apkName)
    assert.deepEqual(merge({ assets: [...assets, apk] }).platforms["android-arm64"], {
      url: `https://github.com/${repository}/releases/download/${tag}/${apkName}`,
      signature: JSON.parse(readFileSync(path.join(fragmentsDir, "android-arm64.json"), "utf8")).signature,
      sha256: apk.digest.slice("sha256:".length),
    })

    const serverAssets = Object.entries(SERVER_TARGETS).map(([target, spec]) =>
      stage(target, spec.extension, spec.assetName(version)),
    )
    const mergedWithServers = merge({ assets: [...assets, apk, ...serverAssets] })
    for (const [target, spec] of Object.entries(SERVER_TARGETS)) {
      const entry = mergedWithServers.platforms[target]
      assert.ok(entry, `missing server target ${target}`)
      assert.equal(entry.url, `https://github.com/${repository}/releases/download/${tag}/${spec.assetName(version)}`)
      assert.match(entry.sha256, /^[0-9a-f]{64}$/)
    }
    assert.throws(() => merge({ assets: [...assets, { ...apk, digest: assets[0].digest }, ...serverAssets] }), /digest mismatch/i)

    writeFileSync(path.join(payloadsDir, assets[0].name), "tampered bytes")
    assert.throws(() => merge({ assets: [...assets, apk, ...serverAssets] }), /digest mismatch/i)

    execFileSync(process.execPath, [SCRIPT_PATH, "sign", manifestPath, "--version", version], {
      env: signEnv,
      windowsHide: true,
    })
    const verifyManifest = () => execFileSync(process.execPath, [SCRIPT_PATH, "verify", manifestPath, "--version", version], {
      env: verifyEnv,
      windowsHide: true,
      stdio: "pipe",
    })
    verifyManifest()
    writeFileSync(manifestPath, JSON.stringify({ ...manifest, version: "0.99.0" }))
    assert.throws(verifyManifest, /signature verification failed/i)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test("the default-branch alpha workflow can still merge its four staged receipts", () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "cn-rune-legacy-alpha-"))
  try {
    const version = "1.2.3-alpha-20261201-01234567"
    const tag = `v${version}`
    const repository = "NeuralNomadsAI/CodeNomad"
    const key = generateMinisignKeypair({ encrypted: false })
    const bytes = Buffer.from("legacy updater payload")
    const artifactPath = path.join(root, "legacy-payload")
    const signaturePath = `${artifactPath}.sig`
    writeFileSync(artifactPath, bytes)
    writeFileSync(signaturePath, signArtifact({ bytes, fileName: artifactPath, version, privateKey: key.secretKey }).signature)
    const fragmentsDir = path.join(root, "fragments")
    const targets = Object.keys(RUNE_TARGETS).filter((target) => target !== "linux-aarch64-rune")
    const assets = targets.map((target) => {
      const { asset, sha256 } = stageRuneUpdater({
        target, artifactPath, signaturePath, version, outputDir: fragmentsDir, publicKey: key.publicKey, repository, tag,
      })
      assert.deepEqual(readFileSync(path.join(fragmentsDir, asset)), bytes)
      return { name: asset, digest: `sha256:${sha256}` }
    })
    const assetsJson = path.join(root, "release-assets.json")
    const output = path.join(root, "latest-rune.json")
    writeFileSync(assetsJson, JSON.stringify({ assets }))
    execFileSync(process.execPath, [
      SCRIPT_PATH, "merge", "--fragments-dir", fragmentsDir, "--assets-json", assetsJson,
      "--repository", repository, "--tag", tag, "--output", output,
    ], { windowsHide: true })
    const manifest = JSON.parse(readFileSync(output, "utf8"))
    assert.equal(manifest.version, version)
    assert.deepEqual(Object.keys(manifest.platforms).sort(), targets.sort())
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
