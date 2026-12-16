import { Schema } from "effect"
import { contractSchema, hex64, intRange, nonNegativeInt, strMax, strRange, type ContractOutput } from "../../schema-contract"
import { assetTargetSchema, assetReadResultSchema } from "./assets-contract"
import { sessionPermissionRules } from "./permission-rules-contract"

// Fixed gallery methods over image `read` parts of one session (dev-docs/SESSION_PRUNING_RPC.md#image-gallery).
const Id = strRange(1, 256)
const Key = Schema.String.check(Schema.isPattern(/^[\w-]{22}$/))
export const GALLERY_RESPONSE_LIMIT = 1024 * 1024
export const generationTargetSchema = contractSchema(Schema.Struct({
  messageID: Id,
  part: intRange(0, 100000),
  call: Schema.optional(intRange(0, 100000)),
  digest: hex64,
}))
export const imagesInputSchema = contractSchema(Schema.Struct({
  sessionID: Id,
  cursor: Schema.optional(strMax(4096)),
  prompts: Schema.optional(Schema.Boolean),
}))
export const imageReadInputSchema = contractSchema(Schema.Struct({ sessionID: Id, target: assetTargetSchema.schema }))
export const imageReferenceInputSchema = contractSchema(Schema.Struct({
  sessionID: Id,
  target: Schema.Union([assetTargetSchema.schema, generationTargetSchema.schema]),
}))
const imagesConversationFields = {
  mode: Schema.Literals(["lookup", "open", "new"]),
  title: Schema.optional(strRange(1, 256)),
  agent: Schema.optional(strRange(1, 256)),
  model: Schema.optional(Schema.Struct({ providerID: Id, id: Id, variant: Schema.optional(strRange(1, 256)) })),
}
export const imagesConversationInputSchema = contractSchema(Schema.Struct(imagesConversationFields))
export const imagesConversationNativeInputSchema = contractSchema(Schema.Struct({
  ...imagesConversationFields,
  permissions: Schema.optional(sessionPermissionRules.schema),
}))

const blocked = Schema.Struct({ status: Schema.Literal("blocked"), reason: strMax(80) })
const annotation = {
  prompt: Schema.optional(strMax(8192)),
  promptTruncated: Schema.optional(Schema.Literal(true)),
  model: Schema.optional(strMax(256)),
}
const common = { series: Key, time: Schema.NullOr(Schema.Finite) }
const imageEntry = Schema.Struct({
  kind: Schema.Literal("image"),
  target: assetTargetSchema.schema,
  ...common,
  label: Schema.NullOr(strMax(128)),
  mime: strMax(128),
  origin: Schema.Literals(["proven", "unverifiable"]),
  generationKey: Schema.optional(Key),
  parentKeys: Schema.optional(Schema.Array(Key).check(Schema.isMaxLength(100000))),
  otherRefs: Schema.optional(nonNegativeInt),
  ...annotation,
})
const generationEntry = Schema.Struct({
  kind: Schema.Literal("generation"),
  target: generationTargetSchema.schema,
  ...common,
  key: Key,
  tool: Schema.Literals(["streaming", "running", "completed", "error", "unknown"]),
  outcome: Schema.Literals(["none", "completed", "error", "cancelled", "unknown"]),
  ...annotation,
})
export const imagesResultSchema = contractSchema(Schema.Union([
  blocked,
  Schema.Struct({
    status: Schema.Literal("page"),
    entries: Schema.Array(Schema.Union([imageEntry, generationEntry])).check(Schema.isMaxLength(64)),
    cursor: Schema.NullOr(strMax(4096)),
  }),
]))
export const imageReadResultSchema = assetReadResultSchema
export const imageReferenceResultSchema = contractSchema(Schema.Union([
  blocked,
  Schema.Struct({ status: Schema.Literal("path"), path: strRange(1, 4096) }),
  Schema.Struct({ status: Schema.Literal("refused"), reason: Schema.Literals(["unverifiable", "outside", "changed", "not-gallery", "missing"]) }),
]))
export const imagesConversationResultSchema = contractSchema(Schema.Union([
  blocked,
  Schema.Struct({ status: Schema.Literals(["absent", "unknown"]) }),
  Schema.Struct({ status: Schema.Literal("found"), sessionID: Id, created: Schema.Boolean }),
]))

export type GenerationTarget = ContractOutput<typeof generationTargetSchema>
export type ImagesResult = ContractOutput<typeof imagesResultSchema>
export type GalleryEntry = Extract<ImagesResult, { status: "page" }>["entries"][number]
export type ImageReferenceResult = ContractOutput<typeof imageReferenceResultSchema>
export type ImagesConversationInput = ContractOutput<typeof imagesConversationInputSchema>
export type ImagesConversationNativeInput = ContractOutput<typeof imagesConversationNativeInputSchema>
export type ImagesConversationResult = ContractOutput<typeof imagesConversationResultSchema>
