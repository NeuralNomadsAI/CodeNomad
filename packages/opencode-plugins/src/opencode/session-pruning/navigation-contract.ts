import { z } from "zod"
import { pruningBlockedSchema } from "./contract"
import { USER_FILES_REFERENCE, USER_FILE_BASE64, USER_FILE_COUNT } from "./user-file-contract"

const id = z.string().min(1).max(256)
export const navigationTargetSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("latest") }).strict(),
  z.object({ kind: z.literal("oldest") }).strict(),
  z.object({ kind: z.literal("around"), messageID: id }).strict(),
  z.object({ kind: z.literal("before"), messageID: id }).strict(),
  z.object({ kind: z.literal("after"), messageID: id }).strict(),
])
export type NavigationTarget = z.infer<typeof navigationTargetSchema>
export const navigationWindowInputSchema = z.object({ sessionID: id, target: navigationTargetSchema }).strict()
export const WINDOW_FILTER_TOOLS = [
  "bash", "read", "write", "edit", "patch", "webfetch", "websearch",
  "glob", "grep", "task", "execute", "skill", "question", "invalid", "other",
] as const
export type WindowFilterTool = typeof WINDOW_FILTER_TOOLS[number]
const windowFilterToolSet = new Set<string>(WINDOW_FILTER_TOOLS)
export const windowFilterSchema = z.object({
  hideAllTools: z.boolean().optional(),
  hideTools: z.array(z.enum(WINDOW_FILTER_TOOLS)).max(WINDOW_FILTER_TOOLS.length).optional(),
  hideReasoning: z.boolean().optional(),
  hideSystem: z.boolean().optional(),
}).strict()
export type WindowFilter = z.infer<typeof windowFilterSchema>
export const navigationWindowFilteredInputSchema = z.object({
  sessionID: id,
  target: navigationTargetSchema,
  referenceFiles: z.boolean().optional(),
  filter: windowFilterSchema,
}).strict()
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
export const sessionAttachmentInputSchema = z.object({
  sessionID: id, messageID: id, fileIndex: z.number().int().min(0).max(USER_FILE_COUNT - 1), sha256: z.string().length(64),
  confirm: z.literal(true).optional(),
}).strict()
export const sessionAttachmentResultSchema = z.union([
  pruningBlockedSchema, z.object({ status: z.enum(["missing", "too_large", "current"]) }).strict(),
  z.object({ status: z.literal("file"), data: z.string().max(USER_FILE_BASE64) }).strict(),
])
const outlineCursorSchema = z.object({ after: z.number().int().nonnegative(), through: z.number().int().nonnegative() }).strict()
export const outlineCheckpointSchema = z.object({ after: z.number().int().min(-1), through: z.number().int().nonnegative(),
  digest: z.string().regex(/^[a-f0-9]{64}$/) }).strict()
export type OutlineCheckpoint = z.infer<typeof outlineCheckpointSchema>
export const outlineInputSchema = z.object({ sessionID: id,
  cursor: outlineCursorSchema.optional(),
  after: z.number().int().min(-1).optional(),
  known: z.array(outlineCheckpointSchema).max(512).optional(),
}).strict()
const messageType = z.enum(["user", "assistant", "system", "synthetic", "skill", "shell", "compaction", "idle", "agent-switched", "model-switched", "location-switched"])
const count = z.number().int().nonnegative()
const outlineEntryShape = {
  id, seq: count, type: messageType, tools: count, reasoning: count,
  // Non-blank visible text parts; absent from older plugin copies, so unknown.
  text: count.optional(),
  toolName: z.string().max(256).optional(),
}
/** The `outline` method's entries. Backends validate them strictly: never extend this shape. */
export const outlineEntrySchema = z.object(outlineEntryShape).strict()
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
export const outlineLayoutEntrySchema = z.object({ ...outlineEntryShape,
  layout: z.string().regex(OUTLINE_LAYOUT_PATTERN).optional(),
  omitted: z.object({ reasoning: count, text: count, continues: z.boolean() }).strict().optional(),
}).strict().refine(entry => (entry.omitted !== undefined) === Boolean(entry.layout?.includes("-")), "omitted runs accompany exactly a layout around omitted parts")
export type OutlineEntry = z.infer<typeof outlineLayoutEntrySchema>
const outlinePageSchema = <T extends z.ZodTypeAny>(entry: T) => z.union([pruningBlockedSchema, z.object({
  status: z.literal("outline"), entries: z.array(entry).max(16384),
  total: count, cursor: outlineCursorSchema.nullable(),
  checkpoints: z.array(outlineCheckpointSchema.extend({ changed: z.boolean() })).max(512),
}).strict()])
export const outlineResultSchema = outlinePageSchema(outlineEntrySchema)
export const outlineLayoutResultSchema = outlinePageSchema(outlineLayoutEntrySchema)
export type OutlineResult = z.infer<typeof outlineLayoutResultSchema>
export const outlinePreviewInputSchema = z.object({ sessionID: id, messageIDs: z.array(id).min(1).max(12) }).strict()
export const outlinePreviewResultSchema = z.union([pruningBlockedSchema, z.object({
  status: z.literal("previews"), entries: z.array(z.object({ id, text: z.string().max(4096), tools: z.string().max(4096) }).strict()).max(12),
}).strict()])
export type OutlinePreviewResult = z.infer<typeof outlinePreviewResultSchema>
export const navigationWindowResultSchema = z.union([pruningBlockedSchema,
  z.object({ status: z.literal("blocked"), reason: z.literal("anchor_missing") }).strict(), z.object({
  status: z.literal("window"),
  messages: z.array(z.object({ id, type: messageType, time: z.object({ created: z.number() }).passthrough() }).passthrough()).max(200),
  older: navigationTargetSchema.nullable(), newer: navigationTargetSchema.nullable(),
  resume: navigationTargetSchema, latest: z.boolean(), userFiles: z.literal(USER_FILES_REFERENCE).optional(),
}).strict()])
export type NavigationWindowResult = z.infer<typeof navigationWindowResultSchema>
