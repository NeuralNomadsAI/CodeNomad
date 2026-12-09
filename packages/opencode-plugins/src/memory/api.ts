import { Schema } from "effect"
import { contractSchema, hex64, strRange, type ContractSchema } from "../schema-contract"
import type { MemoryContext, MemoryOperation } from "./contract"
export type { MemoryOperation, MemoryContext, MemorySettings, MemoryVersionedEntry, MemoryUIEntry, MemoryListEntry, MemoryUIListResult, MemoryResult, MemoryApiError } from "./contract"

const scope = Schema.Literals(["global", "project"])
const id = Schema.String.check(Schema.isPattern(/^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/))
const content = Schema.Struct({ title: Schema.String, type: Schema.Literals(["fact", "preference", "reference"]), text: Schema.String })
export const MemoryOperationSchema: ContractSchema<MemoryOperation> = contractSchema(Schema.Union([
  Schema.Struct({ action: Schema.Literal("list"), scope }),
  Schema.Struct({ action: Schema.Literal("read"), scope, query: strRange(1, 200) }),
  Schema.Struct({ action: Schema.Literal("save"), scope, content, id: Schema.optional(id), revision: Schema.optional(hex64) }),
  Schema.Struct({ action: Schema.Literal("delete"), scope, id, revision: hex64 }),
]))
export const MemoryContextSchema: ContractSchema<MemoryContext> = contractSchema(
  Schema.Struct({ workspaceId: strRange(1, 200), directory: Schema.optional(strRange(1, 4096)) }),
)
