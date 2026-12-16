import { createHash } from "node:crypto"
import { SessionLegacy } from "@opencode/schema/session-legacy"
import { Schema } from "effect"
import { contractSchema, passthroughStruct } from "../../schema-contract"
import { canonicalContent } from "./revision"
import type { PruneRequest } from "./contract"

const partSchema = passthroughStruct({ type: Schema.Literals(["text", "tool", "reasoning"]) })
export const assistantDataSchema = contractSchema(passthroughStruct({
  time: passthroughStruct({ completed: Schema.Finite.check(Schema.isGreaterThan(0)) }),
  content: Schema.Array(partSchema).check(Schema.isMaxLength(100_001)),
}))

// Rows written before 2.1 keep their stored shape, which OpenCode upgrades before
// projecting (`state`/`providerState` -> `native`). Hash that projection, as the
// browser does, without rewriting stored parts.
export function revision(content: unknown): string {
  const projected = Array.isArray(content) ? SessionLegacy.message("assistant", { content }).content : content
  return createHash("sha256").update(canonicalContent(projected)).digest("hex")
}

export function previewContent(data: unknown) {
  const parsed = assistantDataSchema.safeParse(data)
  if (!parsed.success || parsed.data.content.some(part => {
    if (part.type !== "tool") return false
    const status = (part.state as { status?: unknown } | undefined)?.status
    return status !== "completed" && status !== "error"
  })) {
    return { status: "blocked", reason: "not_deletable" } as const
  }
  const parts = parsed.data.content.flatMap((part, index) => part.type === "text" ? [] : [{
    index, type: part.type as "tool" | "reasoning", bytes: Buffer.byteLength(JSON.stringify(part)),
  }])
  return { status: "preview", revision: revision(parsed.data.content), liveMutation: false, parts } as const
}

// `projected` is the message as native reads return it (`media-blob.ts`); the
// checks and revision use it, while the plan keeps surviving parts as stored.
export function planPrune(data: unknown, request: PruneRequest, projected: unknown = data) {
  const preview = previewContent(projected)
  if (preview.status === "blocked") return preview
  if (preview.revision !== request.revision) return { status: "blocked", reason: "conflict" } as const
  const allowed = new Set(preview.parts.map(part => part.index))
  if (request.indexes.some(index => !allowed.has(index))) return { status: "blocked", reason: "not_deletable" } as const
  const parsed = assistantDataSchema.safeParse(data)
  const view = assistantDataSchema.parse(projected)
  if (!parsed.success || parsed.data.content.length !== view.content.length) return { status: "blocked", reason: "not_deletable" } as const
  const selected = new Set(request.indexes)
  const keep = (_: unknown, index: number) => !selected.has(index)
  return { status: "planned", content: parsed.data.content.filter(keep), projected: view.content.filter(keep) } as const
}
