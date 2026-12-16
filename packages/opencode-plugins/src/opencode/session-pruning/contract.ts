import { Schema } from "effect"
import { contractSchema, hex64, intRange, nonNegativeInt, positiveInt, strRange, type ContractOutput } from "../../schema-contract"

export const PRUNING_RPC_ID = "codenomad.session-pruning"
export const PRUNING_EVENT = `rpc.${PRUNING_RPC_ID}.pruned` as const
const id = strRange(1, 256)
const messageTargetFields = { sessionID: id, messageID: id }
export const messageTargetSchema = contractSchema(Schema.Struct(messageTargetFields))
export type MessageTarget = ContractOutput<typeof messageTargetSchema>
export const pruneAllRequestSchema = contractSchema(Schema.Struct({ ...messageTargetFields, revision: hex64 }))
export const pruneRequestSchema = contractSchema(Schema.Struct({
  ...messageTargetFields,
  revision: hex64,
  indexes: Schema.Array(intRange(0, 100_000)).check(
    Schema.isMinLength(1),
    Schema.isMaxLength(100_001),
    Schema.makeFilter(values => new Set(values).size === values.length),
  ),
}))
export type PruneRequest = ContractOutput<typeof pruneRequestSchema>
export const pruningBlockedSchema = contractSchema(Schema.Struct({
  status: Schema.Literal("blocked"),
  reason: Schema.Literals(["unavailable", "maintenance_required", "conflict", "not_deletable", "unsupported_storage"]),
}))
export const pruneResultSchema = contractSchema(Schema.Union([
  Schema.Struct({
    status: Schema.Literal("pruned"),
    messageID: id,
    revision: hex64,
    removedCount: positiveInt,
  }),
  pruningBlockedSchema.schema,
]))
export type PruneResult = ContractOutput<typeof pruneResultSchema>
export const prunePreviewSchema = contractSchema(Schema.Union([
  Schema.Struct({
    status: Schema.Literal("preview"),
    revision: hex64,
    liveMutation: Schema.Boolean,
    parts: Schema.Array(Schema.Struct({
      index: nonNegativeInt,
      type: Schema.Literals(["tool", "reasoning"]),
      bytes: nonNegativeInt,
    })),
  }),
  pruningBlockedSchema.schema,
]))
export const prunedEventSchema = contractSchema(Schema.Struct({ ...messageTargetFields, revision: hex64 }))

// Portable Standard Schema contract: no Core imports or native event impersonation.
export const pruningRpcDefinition = {
  id: PRUNING_RPC_ID,
  methods: {
    preview: { input: messageTargetSchema, output: prunePreviewSchema },
    prune: { input: pruneRequestSchema, output: pruneResultSchema },
  },
  events: { pruned: { schema: prunedEventSchema } },
} as const
