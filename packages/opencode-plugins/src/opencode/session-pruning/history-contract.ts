import { Effect, Schema } from "effect"
import { contractSchema, hex64, nonNegativeInt, strMax, strRange, type ContractOutput } from "../../schema-contract"
import { pruningBlockedSchema, pruneResultSchema } from "./contract"

const id = strRange(1, 256)
export const historyQuerySchema = contractSchema(Schema.Struct({
  sessionID: Schema.optional(id),
  query: strMax(200).pipe(Schema.withDecodingDefault(Effect.succeed(""))),
  includeTechnical: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(true))),
  purpose: Schema.Literals(["search", "stats", "prune"]).pipe(Schema.withDecodingDefault(Effect.succeed("search"))),
  cursor: Schema.optional(strMax(4096)),
}).check(Schema.makeFilter(input => input.purpose !== "prune" || Boolean(input.sessionID))))
export type HistoryQuery = ContractOutput<typeof historyQuerySchema>
export const historyCandidateSchema = contractSchema(Schema.Struct({
  messageID: id,
  revision: hex64,
  toolCount: nonNegativeInt,
  reasoningCount: nonNegativeInt,
}))
export type HistoryCandidate = ContractOutput<typeof historyCandidateSchema>
export const historyHitFields = {
  sessionID: id,
  messageID: id,
  role: strMax(32),
  partIndex: nonNegativeInt,
  kind: Schema.Literals(["text", "tool", "reasoning"]),
  excerpt: strMax(320),
}
export const historyHitSchema = contractSchema(Schema.Struct(historyHitFields))
export type HistoryHit = ContractOutput<typeof historyHitSchema>
const historyPageFields = {
  status: Schema.Literal("page"),
  scanned: nonNegativeInt,
  tools: nonNegativeInt,
  reasoning: nonNegativeInt,
  skipped: nonNegativeInt,
  hits: Schema.Array(historyHitSchema.schema).check(Schema.isMaxLength(32)),
  candidates: Schema.Array(historyCandidateSchema.schema).check(Schema.isMaxLength(32)),
  cursor: Schema.NullOr(strMax(4096)),
}
export const historyPageSchema = contractSchema(Schema.Struct(historyPageFields))
export type HistoryPage = ContractOutput<typeof historyPageSchema>
export const historyResultSchema = contractSchema(Schema.Union([historyPageSchema.schema, pruningBlockedSchema.schema]))
export type HistoryResult = ContractOutput<typeof historyResultSchema>
// Broker-only provenance: a shared native project ID does not establish local
// repository ownership (an independent clone can have the same project ID).
export const historyNativeSessionFields = {
  sessionID: id,
  directory: strRange(1, 4096),
  workspaceID: Schema.optional(id),
  scanned: nonNegativeInt,
  tools: nonNegativeInt,
  reasoning: nonNegativeInt,
  skipped: nonNegativeInt,
}
export const historyNativePageSchema = contractSchema(Schema.Struct({
  ...historyPageFields,
  sessions: Schema.Array(Schema.Struct(historyNativeSessionFields)).check(Schema.isMaxLength(32)),
}))
export type HistoryNativePage = ContractOutput<typeof historyNativePageSchema>
export const historyNativeResultSchema = contractSchema(Schema.Union([historyNativePageSchema.schema, pruningBlockedSchema.schema]))
export type HistoryNativeResult = ContractOutput<typeof historyNativeResultSchema>
export const PRUNE_BATCH_MAX = 512
const batchFields = {
  sessionID: id,
  candidates: Schema.Array(historyCandidateSchema.schema).check(Schema.isMinLength(1), Schema.isMaxLength(PRUNE_BATCH_MAX)),
}
const uniqueMessages = (input: { candidates: readonly HistoryCandidate[] }) =>
  new Set(input.candidates.map(item => item.messageID)).size === input.candidates.length
export const pruneBatchSchema = contractSchema(Schema.Struct(batchFields).check(Schema.makeFilter(uniqueMessages)))
export const pruneKindBatchSchema = contractSchema(Schema.Struct({
  ...batchFields, only: Schema.Literals(["tool", "reasoning"]),
}).check(Schema.makeFilter(uniqueMessages)))
export const pruneBatchResultSchema = contractSchema(Schema.Struct({
  results: Schema.Array(Schema.Struct({ messageID: id, result: pruneResultSchema.schema })).check(Schema.isMaxLength(PRUNE_BATCH_MAX)),
}))
export type PruneBatch = ContractOutput<typeof pruneBatchSchema>
export type PruneBatchResult = ContractOutput<typeof pruneBatchResultSchema>
