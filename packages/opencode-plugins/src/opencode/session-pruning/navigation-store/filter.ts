import { activeAssistantSQL, markerRuns, nonBlankTextSQL, ordinaryTextSQL } from "../outline-layout"
import { MESSAGE_DISPLAY_LIMIT, MESSAGE_DISPLAY_TAIL, WINDOW_FILTER_TOOLS, type WindowFilter } from "../navigation-contract"

const KNOWN_CONCRETE_TOOLS = new Set<string>(WINDOW_FILTER_TOOLS.filter(t => t !== "other"))

function toolBucket(name: unknown): string {
  if (typeof name !== "string") return "other"
  if (name === "shell") return "bash"
  if (name === "subagent") return "task"
  return KNOWN_CONCRETE_TOOLS.has(name) ? name : "other"
}

function isToolHidden(name: unknown, filter: WindowFilter): boolean {
  if (filter.hideAllTools) return true
  if (!filter.hideTools?.length) return false
  return filter.hideTools.includes(toolBucket(name) as typeof WINDOW_FILTER_TOOLS[number])
}

function expandConcreteToolNames(buckets: Iterable<string>): string[] {
  const names: string[] = []
  for (const bucket of buckets) {
    if (bucket === "other") continue
    names.push(bucket)
    if (bucket === "bash") names.push("shell")
    if (bucket === "task") names.push("subagent")
  }
  return names
}

function buildVisiblePartPredicates(filter: WindowFilter, jsonCol: string, typeExpr: string): string[] {
  const hiddenSet = new Set<string>(filter.hideTools ?? [])
  const hideTask = Boolean(filter.hideAllTools || hiddenSet.has("task"))
  const visibleText = nonBlankTextSQL(jsonCol)
  const visibleParts: string[] = [
    `(${typeExpr}='text' AND ${ordinaryTextSQL(jsonCol)} AND ${visibleText})`,
    hideTask
      ? `${typeExpr} IN ('file','skill','shell')`
      : `${typeExpr} IN ('file','skill','shell','subagent_report')`,
  ]
  if (!filter.hideReasoning) {
    visibleParts.push(`(${typeExpr}='reasoning' AND ${visibleText})`)
  }
  visibleParts.push(
    `(${typeExpr}='tool' AND (json_extract(${jsonCol},'$.state.status') IS NULL OR json_extract(${jsonCol},'$.state.status') IN ('pending','running','streaming')))`,
  )
  if (!filter.hideAllTools) {
    const rawName = `coalesce(json_extract(${jsonCol},'$.name'),json_extract(${jsonCol},'$.tool'),'')`
    if (hiddenSet.size === 0) {
      visibleParts.push(`${typeExpr}='tool'`)
    } else if (hiddenSet.has("other")) {
      const visibleBuckets = WINDOW_FILTER_TOOLS.filter(t => t !== "other" && !hiddenSet.has(t))
      const visibleNames = expandConcreteToolNames(visibleBuckets)
      if (visibleNames.length > 0) {
        const list = visibleNames.map(n => `'${n}'`).join(",")
        visibleParts.push(`(${typeExpr}='tool' AND ${rawName} IN (${list}))`)
      }
    } else {
      const hiddenNames = expandConcreteToolNames(hiddenSet)
      if (hiddenNames.length > 0) {
        const list = hiddenNames.map(n => `'${n}'`).join(",")
        visibleParts.push(`(${typeExpr}='tool' AND ${rawName} NOT IN (${list}))`)
      } else {
        visibleParts.push(`${typeExpr}='tool'`)
      }
    }
  }
  return visibleParts
}

export function buildKeepSql(filter: WindowFilter, split = false): string {
  const hiddenSet = new Set<string>(filter.hideTools ?? [])
  const hideTask = Boolean(filter.hideAllTools || hiddenSet.has("task"))
  const inlineParts = buildVisiblePartPredicates(filter, "value", "json_extract(value,'$.type')")
  const inlineKeep = `EXISTS (SELECT 1 FROM json_each(data,'$.content') WHERE type='object' AND (${inlineParts.join(" OR ")}))`
  const assistantKeep = `${activeAssistantSQL("data")} OR coalesce(json_type(data,'$.error'),'null')<>'null' OR ` + (split
    ? `EXISTS (SELECT 1 FROM session_part p WHERE p.message_id=session_message.id AND p.session_id=session_message.session_id AND (${buildVisiblePartPredicates(filter, "p.data", "p.type").join(" OR ")})) OR (coalesce(json_array_length(data,'$.content'),0)>0 AND ${inlineKeep})`
    : inlineKeep)
  return `CASE
    WHEN type IN ('user','compaction','shell') THEN 1
    WHEN type='system' THEN ${filter.hideSystem ? 0 : 1}
    WHEN type='synthetic' THEN ${hideTask ? 0 : 1}
    WHEN type='idle' THEN CASE WHEN coalesce(json_type(data,'$.error'),'null')<>'null' THEN 1 ELSE 0 END
    WHEN type='assistant' THEN CASE WHEN ${assistantKeep} THEN 1 ELSE 0 END
    ELSE 0
  END`
}

function isNonBlankText(value: unknown): value is string {
  return typeof value === "string" && /\P{White_Space}/u.test(value)
}

// The outline counts tools and reasoning before the window applies user filters.
// Locate its tail in native coordinates, excluding non-display and suppressed text.
function outlineTail(parts: unknown[]): number | undefined {
  if (parts.length <= MESSAGE_DISPLAY_LIMIT) return
  let count = 0, tail = 0
  for (let i = parts.length - 1; i >= 0; i--) {
    const part = parts[i] as Record<string, unknown> | null
    if (part?.type !== "tool" && part?.type !== "reasoning"
      && !(part?.type === "text" && typeof part.text === "string" && !part.synthetic && !part.ignored)) continue
    if (++count === MESSAGE_DISPLAY_TAIL) tail = i
    if (count > MESSAGE_DISPLAY_LIMIT) return tail
  }
}

export function stripHiddenAssistantParts(data: Record<string, unknown>, filter?: WindowFilter): Record<string, unknown> {
  // Only this projection can attest to a hidden suffix.
  delete data.hiddenTechnicalAfter
  delete data.separatedAnswer
  delete data.priorTurnComplete
  delete data.continuationPartIndex
  const time = data.time as Record<string, unknown> | undefined
  if (time?.completed == null || !Array.isArray(data.content)) return data
  if (!filter && !data.content.some(part => part?.type === "text" && (part.synthetic || part.ignored))) return data
  let stripped = false
  let answered = false
  let separated = false
  let displayParts = 0
  let hiddenTechnicalAfter: number | undefined
  let tail = filter && outlineTail(data.content)
  const advance = markerRuns()
  const kept: unknown[] = []
  for (let i = 0; i < data.content.length; i++) {
    const item = data.content[i]
    if (item && typeof item === "object") {
      const part = item as Record<string, unknown>
      if (part.type === "text" || part.type === "reasoning") {
        const text = part.type === "text"
        if (text && (part.synthetic || part.ignored)) {
          stripped = true
          continue
        }
        const value = part.text
        const visible = isNonBlankText(value)
        const run = visible ? advance(text ? "T" : "R") : undefined
        if (tail !== undefined && i >= tail && run) {
          if (!run.starts && (text || !filter?.hideReasoning)) data.continuationPartIndex = i
          tail = undefined
        }
        // U+FEFF has a visual marker but doesn't end a response for usage.
        if (text && visible && /[^\p{White_Space}\ufeff]/u.test(value)) {
          if (separated) data.separatedAnswer = true
          answered = true
          hiddenTechnicalAfter = undefined
        }
        if (!text && filter?.hideReasoning) {
          if (run) {
            separated ||= answered
            hiddenTechnicalAfter = displayParts
          }
          // Empty reasoning counts only if the entire step can be traversed.
          else if (!answered) hiddenTechnicalAfter ??= 0
          stripped = true
          continue
        }
        if (!text || typeof value === "string") displayParts++
        const field = text ? "textRunOrdinal" : "reasoningRunOrdinal"
        kept.push(!stripped ? part : run ? { ...part, partIndex: i, [field]: run.ordinal } : { ...part, partIndex: i })
        continue
      }
      if (part.type === "tool") {
        if (tail !== undefined && i >= tail) tail = undefined
        const toolOrd = advance("X")!.ordinal
        const status = (part.state as Record<string, unknown> | undefined)?.status
        const active = status == null || status === "pending" || status === "running" || status === "streaming"
        if (filter && !active && isToolHidden(part.name ?? part.tool, filter)) {
          separated ||= answered
          hiddenTechnicalAfter = displayParts
          stripped = true
          continue
        }
        displayParts++
        kept.push(stripped ? { ...part, partIndex: i, toolOrdinal: toolOrd } : part)
        continue
      }
      if (part.type === "file" && typeof part.name === "string" && part.name.length) {
        answered = true
        hiddenTechnicalAfter = undefined
      }
      kept.push(stripped ? { ...part, partIndex: i } : part)
    } else {
      kept.push(item)
    }
  }
  if (!stripped) {
    delete data.continuationPartIndex
    return data
  }
  return hiddenTechnicalAfter === undefined
    ? { ...data, content: kept }
    : { ...data, content: kept, hiddenTechnicalAfter }
}
