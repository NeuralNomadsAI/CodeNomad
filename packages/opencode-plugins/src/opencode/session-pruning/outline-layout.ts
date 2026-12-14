import { MESSAGE_DISPLAY_HEAD, MESSAGE_DISPLAY_LIMIT, MESSAGE_DISPLAY_TAIL, type OutlineEntry } from "./navigation-contract"

// Rust str::trim uses Unicode White_Space, including U+0085 but not U+FEFF.
const spaces = "char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)"
export const nonBlankTextSQL = (column: string, usage = false) =>
  `(json_type(${column},'$.text')='text' AND trim(json_extract(${column},'$.text'),${spaces}${usage ? "||char(65279)" : ""})<>'')`

export const ordinaryTextSQL = (column: string) =>
  `(coalesce(json_extract(${column},'$.synthetic'),0)=0 AND coalesce(json_extract(${column},'$.ignored'),0)=0)`

// Streaming deltas address all native fragments until the assistant settles.
export const activeAssistantSQL = (column: string) => `json_extract(${column},'$.time.completed') IS NULL`

// Only markers advance a run. Filters can hide one after it consumes its ordinal.
export function markerRuns() {
  const counts = { T: 0, R: 0, X: 0 }
  let previous = ""
  return (kind: string) => {
    if (kind !== "T" && kind !== "R" && kind !== "X") return
    const starts = kind === "X" || kind !== previous
    if (starts) counts[kind]++
    previous = kind
    return { starts, ordinal: counts[kind] - 1 }
  }
}

export function boundedToolName(value: unknown): string {
  if (typeof value !== "string") return ""
  const truncated = value.slice(0, 256)
  return /[\uD800-\uDBFF]$/.test(truncated) ? truncated.slice(0, -1) : truncated
}

/**
 * The markers of the parts a step's transcript displays (`MESSAGE_DISPLAY_*`):
 * one per native text or thinking run and per tool, a run being split only by
 * the omitted parts. Lowercase kinds are blanks: they occupy a display slot
 * but do not interrupt a run.
 */
export function displayLayout(kinds: string, names?: Record<number, string | null>):
  Pick<OutlineEntry, "layout" | "omitted" | "toolNames"> {
  const omitting = kinds.length > MESSAGE_DISPLAY_LIMIT, tailStart = kinds.length - MESSAGE_DISPLAY_TAIL
  const omitted = { reasoning: 0, text: 0, continues: false }
  const toolNames: string[] = []
  const advance = markerRuns()
  let head = "", tail = ""
  for (let index = 0; index < kinds.length; index++) {
    const kind = kinds[index]!
    const run = advance(kind)
    if (!run) continue
    const { starts } = run
    if (!omitting || index < MESSAGE_DISPLAY_HEAD) head += starts ? kind : ""
    else if (index < tailStart) {
      if (starts && kind !== "X") omitted[kind === "R" ? "reasoning" : "text"]++
      continue
    } else {
      if (!tail && !starts) omitted.continues = true
      tail += starts || !tail ? kind : ""
    }
    if (names && kind === "X") toolNames.push(boundedToolName(names[index]))
  }
  const layout = omitting ? { layout: `${head}-${tail}`, omitted } : { layout: head }
  return names ? { ...layout, toolNames } : layout
}
