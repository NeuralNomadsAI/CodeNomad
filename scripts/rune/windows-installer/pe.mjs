// Inspect PE32/PE32+ executables for imported DLLs, static CRT linkage and subsystem type.
import { readFile } from "node:fs/promises"
import path from "node:path"

const FORBIDDEN_CRT_IMPORT = /^(vcruntime140|msvcp140|ucrtbased|vccorlib140|concrt140|msvcr1[0-4]0)/i

function readCString(buf, offset, limit = 260) {
  if (offset < 0 || offset >= buf.length) return null
  let end = offset
  const max = Math.min(buf.length, offset + limit)
  while (end < max && buf[end] !== 0) end++
  if (end === offset || end >= buf.length || buf[end] !== 0) return null
  return buf.subarray(offset, end).toString("ascii")
}

/**
 * Parses imported DLL names from a PE32 or PE32+ image (standard + delay-load import tables).
 */
export function inspectPeImports(buf) {
  if (!Buffer.isBuffer(buf) || buf.length < 0x40 || buf.readUInt16LE(0) !== 0x5a4d) {
    throw new Error("Not a valid PE executable (missing MZ header)")
  }
  const peOffset = buf.readUInt32LE(0x3c)
  if (peOffset + 24 > buf.length || buf.readUInt32LE(peOffset) !== 0x00004550) {
    throw new Error("Not a valid PE executable (missing PE signature)")
  }
  const numberOfSections = buf.readUInt16LE(peOffset + 6)
  const sizeOfOptionalHeader = buf.readUInt16LE(peOffset + 20)
  const optOffset = peOffset + 24
  if (sizeOfOptionalHeader < 96 || optOffset + sizeOfOptionalHeader > buf.length) {
    throw new Error("Invalid PE optional header")
  }
  const magic = buf.readUInt16LE(optOffset)
  let numRvaOffset
  let dataDirOffset
  if (magic === 0x10b) {
    numRvaOffset = optOffset + 92
    dataDirOffset = optOffset + 96
  } else if (magic === 0x20b) {
    numRvaOffset = optOffset + 108
    dataDirOffset = optOffset + 112
  } else {
    throw new Error(`Unsupported PE optional header magic: 0x${magic.toString(16)}`)
  }
  if (numRvaOffset + 4 > optOffset + sizeOfOptionalHeader) {
    throw new Error("Truncated PE data directory count")
  }
  const numberOfRvaAndSizes = buf.readUInt32LE(numRvaOffset)
  const sectionsStart = optOffset + sizeOfOptionalHeader
  if (sectionsStart + numberOfSections * 40 > buf.length) {
    throw new Error("Truncated PE section table")
  }
  const sections = []
  for (let i = 0; i < numberOfSections; i++) {
    const s = sectionsStart + i * 40
    sections.push({
      virtualSize: buf.readUInt32LE(s + 8),
      virtualAddress: buf.readUInt32LE(s + 12),
      rawSize: buf.readUInt32LE(s + 16),
      rawPtr: buf.readUInt32LE(s + 20),
    })
  }
  const rvaToOffset = (rva) => {
    for (const sec of sections) {
      const span = Math.max(sec.virtualSize, sec.rawSize)
      if (rva >= sec.virtualAddress && rva < sec.virtualAddress + span) {
        const delta = rva - sec.virtualAddress
        if (delta < sec.rawSize && sec.rawPtr + delta < buf.length) return sec.rawPtr + delta
      }
    }
    return -1
  }
  const imports = new Set()
  const readDir = (index) => {
    const pos = dataDirOffset + index * 8
    if (index >= numberOfRvaAndSizes || pos + 8 > optOffset + sizeOfOptionalHeader) return null
    const rva = buf.readUInt32LE(pos)
    const size = buf.readUInt32LE(pos + 4)
    return rva !== 0 && size !== 0 ? { rva, size } : null
  }
  const importDir = readDir(1)
  if (importDir) {
    const base = rvaToOffset(importDir.rva)
    if (base < 0) throw new Error("PE import directory RVA is unmapped")
    for (let i = 0; i < 4096; i++) {
      const desc = base + i * 20
      if (desc + 20 > buf.length) break
      const origThunk = buf.readUInt32LE(desc)
      const nameRva = buf.readUInt32LE(desc + 12)
      const firstThunk = buf.readUInt32LE(desc + 16)
      if (origThunk === 0 && nameRva === 0 && firstThunk === 0) break
      if (nameRva === 0) continue
      const nameOff = rvaToOffset(nameRva)
      const name = readCString(buf, nameOff)
      if (!name) throw new Error(`Unreadable PE import DLL name at RVA 0x${nameRva.toString(16)}`)
      imports.add(name)
    }
  }
  const delayDir = readDir(13)
  if (delayDir) {
    const base = rvaToOffset(delayDir.rva)
    if (base < 0) throw new Error("PE delay-load import directory RVA is unmapped")
    for (let i = 0; i < 4096; i++) {
      const desc = base + i * 32
      if (desc + 32 > buf.length) throw new Error("Truncated PE delay-load import directory")
      const attrs = buf.readUInt32LE(desc)
      const nameRva = buf.readUInt32LE(desc + 4)
      const iatRva = buf.readUInt32LE(desc + 12)
      if (attrs === 0 && nameRva === 0 && iatRva === 0) break
      if (nameRva === 0) continue
      if ((attrs & 1) === 0) {
        throw new Error("Unsupported legacy VA-based PE delay-load import descriptor")
      }
      const name = readCString(buf, rvaToOffset(nameRva))
      if (!name) {
        throw new Error(`Unreadable PE delay-load import DLL name at RVA 0x${nameRva.toString(16)}`)
      }
      imports.add(name)
    }
  }
  return [...imports].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))
}

/**
 * The application must be a window program (PE subsystem 2): as a console program (3), Windows
 * opens a terminal beside it every time it starts from its shortcut.
 */
export async function assertWindowSubsystemPe(filePath, label = path.basename(filePath)) {
  const buf = await readFile(filePath)
  inspectPeImports(buf) // validates the headers read below
  const subsystem = buf.readUInt16LE(buf.readUInt32LE(0x3c) + 24 + 68)
  if (subsystem !== 2) {
    throw new Error(`${label} is not a window program (PE subsystem ${subsystem}); build it without test-support`)
  }
}

export async function assertStaticCrtPe(filePath, label = path.basename(filePath)) {
  const buf = await readFile(filePath)
  const imports = inspectPeImports(buf)
  const forbidden = imports.filter((dll) => FORBIDDEN_CRT_IMPORT.test(dll))
  if (forbidden.length > 0) {
    throw new Error(
      `${label} links dynamic/debug MSVC CRT (${forbidden.join(", ")}); rebuild with +crt-static`,
    )
  }
  return imports
}
