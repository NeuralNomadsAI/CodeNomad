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
/** Indentation grows with depth (quadratically for nested arrays): deeper results keep the raw rendering. */
const EXECUTE_OUTPUT_FORMAT_DEPTH = 64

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
    else if (char === "]" || char === "}") depth -= 1
  }
  return false
}

/**
 * Native Code Mode sends an object or array result as compact JSON, optionally followed by
 * blank-line separated `Warnings:` and `Logs:` blocks. Render that result indented; anything
 * else (strings, errors, unparsable or oversized output) returns null for the shared rendering.
 */
export function executeOutputForRender(output: unknown): { text: string; language?: string } | null {
  if (typeof output !== "string" || output.length > EXECUTE_OUTPUT_FORMAT_LIMIT) return null
  const sections = output.search(/\n\n(?:Warnings|Logs):\n/)
  const head = sections < 0 ? output : output.slice(0, sections)
  if (!/^\s*[[{]/.test(head) || exceedsJsonDepth(head, EXECUTE_OUTPUT_FORMAT_DEPTH)) return null
  let text: string
  try {
    const value: unknown = JSON.parse(head)
    if (value === null || typeof value !== "object") return null
    text = JSON.stringify(value, null, 2)
  } catch { return null }
  if (text.length > EXECUTE_OUTPUT_FORMAT_LIMIT * 4) return null
  return sections < 0 ? { text, language: "json" } : { text: text + output.slice(sections) }
}

export function executeSummary(calls: readonly ExecuteCall[]): string {
  const counts = new Map<string, number>()
  for (const call of calls) counts.set(call.tool, (counts.get(call.tool) ?? 0) + 1)
  return [...counts].slice(0, 4).map(([tool, count]) => count > 1 ? `${tool} ×${count}` : tool).join(", ")
    + (counts.size > 4 ? ` +${counts.size - 4}` : "")
}
