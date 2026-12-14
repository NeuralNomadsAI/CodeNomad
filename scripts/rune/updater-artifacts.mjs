// Sign, stage, verify, and merge CodeNomad Rune desktop updater artifacts (`latest-rune.json`).
// Zero external dependencies: uses only Node built-ins (`node:crypto`, `node:fs`, `node:path`).
import { copyFileSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { basename, join, resolve } from "node:path"
import {
  createHash,
  createPrivateKey,
  createPublicKey,
  scryptSync,
  sign,
  timingSafeEqual,
  verify,
} from "node:crypto"
import { pathToFileURL } from "node:url"
import { parseArgs } from "node:util"

export const RUNE_MANIFEST_FILENAME = "latest-rune.json"

export const RUNE_TARGETS = {
  "windows-x86_64-rune": {
    assetName: (version) => `CodeNomad-Rune-windows-x64-${version}-setup.exe`,
    extension: ".exe",
  },
  "darwin-aarch64-rune": {
    assetName: (version) => `CodeNomad-Rune-macos-arm64-${version}.app.tar.gz`,
    extension: ".app.tar.gz",
  },
  "darwin-x86_64-rune": {
    assetName: (version) => `CodeNomad-Rune-macos-x64-${version}.app.tar.gz`,
    extension: ".app.tar.gz",
  },
  "linux-x86_64-rune": {
    assetName: (version) => `CodeNomad-Rune-linux-x64-${version}.AppImage`,
    extension: ".AppImage",
  },
  "linux-aarch64-rune": {
    assetName: (version) => `CodeNomad-Rune-linux-arm64-${version}.AppImage`,
    extension: ".AppImage",
  },
}

export const SERVER_TARGETS = {
  "windows-x86_64-server": {
    assetName: (version) => `CodeNomad-Server-windows-x64-${version}.zip`,
    extension: ".zip",
  },
  "darwin-aarch64-server": {
    assetName: (version) => `CodeNomad-Server-macos-arm64-${version}.tar.gz`,
    extension: ".tar.gz",
  },
  "darwin-x86_64-server": {
    assetName: (version) => `CodeNomad-Server-macos-x64-${version}.tar.gz`,
    extension: ".tar.gz",
  },
  "linux-x86_64-server": {
    assetName: (version) => `CodeNomad-Server-linux-x64-${version}.tar.gz`,
    extension: ".tar.gz",
  },
  "linux-aarch64-server": {
    assetName: (version) => `CodeNomad-Server-linux-arm64-${version}.tar.gz`,
    extension: ".tar.gz",
  },
}

const ANDROID_TARGET = "android-arm64"
const ANDROID_APK = {
  assetName: (version) => `CodeNomad-Rune-android-arm64-${version}.apk`,
}

const MASK64 = 0xffffffffffffffffn
const SEMVER_RE = /^(\d{1,20}\.\d{1,20}\.\d{1,20})(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/

function assertVersion(version) {
  const match = typeof version === "string" && SEMVER_RE.exec(version)
  // Rust's semver::Version stores only major, minor and patch as u64.
  if (!match || match[1].split(".").some((id) => /^0\d/.test(id) || BigInt(id) > MASK64) ||
      match[2]?.split(".").some((id) => /^0\d+$/.test(id))) {
    throw new Error(`Invalid updater version: ${version}`)
  }
}

const REPO_RE = /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/
const ED25519_SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex")
const ED25519_PKCS8_PREFIX = Buffer.from("302e020100300506032b657004220420", "hex")

const BLAKE2B_IV = [
  0x6a09e667f3bcc908n,
  0xbb67ae8584caa73bn,
  0x3c6ef372fe94f82bn,
  0xa54ff53a5f1d36f1n,
  0x510e527fade682d1n,
  0x9b05688c2b3e6c1fn,
  0x1f83d9abfb41bd6bn,
  0x5be0cd19137e2179n,
]
const BLAKE2B_SIGMA = [
  [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
  [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
  [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
  [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
  [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
  [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
  [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
  [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
  [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
  [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
  [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
  [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
]

function rotr64(x, n) {
  return ((x >> n) | (x << (64n - n))) & MASK64
}

/**
 * Pure-JS RFC 7693 unkeyed BLAKE2b-256 (32-byte digest), used to verify minisign secret-key
 * checksums because Node's OpenSSL binding exposes `blake2b512` without custom outputLength.
 */
export function blake2b256(input) {
  const data = Buffer.isBuffer(input) ? input : Buffer.from(input)
  const h = BLAKE2B_IV.slice()
  h[0] ^= 0x01010020n // digest length 32, key length 0, fanout 1, depth 1

  const v = new Array(16)
  const m = new Array(16)
  const mix = (a, b, c, d, x, y) => {
    v[a] = (v[a] + v[b] + x) & MASK64
    v[d] = rotr64(v[d] ^ v[a], 32n)
    v[c] = (v[c] + v[d]) & MASK64
    v[b] = rotr64(v[b] ^ v[c], 24n)
    v[a] = (v[a] + v[b] + y) & MASK64
    v[d] = rotr64(v[d] ^ v[a], 16n)
    v[c] = (v[c] + v[d]) & MASK64
    v[b] = rotr64(v[b] ^ v[c], 63n)
  }

  const compress = (block, t, last) => {
    for (let i = 0; i < 16; i++) m[i] = block.readBigUInt64LE(i * 8)
    for (let i = 0; i < 8; i++) {
      v[i] = h[i]
      v[i + 8] = BLAKE2B_IV[i]
    }
    v[12] ^= t & MASK64
    v[13] ^= t >> 64n
    if (last) v[14] = ~v[14] & MASK64
    for (let round = 0; round < 12; round++) {
      const s = BLAKE2B_SIGMA[round]
      mix(0, 4, 8, 12, m[s[0]], m[s[1]])
      mix(1, 5, 9, 13, m[s[2]], m[s[3]])
      mix(2, 6, 10, 14, m[s[4]], m[s[5]])
      mix(3, 7, 11, 15, m[s[6]], m[s[7]])
      mix(0, 5, 10, 15, m[s[8]], m[s[9]])
      mix(1, 6, 11, 12, m[s[10]], m[s[11]])
      mix(2, 7, 8, 13, m[s[12]], m[s[13]])
      mix(3, 4, 9, 14, m[s[14]], m[s[15]])
    }
    for (let i = 0; i < 8; i++) h[i] ^= v[i] ^ v[i + 8]
  }

  let offset = 0
  let total = 0n
  while (data.length - offset > 128) {
    total += 128n
    compress(data.subarray(offset, offset + 128), total, false)
    offset += 128
  }
  const tail = Buffer.alloc(128)
  const remaining = data.length - offset
  data.copy(tail, 0, offset)
  total += BigInt(remaining)
  compress(tail, total, true)

  const out = Buffer.alloc(32)
  for (let i = 0; i < 4; i++) out.writeBigUInt64LE(h[i], i * 8)
  return out
}

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex")

function decodeMinisignText(raw, label) {
  const trimmed = String(raw ?? "").trim()
  if (!trimmed) throw new Error(`Missing ${label}`)
  if (trimmed.startsWith("untrusted comment:")) return trimmed
  const decoded = Buffer.from(trimmed, "base64").toString("utf8").trim()
  if (!decoded.startsWith("untrusted comment:")) {
    throw new Error(`Invalid ${label}: missing untrusted comment header`)
  }
  return decoded
}

/**
 * Maps minisign/libsodium `(opslimit, memlimit)` to `(N, r, p)` matching
 * `crypto_pwhash_scryptsalsa208sha256_pickparams` and `minisign-crate`.
 */
export function pickScryptParams(opslimitBig, memlimitBig) {
  const opslimit = opslimitBig < 32768n ? 32768n : opslimitBig
  const memlimit = memlimitBig
  const r = 8
  let p = 1
  let logN = 1
  if (opslimit < memlimit / 32n) {
    const maxN = opslimit / BigInt(r * 4)
    while (logN < 63 && (1n << BigInt(logN)) <= maxN / 2n) logN++
  } else {
    const maxN = memlimit / BigInt(r * 128)
    while (logN < 63 && (1n << BigInt(logN)) <= maxN / 2n) logN++
    const maxrp = (opslimit / 4n) / (1n << BigInt(logN))
    const clamped = maxrp > 0x3fffffffn ? 0x3fffffffn : maxrp
    p = Math.max(1, Number(clamped / BigInt(r)))
  }
  const N = Number(1n << BigInt(logN))
  if (!Number.isSafeInteger(N) || N < 2 || N > 1 << 24) {
    throw new Error(`Unsupported minisign scrypt cost N=${N}`)
  }
  const maxmem = Math.min(4 * 1024 ** 3, Math.max(64 * 1024 * 1024, 256 * N * r))
  return { N, r, p, maxmem }
}

/**
 * Parses a minisign secret key (plain 2-line text or outer-base64-encoded), decrypting it
 * with scrypt + BLAKE2b-256 checksum verification when `kdf_alg == "Sc"`.
 */
export function parseMinisignSecretKey(encodedKey, password = "") {
  const text = decodeMinisignText(encodedKey, "minisign secret key")
  const lines = text.split(/\r?\n/).filter((line) => line.length > 0)
  if (lines.length !== 2) throw new Error(`Invalid minisign secret key: expected 2 lines, got ${lines.length}`)
  const packet = Buffer.from(lines[1].trim(), "base64")
  if (packet.length !== 158) {
    throw new Error(`Invalid minisign secret key packet length: expected 158, got ${packet.length}`)
  }
  const sigAlg = packet.subarray(0, 2)
  const kdfAlg = packet.subarray(2, 4)
  const cksumAlg = packet.subarray(4, 6)
  if (!sigAlg.equals(Buffer.from("Ed"))) throw new Error("Unsupported minisign secret key algorithm")
  if (!cksumAlg.equals(Buffer.from("B2"))) throw new Error("Unsupported minisign secret key checksum algorithm")

  const kdfSalt = packet.subarray(6, 38)
  const kdfOpslimit = packet.readBigUInt64LE(38)
  const kdfMemlimit = packet.readBigUInt64LE(46)
  const encrypted = packet.subarray(54, 158)

  let keynumSkChk
  if (kdfAlg.equals(Buffer.from("Sc"))) {
    const { N, r, p, maxmem } = pickScryptParams(kdfOpslimit, kdfMemlimit)
    const stream = scryptSync(Buffer.from(String(password ?? ""), "utf8"), kdfSalt, 104, { N, r, p, maxmem })
    keynumSkChk = Buffer.alloc(104)
    for (let i = 0; i < 104; i++) keynumSkChk[i] = encrypted[i] ^ stream[i]
  } else if (kdfAlg.equals(Buffer.from([0, 0]))) {
    keynumSkChk = Buffer.from(encrypted)
  } else {
    throw new Error(`Unsupported minisign KDF algorithm: ${kdfAlg.toString("hex")}`)
  }

  const keyId = keynumSkChk.subarray(0, 8)
  const sk = keynumSkChk.subarray(8, 72)
  const storedChecksum = keynumSkChk.subarray(72, 104)
  const expectedChecksum = blake2b256(Buffer.concat([sigAlg, keyId, sk]))
  if (!timingSafeEqual(storedChecksum, expectedChecksum)) {
    throw new Error("Minisign secret key checksum verification failed (wrong password or corrupted key)")
  }

  const seed = sk.subarray(0, 32)
  const embeddedPublicKey = sk.subarray(32, 64)
  const privateKey = createPrivateKey({
    key: Buffer.concat([ED25519_PKCS8_PREFIX, seed]),
    format: "der",
    type: "pkcs8",
  })
  const derivedPublicKey = createPublicKey(privateKey)
    .export({ format: "der", type: "spki" })
    .subarray(-32)
  if (!timingSafeEqual(derivedPublicKey, embeddedPublicKey)) {
    throw new Error("Minisign secret key public-key half does not match Ed25519 seed")
  }

  const pubPacket = Buffer.concat([Buffer.from("Ed"), keyId, embeddedPublicKey])
  const publicKeyEncoded = Buffer.from(
    `untrusted comment: minisign public key: ${keyId.toString("hex").toUpperCase()}\n${pubPacket.toString("base64")}\n`,
    "utf8",
  ).toString("base64")

  return { keyId, privateKey, publicKeyBytes: embeddedPublicKey, publicKeyEncoded }
}

/**
 * Verifies both minisign Ed25519 signatures (artifact data + trusted-comment global signature),
 * matching `crates/codenomad-desktop-updater/src/minisign.rs`.
 */
export function verifyArtifact(bytes, signature, publicKey) {
  const pubText = decodeMinisignText(publicKey, "minisign public key")
  const publicLines = pubText.split(/\r?\n/).filter((line) => line.length > 0)
  if (publicLines.length !== 2) throw new Error("Invalid minisign public key format")
  const key = Buffer.from(publicLines[1].trim(), "base64")

  const sigText = decodeMinisignText(signature, "minisign signature")
  const lines = sigText.split(/\r?\n/).filter((line) => line.length > 0)
  if (lines.length !== 4) throw new Error("Invalid minisign signature format")
  const packet = Buffer.from(lines[1].trim(), "base64")
  if (
    key.length !== 42 ||
    packet.length !== 74 ||
    key.subarray(0, 2).toString() !== "Ed" ||
    !key.subarray(2, 10).equals(packet.subarray(2, 10)) ||
    !lines[2].startsWith("trusted comment: ")
  ) {
    throw new Error("Invalid minisign signature or mismatched signing key")
  }
  const algorithm = packet.subarray(0, 2).toString()
  if (algorithm !== "ED" && algorithm !== "Ed") {
    throw new Error("Unsupported minisign signature algorithm")
  }
  const ed25519 = createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, key.subarray(10)]),
    format: "der",
    type: "spki",
  })
  const signed = packet.subarray(10)
  const payload = algorithm === "ED" ? createHash("blake2b512").update(bytes).digest() : bytes
  const comment = Buffer.from(lines[2].slice("trusted comment: ".length), "utf8")
  const globalSig = Buffer.from(lines[3].trim(), "base64")
  if (
    globalSig.length !== 64 ||
    !verify(null, payload, ed25519, signed) ||
    !verify(null, Buffer.concat([signed, comment]), ed25519, globalSig)
  ) {
    throw new Error("Updater artifact signature verification failed")
  }
  return comment.toString("utf8")
}

export function extractTrustedVersion(trustedComment) {
  const match = /(?:^|\t)version:([^\t]+)/.exec(trustedComment)
  return match ? match[1] : null
}

function verifyVersion(bytes, signature, key, version) {
  const comment = verifyArtifact(bytes, signature, key)
  if (extractTrustedVersion(comment) !== version) {
    throw new Error(`Updater signature does not record version:${version}`)
  }
}

/**
 * Signs `bytes` using minisign prehashed Ed25519 (`ED` over BLAKE2b-512) with
 * `version:<version>` bound in the trusted comment, then immediately verifies the result
 * against `publicKey` (when provided) and the derived public key.
 */
export function signArtifact({ bytes, fileName, version, privateKey, password = "", publicKey, timestamp }) {
  assertVersion(version)
  const safeFile = basename(fileName).replace(/[\t\r\n]/g, "_")
  const parsed = parseMinisignSecretKey(privateKey, password)
  const prehash = createHash("blake2b512").update(bytes).digest()
  const dataSig = sign(null, prehash, parsed.privateKey)
  const ts = Number.isInteger(timestamp) ? timestamp : Math.floor(Date.now() / 1000)
  const trustedComment = `timestamp:${ts}\tfile:${safeFile}\tversion:${version}\tprehashed`
  const globalSig = sign(null, Buffer.concat([dataSig, Buffer.from(trustedComment, "utf8")]), parsed.privateKey)

  const packet = Buffer.concat([Buffer.from("ED"), parsed.keyId, dataSig])
  const sigText = [
    "untrusted comment: signature from codenomad rune updater",
    packet.toString("base64"),
    `trusted comment: ${trustedComment}`,
    globalSig.toString("base64"),
  ].join("\n") + "\n"
  const signature = Buffer.from(sigText, "utf8").toString("base64")

  const verificationKey = publicKey?.trim() ? publicKey.trim() : parsed.publicKeyEncoded
  const verifiedComment = verifyArtifact(bytes, signature, verificationKey)
  if (extractTrustedVersion(verifiedComment) !== version) {
    throw new Error("Self-check failed: signed version mismatch")
  }
  return { signature, trustedComment: verifiedComment, publicKey: parsed.publicKeyEncoded }
}

export function stageRuneUpdater({
  target,
  artifactPath,
  signaturePath,
  version,
  outputDir,
  publicKey,
  repository,
  tag,
}) {
  const platform = target === ANDROID_TARGET
    ? ANDROID_APK
    : Object.hasOwn(RUNE_TARGETS, target)
      ? RUNE_TARGETS[target]
      : Object.hasOwn(SERVER_TARGETS, target) && SERVER_TARGETS[target]
  if (!platform) throw new Error(`Unsupported Rune updater target: ${target}`)
  assertVersion(version)
  if (!REPO_RE.test(repository ?? "") || !tag) {
    throw new Error("Staging requires valid repository (owner/repo) and release tag")
  }
  const key = String(publicKey ?? "").trim()
  if (!key) throw new Error("Staging requires TAURI_UPDATER_PUBKEY")

  const bytes = readFileSync(artifactPath)
  const signature = readFileSync(signaturePath, "utf8").trim()
  verifyVersion(bytes, signature, key, version)

  mkdirSync(outputDir, { recursive: true })
  const asset = platform.assetName(version)
  copyFileSync(artifactPath, join(outputDir, asset))
  const digest = sha256(bytes)
  const url = releaseAssetUrl(repository, tag, asset)
  const fragment = {
    platform: target,
    version,
    signed: true,
    asset,
    sha256: digest,
    signature,
    publicKeyHash: sha256(key),
    url,
  }
  writeFileSync(join(outputDir, `${target}.json`), `${JSON.stringify(fragment, null, 2)}\n`)
  return fragment
}

// The nightly workflow on the default branch can build a newer rust checkout.
// Its merge protocol is limited to alpha releases.
function mergeLegacyAlpha({ fragmentsDir, assets, repository, tag }) {
  const fragments = readdirSync(fragmentsDir)
    .filter((file) => file.endsWith(".json"))
    .sort()
    .map((file) => JSON.parse(readFileSync(join(fragmentsDir, file), "utf8")))
  const version = fragments[0]?.version
  const keyHash = fragments[0]?.publicKeyHash
  assertVersion(version)
  if (!REPO_RE.test(repository ?? "") ||
      tag !== `v${version}` || !/-alpha-/.test(version) || !/^[0-9a-f]{64}$/.test(keyHash ?? "")) {
    throw new Error("Legacy merge requires signed alpha fragments for the selected release")
  }
  const platforms = {}
  for (const entry of fragments) {
    const target = entry.platform
    if (!Object.hasOwn(RUNE_TARGETS, target) || Object.hasOwn(platforms, target) ||
        entry.version !== version || entry.publicKeyHash !== keyHash || entry.signed !== true) {
      throw new Error(`Invalid or duplicate legacy alpha fragment for ${target}`)
    }
    const name = RUNE_TARGETS[target].assetName(version)
    const url = releaseAssetUrl(repository, tag, name)
    if (entry.asset !== name || entry.url !== url || !entry.signature ||
        !assets.some((asset) => asset.name === name && asset.digest === `sha256:${entry.sha256}`)) {
      throw new Error(`Release asset missing or digest mismatch for ${target} (${name})`)
    }
    platforms[target] = { url, signature: entry.signature, sha256: entry.sha256 }
  }
  return { version, platforms }
}

function releaseAssetUrl(repository, tag, name) {
  return `https://github.com/${repository}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(name)}`
}

export function mergeRuneUpdater({ fragmentsDir, payloadsDir, assets, repository, tag, version, publicKey }) {
  assertVersion(version)
  if (!REPO_RE.test(repository ?? "") ||
      ![`v${version}`, `rune-v${version}`].includes(tag)) {
    throw new Error("Merging requires valid repository (owner/repo), release version and matching tag")
  }
  const key = String(publicKey ?? "").trim()
  if (!key) throw new Error("Merging requires TAURI_UPDATER_PUBKEY")
  const keyHash = sha256(key)

  const assetList = Array.isArray(assets) ? assets : Array.isArray(assets?.assets) ? assets.assets : null
  if (!assetList) throw new Error("Assets JSON must be an array or a GitHub release object containing assets[]")

  const targetsByName = { ...RUNE_TARGETS }
  if (assetList.some((asset) => asset?.name === ANDROID_APK.assetName(version))) {
    targetsByName[ANDROID_TARGET] = ANDROID_APK
  }
  for (const [target, spec] of Object.entries(SERVER_TARGETS)) {
    if (assetList.some((asset) => asset?.name === spec.assetName(version))) {
      targetsByName[target] = spec
    }
  }
  const targets = Object.keys(targetsByName).sort()
  const expectedFragments = targets.map((target) => `${target}.json`)
  const fragments = readdirSync(fragmentsDir).filter((file) => file.endsWith(".json")).sort()
  if (fragments.length !== expectedFragments.length || !fragments.every((file, i) => file === expectedFragments[i])) {
    throw new Error(`Expected exactly one Rune updater fragment for each target: ${targets.join(", ")}`)
  }

  const platforms = {}
  for (const target of targets) {
    const fragmentPath = join(fragmentsDir, `${target}.json`)
    const fragment = readFileSync(fragmentPath)
    verifyVersion(fragment, readFileSync(`${fragmentPath}.sig`, "utf8"), key, version)
    const entry = JSON.parse(fragment)
    const expectedName = targetsByName[target].assetName(version)
    const expectedUrl = releaseAssetUrl(repository, tag, expectedName)
    if (entry.platform !== target || entry.version !== version || entry.signed !== true ||
        entry.publicKeyHash !== keyHash || entry.asset !== expectedName || entry.url !== expectedUrl) {
      throw new Error(`Invalid Rune updater fragment identity for ${target}`)
    }
    const uploaded = assetList.filter((asset) => asset?.name === expectedName)
    const bytes = readFileSync(join(payloadsDir, expectedName))
    const digest = sha256(bytes)
    if (uploaded.length !== 1 || uploaded[0].state !== "uploaded" ||
        uploaded[0].digest !== `sha256:${digest}` || entry.sha256 !== digest) {
      throw new Error(`Release asset missing or digest mismatch for ${target} (${expectedName})`)
    }
    verifyVersion(bytes, entry.signature, key, version)
    platforms[target] = { url: expectedUrl, signature: entry.signature, sha256: digest }
  }
  return { version, platforms }
}

function runCli(argv) {
  const [command, ...rest] = argv
  if (command === "sign" || command === "verify") {
    const { values, positionals } = parseArgs({
      args: rest,
      allowPositionals: true,
      options: {
        version: { type: "string" },
        out: { type: "string" },
      },
    })
    const artifactPath = positionals[0]
    if (!artifactPath || !values.version) {
      throw new Error(`Usage: updater-artifacts.mjs ${command} <artifactPath> --version <VERSION> [--out <sigPath>]`)
    }
    assertVersion(values.version)
    const publicKey = process.env.TAURI_UPDATER_PUBKEY?.trim()
    if (!publicKey) throw new Error("TAURI_UPDATER_PUBKEY is required")
    const bytes = readFileSync(artifactPath)
    const outPath = values.out ?? `${artifactPath}.sig`
    if (command === "verify") {
      verifyVersion(bytes, readFileSync(outPath, "utf8"), publicKey, values.version)
      console.log(`Verified ${basename(artifactPath)}`)
      return
    }
    const { signature } = signArtifact({
      bytes,
      fileName: basename(artifactPath),
      version: values.version,
      privateKey: process.env.TAURI_SIGNING_PRIVATE_KEY,
      password: process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? "",
      publicKey,
    })
    writeFileSync(outPath, `${signature}\n`)
    console.log(`Signed and verified ${basename(artifactPath)} -> ${outPath}`)
    return
  }

  if (command === "stage") {
    const { values, positionals } = parseArgs({
      args: rest,
      allowPositionals: true,
      options: {
        artifact: { type: "string" },
        signature: { type: "string" },
        version: { type: "string" },
        output: { type: "string" },
        repository: { type: "string" },
        tag: { type: "string" },
      },
    })
    const target = positionals[0]
    assertVersion(values.version)
    const fragment = stageRuneUpdater({
      target,
      artifactPath: values.artifact,
      signaturePath: values.signature,
      version: values.version,
      outputDir: values.output,
      publicKey: process.env.TAURI_UPDATER_PUBKEY,
      repository: values.repository ?? process.env.GITHUB_REPOSITORY,
      tag: values.tag ?? process.env.TAG,
    })
    console.log(`${fragment.platform}: verified and staged ${fragment.asset} (sha256:${fragment.sha256})`)
    return
  }

  if (command === "merge" || command === "merge-signed") {
    const { values } = parseArgs({
      args: rest,
      options: {
        "fragments-dir": { type: "string" },
        "payloads-dir": { type: "string" },
        "assets-json": { type: "string" },
        version: { type: "string" },
        repository: { type: "string" },
        tag: { type: "string" },
        output: { type: "string" },
      },
    })
    const fragmentsDir = values["fragments-dir"]
    const payloadsDir = values["payloads-dir"]
    const assetsPath = values["assets-json"]
    const output = values.output
    if (!fragmentsDir || !assetsPath || !output ||
        (command === "merge-signed" && (!payloadsDir || !values.version))) {
      throw new Error(
        `Usage: updater-artifacts.mjs ${command} --fragments-dir <dir> --assets-json <path> --output <path>` +
        (command === "merge-signed" ? " --payloads-dir <dir> --version <VERSION>" : ""),
      )
    }
    if (command === "merge-signed") assertVersion(values.version)
    const assets = JSON.parse(readFileSync(assetsPath, "utf8"))
    const options = {
      fragmentsDir,
      payloadsDir,
      assets: Array.isArray(assets) ? assets : assets.assets,
      version: values.version,
      repository: values.repository ?? process.env.GITHUB_REPOSITORY,
      tag: values.tag ?? process.env.TAG,
      publicKey: process.env.TAURI_UPDATER_PUBKEY,
    }
    const manifest = command === "merge-signed" ? mergeRuneUpdater(options) : mergeLegacyAlpha(options)
    writeFileSync(output, `${JSON.stringify(manifest, null, 2)}\n`)
    console.log(`Merged ${Object.keys(manifest.platforms).length} Rune target(s) into ${output}`)
    return
  }

  throw new Error(`Unknown updater-artifacts command: ${command ?? "(none)"}`)
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  runCli(process.argv.slice(2))
}
