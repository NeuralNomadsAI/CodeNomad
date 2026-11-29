import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { createHash, generateKeyPairSync, randomBytes, scryptSync } from "node:crypto"
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { fileURLToPath } from "node:url"
import {
  RUNE_MANIFEST_FILENAME,
  RUNE_TARGETS,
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

test("stage and merge produce latest-rune.json and reject version/key/digest mismatches", () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "cn-rune-updater-"))
  try {
    const version = "0.22.0-alpha-20261129-08f1a3ea"
    const tag = `v${version}`
    const repository = "NeuralNomadsAI/CodeNomad"
    const keypair = generateMinisignKeypair({ password: "ci-password", encrypted: true })
    const otherKey = generateMinisignKeypair({ password: "other-password", encrypted: true })

    const fragmentsDir = path.join(root, "fragments")
    const assets = []
    const targets = Object.keys(RUNE_TARGETS)

    for (const target of targets) {
      const payload = Buffer.from(`rune-binary-${target}-${version}`)
      const srcPath = path.join(root, `raw-${target}${RUNE_TARGETS[target].extension}`)
      const sigPath = `${srcPath}.sig`
      writeFileSync(srcPath, payload)

      execFileSync(
        process.execPath,
        [SCRIPT_PATH, "sign", srcPath, "--version", version, "--out", sigPath],
        {
          env: {
            ...process.env,
            TAURI_SIGNING_PRIVATE_KEY: keypair.secretKey,
            TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "ci-password",
            TAURI_UPDATER_PUBKEY: keypair.publicKey,
          },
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
          env: { ...process.env, TAURI_UPDATER_PUBKEY: keypair.publicKey },
          windowsHide: true,
        },
      )

      const fragment = JSON.parse(readFileSync(path.join(fragmentsDir, `${target}.json`), "utf8"))
      assert.equal(fragment.platform, target)
      assert.equal(fragment.asset, RUNE_TARGETS[target].assetName(version))
      assert.equal(fragment.sha256, createHash("sha256").update(payload).digest("hex"))
      assets.push({ name: fragment.asset, digest: `sha256:${fragment.sha256}` })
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
        "merge",
        "--fragments-dir",
        fragmentsDir,
        "--assets-json",
        assetsJsonPath,
        "--repository",
        repository,
        "--tag",
        tag,
        "--output",
        manifestPath,
      ],
      { windowsHide: true },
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

    // Merge rejects tampered digest in GitHub release assets.
    const parsedFragments = targets.map((t) =>
      JSON.parse(readFileSync(path.join(fragmentsDir, `${t}.json`), "utf8")),
    )
    const badAssets = assets.map((a, i) => (i === 0 ? { ...a, digest: `sha256:${"0".repeat(64)}` } : a))
    assert.throws(
      () => mergeRuneUpdater(parsedFragments, badAssets, { repository, tag }),
      /digest mismatch/i,
    )

    // Merge rejects duplicate targets.
    assert.throws(
      () => mergeRuneUpdater([parsedFragments[0], parsedFragments[0]], assets, { repository, tag }),
      /duplicate/i,
    )

    // Merge rejects mismatched publicKeyHash across platforms.
    const mixedKey = [parsedFragments[0], { ...parsedFragments[1], publicKeyHash: "f".repeat(64) }]
    assert.throws(
      () => mergeRuneUpdater(mixedKey, assets, { repository, tag }),
      /signing keys do not match/i,
    )
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
