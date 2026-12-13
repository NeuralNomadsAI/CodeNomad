/**
 * Client mirror of server `packages/server/src/model-sync/free-tier.ts`.
 * Keep rules in sync: local 0/0 ≠ OpenCode free allowance.
 */

const LOCAL_NO_BILL_PROVIDER_IDS = new Set([
  "ollama",
  "ornith",
  "mlx",
  "mlx-deepseek",
  "lmstudio",
])

export function isLocalNoBillProvider(providerId: string): boolean {
  const id = providerId.trim().toLowerCase()
  if (!id) return false
  if (LOCAL_NO_BILL_PROVIDER_IDS.has(id)) return true
  return id.startsWith("ollama-") && id !== "ollama-cloud"
}

export type FreeTierSubject = {
  providerId: string
  id: string
  cost?: { input?: number; output?: number } | null
  freeTier?: boolean
}

export function isFreeTierModel(model: FreeTierSubject): boolean {
  if (typeof model.freeTier === "boolean") return model.freeTier
  if (isLocalNoBillProvider(model.providerId)) return false

  const mid = model.id.trim().toLowerCase()
  if (!mid) return false
  if (mid.endsWith("-free")) return true
  if (mid === "big-pickle" || mid.endsWith("/big-pickle")) return true

  const cost = model.cost
  if (!cost) return false
  const input = Number(cost.input ?? NaN)
  const output = Number(cost.output ?? NaN)
  if (!Number.isFinite(input) || !Number.isFinite(output)) return false
  return input === 0 && output === 0
}

/** Never-tested free-tier row (dedicated badge, not mixed with Unknown). */
export function isUntestedFreeTier(model: {
  freeTier?: boolean
  status: string
  errorDetails?: string
}): boolean {
  return Boolean(model.freeTier) && model.status === "unknown" && !model.errorDetails?.trim()
}
