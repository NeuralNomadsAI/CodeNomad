import type { ToolState } from "../../../types/tool-state"
import { isRenderableDiffText } from "../../../lib/diff-utils"
import { readToolStatePayload, TOOL_OUTPUT_RENDER_CHARACTER_LIMIT } from "../utils"

export interface ExecuteCall {
  tool: string
  status: "running" | "completed" | "error"
  input?: Record<string, unknown>
}

export type ExecuteFileStatus = "added" | "deleted" | "modified" | "renamed"

export interface ExecuteFileDiff {
  file: string
  status: ExecuteFileStatus
  additions?: number
  deletions?: number
  patch?: string
}

export const EXECUTE_FILES_LIMIT = 50
const EXECUTE_FILES_SCAN_LIMIT = 1_000

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
}

function isExecuteFileStatus(value: unknown): value is ExecuteFileStatus {
  return value === "added" || value === "deleted" || value === "modified" || value === "renamed"
}

function nonNegativeFinite(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : undefined
}

// Read historical and live metadata defensively. Do not infer success for an
// unknown status or unpack output.files (native images use the shared surface).
export function executeData(state: ToolState | undefined) {
  const { input, metadata } = readToolStatePayload(state)
  const calls: ExecuteCall[] = []
  if (Array.isArray(metadata.toolCalls)) {
    for (const value of metadata.toolCalls) {
      if (!record(value) || typeof value.tool !== "string"
        || !["running", "completed", "error"].includes(String(value.status))) continue
      calls.push({ tool: value.tool, status: value.status as ExecuteCall["status"],
        ...(record(value.input) ? { input: value.input } : {}) })
    }
  }
  const files: ExecuteFileDiff[] = []
  let omittedFiles = 0
  if (Array.isArray(metadata.files)) {
    let scanned = 0
    for (const value of metadata.files) {
      if (scanned >= EXECUTE_FILES_SCAN_LIMIT) {
        if (files.length > 0) omittedFiles += metadata.files.length - scanned
        break
      }
      scanned += 1
      if (!record(value) || typeof value.file !== "string" || !value.file.trim()
        || !isExecuteFileStatus(value.status)) continue
      if (files.length >= EXECUTE_FILES_LIMIT) {
        omittedFiles += 1
        continue
      }
      const additions = nonNegativeFinite(value.additions)
      const deletions = nonNegativeFinite(value.deletions)
      const patch = typeof value.patch === "string" && value.patch.trim().length > 0 ? value.patch : undefined
      files.push({
        file: value.file,
        status: value.status,
        ...(additions !== undefined ? { additions } : {}),
        ...(deletions !== undefined ? { deletions } : {}),
        ...(patch !== undefined ? { patch } : {}),
      })
    }
  }
  return { code: typeof input.code === "string" ? input.code : "", calls, files, omittedFiles,
    filesTruncated: omittedFiles > 0,
    failed: metadata.error === true, truncated: metadata.truncated === true,
    outputPath: typeof metadata.outputPath === "string" ? metadata.outputPath : undefined }
}

export function hasRenderableExecutePatch(patch?: string): patch is string {
  if (typeof patch !== "string" || patch.trim().length === 0) return false
  return patch.length > TOOL_OUTPUT_RENDER_CHARACTER_LIMIT
    ? /(^|\n)@@/.test(patch.slice(0, TOOL_OUTPUT_RENDER_CHARACTER_LIMIT))
    : isRenderableDiffText(patch)
}

/** Parsing bound: larger outputs keep the shared raw rendering. */
const EXECUTE_OUTPUT_FORMAT_LIMIT = 200_000
const EXECUTE_OUTPUT_OUTPUT_LIMIT = EXECUTE_OUTPUT_FORMAT_LIMIT * 4
/** Indentation grows with depth (quadratically for nested arrays): deeper results keep the raw rendering. */
const EXECUTE_OUTPUT_FORMAT_DEPTH = 64
const EXECUTE_OUTPUT_UNWRAP_DEPTH = 2
const INLINE_ARRAY_MAX_ITEMS = 6
const INLINE_ARRAY_MAX_LENGTH = 60

/** Bracket nesting outside strings, stopping as soon as it passes `limit`. */
function exceedsJsonDepth(text: string, limit: number): boolean {
  let depth = 0, inString = false
  for (let index = 0; index < text.length; index += 1) {
    const char = text[index]
    if (inString) {
      if (char === "\\") index += 1
      else if (char === "\"") inString = false
    } else if (char === "\"") inString = true
    else if (char === "[" || char === "{") { if (++depth > limit) return true }
    else if (char === "]" || char === "}") depth = Math.max(0, depth - 1)
  }
  return false
}

function parseJsonContainer(input: string, maxDepth: number): Record<string, unknown> | unknown[] | null {
  if (maxDepth <= 0) return null
  const trimmed = input.trimStart()
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) return null
  if (exceedsJsonDepth(trimmed, maxDepth)) return null
  try {
    const value: unknown = JSON.parse(input)
    return value !== null && typeof value === "object" ? (value as Record<string, unknown> | unknown[]) : null
  } catch {
    return null
  }
}

function needsReadable(value: unknown, remainingDepth: number, remainingUnwraps: number): boolean {
  if (typeof value === "string") {
    return /[\r\n]/.test(value)
      || (remainingUnwraps > 0 && remainingDepth > 0 && parseJsonContainer(value, remainingDepth) !== null)
  }
  if (Array.isArray(value)) {
    return remainingDepth > 0 && value.some(item => needsReadable(item, remainingDepth - 1, remainingUnwraps))
  }
  if (record(value)) {
    return remainingDepth > 0 && Object.values(value).some(item => needsReadable(item, remainingDepth - 1, remainingUnwraps))
  }
  return false
}

class BoundedWriter {
  private chunks: string[] = []
  private length = 0
  private started = false
  constructor(private readonly limit: number) {}

  push(text: string): boolean {
    if (this.length + text.length > this.limit) return false
    this.chunks.push(text)
    this.length += text.length
    return true
  }

  pushIndent(indent: number): boolean {
    const spaces = indent * 2
    if (this.length + spaces > this.limit) return false
    if (spaces > 0) {
      this.chunks.push(" ".repeat(spaces))
      this.length += spaces
    }
    return true
  }

  startLine(indent: number): boolean {
    if (this.started && !this.push("\n")) return false
    this.started = true
    return this.pushIndent(indent)
  }

  toString(): string {
    return this.chunks.join("")
  }
}

function needsInlineQuotes(text: string): boolean {
  if (text.length === 0 || /^\s|\s$/.test(text)) return true
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i)
    if ((code < 0x20 && code !== 0x09) || code === 0x7f) return true
  }
  return false
}

function normalizeNewlines(text: string): string {
  return text.replace(/\r\n?/g, "\n")
}

function writeKey(writer: BoundedWriter, key: string): boolean {
  if (needsInlineQuotes(key) || /[\r\n:]/.test(key)) return writer.push(JSON.stringify(key))
  return writer.push(key)
}

function writeInlineString(writer: BoundedWriter, text: string): boolean {
  return writer.push(needsInlineQuotes(text) ? JSON.stringify(text) : text)
}

function writeLiteralLines(writer: BoundedWriter, text: string, indent: number): boolean {
  const normalized = normalizeNewlines(text)
  const body = normalized.endsWith("\n") ? normalized.slice(0, -1) : normalized
  for (const line of body.split("\n")) {
    if (!writer.push("\n")) return false
    if (line.length > 0 && (!writer.pushIndent(indent) || !writer.push(line))) return false
  }
  return true
}

function formatInlineArray(items: readonly unknown[], remainingDepth: number, remainingUnwraps: number): string | null {
  if (items.length > INLINE_ARRAY_MAX_ITEMS) return null
  let out = "["
  for (let index = 0; index < items.length; index += 1) {
    if (index > 0) out += ", "
    const item = items[index]
    if (item === null) out += "null"
    else if (typeof item === "boolean" || typeof item === "number") out += String(item)
    else if (typeof item === "string") {
      if (/[\r\n,[\]]/.test(item)
        || (remainingUnwraps > 0 && remainingDepth > 0 && parseJsonContainer(item, remainingDepth) !== null)) {
        return null
      }
      out += needsInlineQuotes(item) ? JSON.stringify(item) : item
    } else return null
    if (out.length + 1 > INLINE_ARRAY_MAX_LENGTH) return null
  }
  return `${out}]`
}

function unwrapNested(value: unknown, childDepth: number, remainingUnwraps: number): { value: unknown; unwraps: number } {
  if (typeof value === "string" && remainingUnwraps > 0 && childDepth > 0) {
    const nested = parseJsonContainer(value, childDepth)
    if (nested !== null) return { value: nested, unwraps: remainingUnwraps - 1 }
  }
  return { value, unwraps: remainingUnwraps }
}

function writeObjectEntries(
  writer: BoundedWriter,
  obj: Record<string, unknown>,
  indent: number,
  firstPrefixed: boolean,
  remainingDepth: number,
  remainingUnwraps: number,
): boolean {
  const childDepth = Math.max(0, remainingDepth - 1)
  const entries = Object.entries(obj)
  for (let index = 0; index < entries.length; index += 1) {
    const [key, rawVal] = entries[index]
    if ((index > 0 || !firstPrefixed) && !writer.startLine(indent)) return false
    if (!writeKey(writer, key)) return false
    const { value, unwraps } = unwrapNested(rawVal, childDepth, remainingUnwraps)
    let ok = false
    if (value === null) ok = writer.push(": null")
    else if (typeof value === "boolean" || typeof value === "number") ok = writer.push(`: ${String(value)}`)
    else if (typeof value === "string") {
      ok = /[\r\n]/.test(value)
        ? writer.push(": |") && writeLiteralLines(writer, value, indent + 1)
        : writer.push(": ") && writeInlineString(writer, value)
    } else if (Array.isArray(value)) {
      if (value.length === 0) ok = writer.push(": []")
      else {
        const inline = formatInlineArray(value, childDepth, unwraps)
        ok = inline !== null
          ? writer.push(`: ${inline}`)
          : writer.push(":") && writeArrayItems(writer, value, indent + 1, childDepth, unwraps)
      }
    } else if (record(value)) {
      ok = Object.keys(value).length === 0
        ? writer.push(": {}")
        : writer.push(":") && writeObjectEntries(writer, value, indent + 1, false, childDepth, unwraps)
    }
    if (!ok) return false
  }
  return true
}

function writeArrayItems(
  writer: BoundedWriter,
  items: readonly unknown[],
  indent: number,
  remainingDepth: number,
  remainingUnwraps: number,
): boolean {
  const childDepth = Math.max(0, remainingDepth - 1)
  for (const rawItem of items) {
    const { value, unwraps } = unwrapNested(rawItem, childDepth, remainingUnwraps)
    if (!writer.startLine(indent)) return false
    let ok = false
    if (value === null) ok = writer.push("- null")
    else if (typeof value === "boolean" || typeof value === "number") ok = writer.push(`- ${String(value)}`)
    else if (typeof value === "string") {
      ok = /[\r\n]/.test(value)
        ? writer.push("- |") && writeLiteralLines(writer, value, indent + 1)
        : writer.push("- ") && writeInlineString(writer, value)
    } else if (Array.isArray(value)) {
      if (value.length === 0) ok = writer.push("- []")
      else {
        const inline = formatInlineArray(value, childDepth, unwraps)
        ok = inline !== null
          ? writer.push(`- ${inline}`)
          : writer.push("-") && writeArrayItems(writer, value, indent + 1, childDepth, unwraps)
      }
    } else if (record(value)) {
      ok = Object.keys(value).length === 0
        ? writer.push("- {}")
        : writer.push("- ") && writeObjectEntries(writer, value, indent + 1, true, childDepth, unwraps)
    }
    if (!ok) return false
  }
  return true
}

function formatContainer(
  value: Record<string, unknown> | unknown[],
  tail: string,
): { text: string; language?: string } | null {
  const budget = EXECUTE_OUTPUT_OUTPUT_LIMIT - tail.length
  if (budget < 0) return null
  if (!needsReadable(value, EXECUTE_OUTPUT_FORMAT_DEPTH, EXECUTE_OUTPUT_UNWRAP_DEPTH)) {
    const text = JSON.stringify(value, null, 2)
    if (text.length > budget) return null
    return tail.length === 0 ? { text, language: "json" } : { text: text + tail }
  }
  const writer = new BoundedWriter(budget)
  const ok = Array.isArray(value)
    ? writeArrayItems(writer, value, 0, EXECUTE_OUTPUT_FORMAT_DEPTH, EXECUTE_OUTPUT_UNWRAP_DEPTH)
    : writeObjectEntries(writer, value, 0, false, EXECUTE_OUTPUT_FORMAT_DEPTH, EXECUTE_OUTPUT_UNWRAP_DEPTH)
  if (!ok) return null
  return { text: writer.toString() + tail }
}

/**
 * Native Code Mode sends structured results as JSON (or JSON-stringified text), optionally
 * followed by blank-line separated `Warnings:` and `Logs:` blocks. Flat JSON stays indented
 * JSON; results with multi-line or nested JSON strings render as readable indented blocks.
 */
export function executeOutputForRender(output: unknown): { text: string; language?: string } | null {
  if (typeof output !== "string" || output.length > EXECUTE_OUTPUT_FORMAT_LIMIT) return null
  const sections = output.search(/\n\n(?:Warnings|Logs):\n/)
  const head = sections < 0 ? output : output.slice(0, sections)
  const tail = sections < 0 ? "" : output.slice(sections)
  const trimmed = head.trimStart()
  if (trimmed.startsWith("\"")) {
    let unwrapped: unknown
    try { unwrapped = JSON.parse(head) } catch { return null }
    if (typeof unwrapped !== "string") return null
    const nested = parseJsonContainer(unwrapped, EXECUTE_OUTPUT_FORMAT_DEPTH)
    if (nested !== null) return formatContainer(nested, tail)
    if (/[\r\n]/.test(unwrapped)) {
      const normalized = normalizeNewlines(unwrapped)
      if (normalized.length + tail.length > EXECUTE_OUTPUT_OUTPUT_LIMIT) return null
      return { text: normalized + tail }
    }
    return null
  }
  const value = parseJsonContainer(head, EXECUTE_OUTPUT_FORMAT_DEPTH)
  return value === null ? null : formatContainer(value, tail)
}

export function executeSummary(calls: readonly ExecuteCall[]): string {
  const counts = new Map<string, number>()
  for (const call of calls) counts.set(call.tool, (counts.get(call.tool) ?? 0) + 1)
  return [...counts].slice(0, 4).map(([tool, count]) => count > 1 ? `${tool} ×${count}` : tool).join(", ")
    + (counts.size > 4 ? ` +${counts.size - 4}` : "")
}
