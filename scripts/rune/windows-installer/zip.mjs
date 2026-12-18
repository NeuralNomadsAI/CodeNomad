// Deterministic ZIP archive encoding and verification for installer payloads.
import { readFileSync } from "node:fs"
import path from "node:path"
import { crc32, deflateRawSync, inflateRawSync } from "node:zlib"
import { collectFilesSorted } from "./staging.mjs"

const DOS_TIME_EPOCH = 0x0000 // 00:00:00
const DOS_DATE_EPOCH = 0x0021 // 1980-01-01
const ZIP_UTF8_FLAG = 0x0800

function validateZipEntryName(name) {
  if (!name || name.startsWith("/") || name.includes("\\") || name.includes("\0")) {
    throw new Error(`Invalid ZIP entry path: ${name}`)
  }
  const parts = name.split("/")
  if (parts.some((p) => p === "" || p === "." || p === "..")) {
    throw new Error(`Invalid ZIP entry path segment: ${name}`)
  }
}

export function encodeDosDateTime(epochSeconds) {
  if (epochSeconds === undefined || epochSeconds === null || epochSeconds === "") {
    return { dosTime: DOS_TIME_EPOCH, dosDate: DOS_DATE_EPOCH }
  }
  const raw = String(epochSeconds)
  if (!/^\d+$/.test(raw)) {
    throw new Error(`Invalid sourceDateEpoch (expected decimal Unix seconds >= 1980-01-01): ${epochSeconds}`)
  }
  const secs = Number(raw)
  if (!Number.isSafeInteger(secs) || secs < 315532800) {
    throw new Error(`Invalid sourceDateEpoch (expected decimal Unix seconds >= 1980-01-01): ${epochSeconds}`)
  }
  const d = new Date(secs * 1000)
  const year = d.getUTCFullYear()
  if (!(year >= 1980 && year <= 2107)) {
    throw new Error(`sourceDateEpoch year out of DOS range (1980..2107): ${epochSeconds}`)
  }
  const dosDate = ((year - 1980) << 9) | ((d.getUTCMonth() + 1) << 5) | d.getUTCDate()
  const dosTime = (d.getUTCHours() << 11) | (d.getUTCMinutes() << 5) | Math.floor(d.getUTCSeconds() / 2)
  return { dosTime, dosDate }
}

export async function createDeterministicZip(stageDir, { sourceDateEpoch } = {}) {
  return encodePayloadZip(stageDir, await collectFilesSorted(stageDir), sourceDateEpoch)
}

/**
 * Builds a deterministic, streaming-safe ZIP buffer (exact sizes + CRC32 in every local header,
 * UTC DOS timestamp from sourceDateEpoch or 1980-01-01, sorted POSIX paths) compatible with
 * Windows `tar.exe -xf -`.
 */
export function encodePayloadZip(stageDir, files, sourceDateEpoch) {
  if (files.length === 0) throw new Error("Cannot create payload.zip from an empty staging directory")
  if (files.length >= 0xffff) throw new Error("ZIP64 entry count not supported")
  const { dosTime, dosDate } = encodeDosDateTime(sourceDateEpoch)

  const localChunks = []
  const centralChunks = []
  const seenLower = new Set()
  let offset = 0

  for (const rel of files.toSorted()) {
    validateZipEntryName(rel)
    const lower = rel.toLowerCase()
    if (seenLower.has(lower)) throw new Error(`Case-colliding ZIP entry path: ${rel}`)
    seenLower.add(lower)
    const nameBuf = Buffer.from(rel, "utf8")
    const raw = readFileSync(path.join(stageDir, rel))
    if (raw.length > 0xffffffff) throw new Error(`File exceeds 4 GiB ZIP limit: ${rel}`)
    const checksum = crc32(raw) >>> 0
    const deflated = deflateRawSync(raw, { level: 9 })
    const useDeflate = deflated.length < raw.length
    const method = useDeflate ? 8 : 0
    const body = useDeflate ? deflated : raw

    const local = Buffer.alloc(30)
    local.writeUInt32LE(0x04034b50, 0)
    local.writeUInt16LE(20, 4) // version needed: 2.0
    local.writeUInt16LE(ZIP_UTF8_FLAG, 6)
    local.writeUInt16LE(method, 8)
    local.writeUInt16LE(dosTime, 10)
    local.writeUInt16LE(dosDate, 12)
    local.writeUInt32LE(checksum, 14)
    local.writeUInt32LE(body.length, 18)
    local.writeUInt32LE(raw.length, 22)
    local.writeUInt16LE(nameBuf.length, 26)
    local.writeUInt16LE(0, 28)

    const central = Buffer.alloc(46)
    central.writeUInt32LE(0x02014b50, 0)
    central.writeUInt16LE(20, 4) // version made by: MS-DOS / 2.0
    central.writeUInt16LE(20, 6) // version needed: 2.0
    central.writeUInt16LE(ZIP_UTF8_FLAG, 8)
    central.writeUInt16LE(method, 10)
    central.writeUInt16LE(dosTime, 12)
    central.writeUInt16LE(dosDate, 14)
    central.writeUInt32LE(checksum, 16)
    central.writeUInt32LE(body.length, 20)
    central.writeUInt32LE(raw.length, 24)
    central.writeUInt16LE(nameBuf.length, 28)
    central.writeUInt16LE(0, 30)
    central.writeUInt16LE(0, 32)
    central.writeUInt16LE(0, 34)
    central.writeUInt16LE(0, 36)
    central.writeUInt32LE(0x20, 38) // archive attribute
    central.writeUInt32LE(offset, 42)

    localChunks.push(local, nameBuf, body)
    centralChunks.push(central, nameBuf)
    offset += local.length + nameBuf.length + body.length
    if (offset > 0xffffffff) throw new Error("Archive exceeds 4 GiB ZIP limit")
  }

  const centralDir = Buffer.concat(centralChunks)
  const eocd = Buffer.alloc(22)
  eocd.writeUInt32LE(0x06054b50, 0)
  eocd.writeUInt16LE(0, 4)
  eocd.writeUInt16LE(0, 6)
  eocd.writeUInt16LE(files.length, 8)
  eocd.writeUInt16LE(files.length, 10)
  eocd.writeUInt32LE(centralDir.length, 12)
  eocd.writeUInt32LE(offset, 16)
  eocd.writeUInt16LE(0, 20)

  return Buffer.concat([...localChunks, centralDir, eocd])
}

/**
 * Reads and verifies all entries from a ZIP buffer (used for self-checks and unit tests).
 */
export function listZipEntries(zipBuffer) {
  let eocdOffset = -1
  const minOffset = Math.max(0, zipBuffer.length - 65557)
  for (let i = zipBuffer.length - 22; i >= minOffset; i--) {
    if (zipBuffer.readUInt32LE(i) === 0x06054b50) {
      eocdOffset = i
      break
    }
  }
  if (eocdOffset < 0) throw new Error("Invalid ZIP archive: missing EOCD record")
  const entryCount = zipBuffer.readUInt16LE(eocdOffset + 10)
  const cdOffset = zipBuffer.readUInt32LE(eocdOffset + 16)
  const entries = []
  let pos = cdOffset
  for (let i = 0; i < entryCount; i++) {
    if (pos + 46 > eocdOffset || zipBuffer.readUInt32LE(pos) !== 0x02014b50) {
      throw new Error("Invalid ZIP central directory header")
    }
    const method = zipBuffer.readUInt16LE(pos + 10)
    const expectedCrc = zipBuffer.readUInt32LE(pos + 16)
    const compressedSize = zipBuffer.readUInt32LE(pos + 20)
    const uncompressedSize = zipBuffer.readUInt32LE(pos + 24)
    const nameLen = zipBuffer.readUInt16LE(pos + 28)
    const extraLen = zipBuffer.readUInt16LE(pos + 30)
    const commentLen = zipBuffer.readUInt16LE(pos + 32)
    const localOffset = zipBuffer.readUInt32LE(pos + 42)
    const name = zipBuffer.subarray(pos + 46, pos + 46 + nameLen).toString("utf8")
    pos += 46 + nameLen + extraLen + commentLen

    if (zipBuffer.readUInt32LE(localOffset) !== 0x04034b50) {
      throw new Error(`Invalid ZIP local header for ${name}`)
    }
    const localNameLen = zipBuffer.readUInt16LE(localOffset + 26)
    const localExtraLen = zipBuffer.readUInt16LE(localOffset + 28)
    const dataStart = localOffset + 30 + localNameLen + localExtraLen
    const compressed = zipBuffer.subarray(dataStart, dataStart + compressedSize)
    const data = method === 0 ? Buffer.from(compressed) : method === 8 ? inflateRawSync(compressed) : null
    if (!data) throw new Error(`Unsupported ZIP compression method ${method} for ${name}`)
    if (data.length !== uncompressedSize || (crc32(data) >>> 0) !== expectedCrc) {
      throw new Error(`ZIP integrity check failed for ${name}`)
    }
    entries.push({ name, method, crc32: expectedCrc, compressedSize, uncompressedSize, data })
  }
  return entries
}
