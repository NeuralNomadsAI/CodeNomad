import { Schema } from "effect"
import { contractSchema, hex64, intRange, nonNegativeInt, passthroughStruct, safeInt, strExact, strMax, strRange, type ContractOutput } from "../../schema-contract"
import { pruningBlockedSchema } from "./contract"
import { USER_FILES_REFERENCE, USER_FILE_BASE64, USER_FILE_COUNT } from "./user-file-contract"

const id = strRange(1, 256)
export const navigationTargetSchema = contractSchema(Schema.Union([
  Schema.Struct({ kind: Schema.Literal("latest") }),
  Schema.Struct({ kind: Schema.Literal("oldest") }),
  Schema.Struct({ kind: Schema.Literal("around"), messageID: id }),
  Schema.Struct({ kind: Schema.Literal("before"), messageID: id }),
  Schema.Struct({ kind: Schema.Literal("after"), messageID: id }),
]))
export type NavigationTarget = ContractOutput<typeof navigationTargetSchema>
export const navigationWindowInputSchema = contractSchema(Schema.Struct({ sessionID: id, target: navigationTargetSchema.schema }))
export const WINDOW_FILTER_TOOLS = [
  "bash", "read", "write", "edit", "patch", "webfetch", "websearch",
  "glob", "grep", "task", "execute", "skill", "question", "invalid", "other",
] as const
export type WindowFilterTool = typeof WINDOW_FILTER_TOOLS[number]
const windowFilterToolSet = new Set<string>(WINDOW_FILTER_TOOLS)
export const windowFilterSchema = contractSchema(Schema.Struct({
  hideAllTools: Schema.optional(Schema.Boolean),
  hideTools: Schema.optional(Schema.Array(Schema.Literals(WINDOW_FILTER_TOOLS)).check(Schema.isMaxLength(WINDOW_FILTER_TOOLS.length))),
  hideReasoning: Schema.optional(Schema.Boolean),
  hideSystem: Schema.optional(Schema.Boolean),
}))
export type WindowFilter = ContractOutput<typeof windowFilterSchema>
export const navigationWindowFilteredInputSchema = contractSchema(Schema.Struct({
  sessionID: id,
  target: navigationTargetSchema.schema,
  referenceFiles: Schema.optional(Schema.Boolean),
  filter: windowFilterSchema.schema,
}))
export const WINDOW_FILTER_HEADER = "x-codenomad-window-filter"
export function parseWindowFilterHeader(raw: unknown): WindowFilter | undefined {
  if (typeof raw !== "string" || raw.length === 0 || raw.length > 256 || /\s/.test(raw)) return undefined
  const seen = new Set<string>()
  const filter: WindowFilter = {}
  for (const part of raw.split(";")) {
    const eq = part.indexOf("=")
    if (eq <= 0) return undefined
    const key = part.slice(0, eq), value = part.slice(eq + 1)
    if (seen.has(key)) return undefined
    seen.add(key)
    if (key === "tools") {
      if (value === "all") {
        filter.hideAllTools = true
      } else {
        const items = value.split(",")
        if (items.length === 0 || items.length > WINDOW_FILTER_TOOLS.length) return undefined
        const unique = new Set<WindowFilterTool>()
        for (const item of items) {
          if (!windowFilterToolSet.has(item) || unique.has(item as WindowFilterTool)) return undefined
          unique.add(item as WindowFilterTool)
        }
        filter.hideTools = Array.from(unique)
      }
    } else if (key === "reasoning") {
      if (value !== "1") return undefined
      filter.hideReasoning = true
    } else if (key === "system") {
      if (value !== "1") return undefined
      filter.hideSystem = true
    } else {
      return undefined
    }
  }
  return (filter.hideAllTools || filter.hideTools?.length || filter.hideReasoning || filter.hideSystem) ? filter : undefined
}
export const sessionAttachmentInputSchema = contractSchema(Schema.Struct({
  sessionID: id,
  messageID: id,
  fileIndex: intRange(0, USER_FILE_COUNT - 1),
  sha256: strExact(64),
  confirm: Schema.optional(Schema.Literal(true)),
}))
export const sessionAttachmentResultSchema = contractSchema(Schema.Union([
  pruningBlockedSchema.schema,
  Schema.Struct({ status: Schema.Literals(["missing", "too_large", "current"]) }),
  Schema.Struct({ status: Schema.Literal("file"), data: strMax(USER_FILE_BASE64) }),
]))
const outlineCursorSchema = Schema.Struct({ after: nonNegativeInt, through: nonNegativeInt })
const outlineCheckpointFields = {
  after: safeInt.check(Schema.isGreaterThanOrEqualTo(-1)),
  through: nonNegativeInt,
  digest: hex64,
}
export const outlineCheckpointSchema = contractSchema(Schema.Struct(outlineCheckpointFields))
export type OutlineCheckpoint = ContractOutput<typeof outlineCheckpointSchema>
export const outlineInputSchema = contractSchema(Schema.Struct({
  sessionID: id,
  cursor: Schema.optional(outlineCursorSchema),
  after: Schema.optional(safeInt.check(Schema.isGreaterThanOrEqualTo(-1))),
  known: Schema.optional(Schema.Array(outlineCheckpointSchema.schema).check(Schema.isMaxLength(512))),
}))
const messageType = Schema.Literals(["user", "assistant", "system", "synthetic", "skill", "shell", "compaction", "idle", "agent-switched", "model-switched", "location-switched"])
const count = nonNegativeInt
const outlineEntryShape = {
  id, seq: count, type: messageType, tools: count, reasoning: count,
  // Non-blank visible text parts; absent from older plugin copies, so unknown.
  text: Schema.optional(count),
  toolName: Schema.optional(strMax(256)),
}
/** The `outline` method's entries. Backends validate them strictly: never extend this shape. */
export const outlineEntrySchema = contractSchema(Schema.Struct(outlineEntryShape))
/**
 * The parts a transcript message shows before any reveal: all of them up to
 * the limit, otherwise its first and last halves around the omitted parts
 * (`record-display-cache.ts`). Outline layouts list exactly those parts.
 */
export const MESSAGE_DISPLAY_LIMIT = 1000
export const MESSAGE_DISPLAY_HEAD = Math.floor(MESSAGE_DISPLAY_LIMIT / 2)
export const MESSAGE_DISPLAY_TAIL = MESSAGE_DISPLAY_LIMIT - MESSAGE_DISPLAY_HEAD
export const OUTLINE_LAYOUT_PATTERN = new RegExp(`^(?:[RTX]{0,${MESSAGE_DISPLAY_LIMIT}}|[RTX]{0,${MESSAGE_DISPLAY_HEAD}}-[RTX]{0,${MESSAGE_DISPLAY_TAIL}})$`)
/**
 * The versioned `outlineLayout` method's entries add an assistant step's
 * markers in the order its transcript displays them: R reasoning and T text
 * runs, X per tool. Around the omitted parts (`-`), `omitted` counts the
 * reasoning and text runs that start among them (their tools follow from
 * `tools`), and whether the first displayed run after them `continues` the
 * native run before them, so the markers after them keep native ordinals.
 */
const layoutFields = {
  ...outlineEntryShape,
  layout: Schema.optional(Schema.String.check(Schema.isPattern(OUTLINE_LAYOUT_PATTERN))),
  omitted: Schema.optional(Schema.Struct({ reasoning: count, text: count, continues: Schema.Boolean })),
}
const matchingGap = Schema.makeFilter(
  (entry: { omitted?: unknown; layout?: string }) => (entry.omitted !== undefined) === Boolean(entry.layout?.includes("-")),
  { expected: "omitted runs accompany exactly a layout around omitted parts" },
)
export const outlineLayoutEntrySchema = contractSchema(Schema.Struct(layoutFields).check(matchingGap))
// Names follow displayed X markers, not native ordinals across an omission.
const namedLayout = contractSchema(Schema.Struct({
  ...layoutFields,
  toolNames: Schema.optional(Schema.Array(strMax(256)).check(Schema.isMaxLength(MESSAGE_DISPLAY_LIMIT))),
}).check(matchingGap, Schema.makeFilter(entry => {
  if (entry.tools <= 1) return entry.toolNames === undefined
  const visible = entry.layout?.match(/X/g)?.length ?? 0
  return entry.type === "assistant" && visible <= entry.tools && (entry.omitted !== undefined || visible === entry.tools)
    && entry.toolNames?.length === visible
}, { expected: "one name per visible tool in multi-tool steps" })))
export type OutlineEntry = ContractOutput<typeof namedLayout>
const outlinePageSchema = <S extends Schema.Codec<any, any>>(entry: S) => contractSchema(Schema.Union([
  pruningBlockedSchema.schema,
  Schema.Struct({
    status: Schema.Literal("outline"),
    entries: Schema.Array(entry).check(Schema.isMaxLength(16384)),
    total: count,
    cursor: Schema.NullOr(outlineCursorSchema),
    checkpoints: Schema.Array(Schema.Struct({ ...outlineCheckpointFields, changed: Schema.Boolean })).check(Schema.isMaxLength(512)),
  }),
]))
export const outlineResultSchema = outlinePageSchema(outlineEntrySchema.schema)
export const outlineLayoutResultSchema = outlinePageSchema(outlineLayoutEntrySchema.schema)
export const outlineLayoutToolsResultSchema = outlinePageSchema(namedLayout.schema)
export type OutlineResult = ContractOutput<typeof outlineLayoutToolsResultSchema>
export const outlinePreviewInputSchema = contractSchema(Schema.Struct({
  sessionID: id,
  messageIDs: Schema.Array(id).check(Schema.isMinLength(1), Schema.isMaxLength(12)),
}))
export const outlinePreviewResultSchema = contractSchema(Schema.Union([
  pruningBlockedSchema.schema,
  Schema.Struct({
    status: Schema.Literal("previews"),
    entries: Schema.Array(Schema.Struct({ id, text: strMax(4096), tools: strMax(4096) })).check(Schema.isMaxLength(12)),
  }),
]))
export type OutlinePreviewResult = ContractOutput<typeof outlinePreviewResultSchema>
export const navigationWindowResultSchema = contractSchema(Schema.Union([
  pruningBlockedSchema.schema,
  Schema.Struct({ status: Schema.Literal("blocked"), reason: Schema.Literal("anchor_missing") }),
  Schema.Struct({
    status: Schema.Literal("window"),
    messages: Schema.Array(passthroughStruct({
      id,
      type: messageType,
      time: passthroughStruct({ created: Schema.Finite }),
    })).check(Schema.isMaxLength(200)),
    older: Schema.NullOr(navigationTargetSchema.schema),
    newer: Schema.NullOr(navigationTargetSchema.schema),
    resume: navigationTargetSchema.schema,
    latest: Schema.Boolean,
    userFiles: Schema.optional(Schema.Literal(USER_FILES_REFERENCE)),
  }),
]))
export type NavigationWindowResult = ContractOutput<typeof navigationWindowResultSchema>
