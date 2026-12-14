import { storageDirectory } from "./storage-path"
import { activeAssistantSQL, ordinaryTextSQL } from "./outline-layout"
import type { HistoryHit } from "./history-contract"
import type { HistoryScope } from "./history-store"

export const MAX_MESSAGE_BYTES = 16 * 1024 * 1024
export const HISTORY_SLICE_MS = 40

export function historyScopeSQL(scope: HistoryScope) {
  const directory = storageDirectory(scope.directory)
  const prefix = directory.endsWith("/") ? directory : `${directory}/`
  return {
    where: (scope.sessionID ? "s.directory = ?" : "(s.directory = ? OR substr(s.directory,1,length(?)) = ?)") + " AND s.workspace_id IS ?"
      + (scope.sessionID ? " AND s.id = ? AND s.project_id = ?" : " AND s.project_id IN (?, 'global')"),
    params: [directory, ...(!scope.sessionID ? [prefix, prefix] : []), scope.workspaceID ?? null,
      ...(scope.sessionID ? [scope.sessionID, scope.projectID!] : [scope.projectID ?? "global"])],
  }
}

// Retain original part positions while materializing only readable fields.
// Parse `m.data` once into JSONB so large tool payloads are not re-parsed for
// each guard and extraction. A scalar subquery's JSON subtype is not guaranteed
// to survive (SQLite 3.54 drops it), so json() re-marks the array before
// json_object embeds it.
export const textProjection = `CASE WHEN json_valid(m.data) THEN (
  SELECT CASE WHEN json_type(b) = 'object' THEN
    CASE WHEN json_type(b, '$.content') = 'array' THEN json_object('content', json((
      SELECT json_group_array(CASE WHEN p.type = 'object' THEN
        CASE WHEN json_extract(p.value, '$.type') = 'text' AND json_type(p.value, '$.text') = 'text'
          AND (m.type <> 'assistant' OR ${activeAssistantSQL("b")} OR ${ordinaryTextSQL("p.value")})
          THEN json_object('type', 'text', 'text', json_extract(p.value, '$.text')) END END)
      FROM json_each(b, '$.content') p
    ))) WHEN m.type != 'assistant' THEN json_object(
      'text', CASE WHEN json_type(b, '$.text') = 'text' THEN json_extract(b, '$.text') END,
      'summary', CASE WHEN json_type(b, '$.summary') = 'text' THEN json_extract(b, '$.summary') END,
      'description', CASE WHEN m.type = 'system' AND json_type(b, '$.description') = 'text' THEN json_extract(b, '$.description') END,
      'error', CASE WHEN m.type = 'compaction' AND json_type(b, '$.error.message') = 'text'
        THEN json_object('message', json_extract(b, '$.error.message')) END,
      'command', CASE WHEN json_type(b, '$.command') = 'text' THEN json_extract(b, '$.command') END,
      'output', json_object('output', CASE WHEN json_type(b, '$.output.output') = 'text' THEN json_extract(b, '$.output.output') END)
    ) END END
  FROM (SELECT jsonb(m.data) AS b)
) END`

/** Slice up to `maxLength` UTF-16 code units without splitting a surrogate pair. */
export function sliceUtf16Safe(text: string, start: number, maxLength: number): string {
  let from = Math.max(0, Math.min(start, text.length))
  if (from > 0 && from < text.length) {
    const code = text.charCodeAt(from)
    if (code >= 0xdc00 && code <= 0xdfff) {
      const prev = text.charCodeAt(from - 1)
      if (prev >= 0xd800 && prev <= 0xdbff) from++
    }
  }
  let end = Math.min(text.length, from + maxLength)
  if (end > from && end < text.length) {
    const last = text.charCodeAt(end - 1)
    if (last >= 0xd800 && last <= 0xdbff) {
      const next = text.charCodeAt(end)
      if (next >= 0xdc00 && next <= 0xdfff) end--
    }
  }
  return text.slice(from, end)
}

export function historyContent(data: any, role: unknown): any[] {
  if (!data || typeof data !== "object") throw new Error("Unsupported history content")
  if (role === "assistant" && !Array.isArray(data.content)) throw new Error("Unsupported assistant content")
  // Match textProjection on full reads. Null slots preserve the native indices used for jumps.
  if (role === "assistant" && data.time?.completed != null) {
    return data.content.map((part: any) => part?.type === "text" && (part.synthetic || part.ignored) ? null : part)
  }
  return Array.isArray(data.content) ? data.content : [data.text, data.summary, data.command, data.output?.output,
    role === "system" && data.description, role === "compaction" && data.error?.message]
    .filter((text): text is string => typeof text === "string").map(text => ({ type: "text", text }))
}

function diffTexts(metadata: unknown): string[] {
  if (!metadata || typeof metadata !== "object") return []
  const { diff, files } = metadata as { diff?: unknown; files?: unknown }
  return [diff, ...(Array.isArray(files) ? files.map((file: { patch?: unknown } | null) => file?.patch) : [])]
    .filter((text): text is string => typeof text === "string")
}

export function* historyTexts(content: any[], includeTechnical: boolean): Generator<Pick<HistoryHit, "partIndex" | "kind"> & { text: string }> {
  for (let partIndex = 0; partIndex < content.length; partIndex++) {
    const part = content[partIndex]
    if (!part || typeof part !== "object") continue
    const kind = part.type
    if (kind !== "text" && (!includeTechnical || (kind !== "tool" && kind !== "reasoning"))) continue
    const texts = kind === "tool"
      ? [part.tool, part.name, JSON.stringify(part.input ?? part.state?.input), part.state?.error?.message ?? part.state?.error, ...(Array.isArray(part.state?.content)
        ? part.state.content.filter((p: any) => p?.type === "text").map((p: any) => p.text) : []), ...diffTexts(part.state?.metadata)]
      : [part.text]
    for (const text of texts) if (typeof text === "string") yield { partIndex, kind, text }
  }
}
