import { Effect, Schema } from "effect"
import { contractSchema, intRange, nonNegativeInt, strMax, strRange, type ContractOutput } from "../../schema-contract"
import { pruningBlockedSchema } from "./contract"
import { historyHitFields, historyNativeSessionFields } from "./history-contract"
import { dateBounds } from "./history-ranking"

const rankedOptionsFields = {
  version: Schema.Literal(1),
  query: strRange(1, 200),
  includeTechnical: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
  since: Schema.optional(Schema.String),
  until: Schema.optional(Schema.String),
  limit: intRange(1, 40).pipe(Schema.withDecodingDefault(Effect.succeed(10))),
}
const validateDates = Schema.makeFilter((input: { readonly since?: string; readonly until?: string }) => {
  try { dateBounds(input.since, input.until); return undefined }
  catch (error) { return (error as Error).message }
})
export const historyRankedInputSchema = contractSchema(Schema.Struct({
  ...rankedOptionsFields,
  cursor: Schema.optional(strRange(1, 32_768)),
}).check(validateDates))
export const sessionSearchInputSchema = contractSchema(Schema.Struct({
  ...rankedOptionsFields,
  limit: intRange(1, 20).pipe(Schema.withDecodingDefault(Effect.succeed(10))),
}).check(validateDates))
export type HistoryRankedInput = ContractOutput<typeof historyRankedInputSchema>
export const historyRankedPageSchema = contractSchema(Schema.Struct({
  version: Schema.Literal(1),
  status: Schema.Literal("ranked"),
  scanned: nonNegativeInt,
  candidates: nonNegativeInt,
  judged: nonNegativeInt,
  skipped: nonNegativeInt,
  prefilterBypassed: nonNegativeInt.pipe(Schema.withDecodingDefault(Effect.succeed(0))),
  matchedSessions: nonNegativeInt,
  capped: Schema.Boolean,
  examinedBefore: nonNegativeInt.pipe(Schema.withDecodingDefault(Effect.succeed(0))),
  cursor: Schema.NullOr(strRange(1, 32_768)).pipe(Schema.withDecodingDefault(Effect.succeed(null))),
  exclusions: Schema.Array(Schema.Literals(["foreign_directory", "unknown_directory"])).check(Schema.isMaxLength(2))
    .pipe(Schema.withDecodingDefault(Effect.sync(() => [] as Array<"foreign_directory" | "unknown_directory">))),
  caps: Schema.Array(Schema.Literals(["scan_time", "message_limit", "candidate_limit", "session_limit", "judge_limit", "total_time"]))
    .check(Schema.isMaxLength(6)),
  hits: Schema.Array(Schema.Struct({ ...historyHitFields, createdAt: Schema.Finite })).check(Schema.isMaxLength(40)),
  sessions: Schema.Array(Schema.Struct({
    ...historyNativeSessionFields,
    title: strMax(4096),
    candidates: nonNegativeInt,
    judged: nonNegativeInt,
    matchedMessages: nonNegativeInt,
    prefilterBypassed: nonNegativeInt.pipe(Schema.withDecodingDefault(Effect.succeed(0))),
  })).check(Schema.isMaxLength(600)),
}))
export type HistoryRankedPage = ContractOutput<typeof historyRankedPageSchema>
export const historyRankedRestartSchema = contractSchema(Schema.Struct({ status: Schema.Literal("restart_required") }))
export const historyRankedResultSchema = contractSchema(Schema.Union([
  historyRankedPageSchema.schema,
  pruningBlockedSchema.schema,
  historyRankedRestartSchema.schema,
]))
export type HistoryRankedResult = ContractOutput<typeof historyRankedResultSchema>
