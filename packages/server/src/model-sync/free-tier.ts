/**
 * Zero-price / free-allowance models (OpenCode *-free, big-pickle, etc.).
 *
 * Local no-bill providers (Ollama, Ornith, MLX) also report cost 0/0 — they must
 * NOT be tagged freeTier, or bulk verification would skip every local model.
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
  // Live Ollama tags sometimes appear under ollama-* provider ids.
  return id.startsWith("ollama-") && id !== "ollama-cloud"
}

export type FreeTierSubject = {
  providerId: string
  id: string
  cost?: { input?: number; output?: number } | null
}

/**
 * True for cloud models that are free-allowance / zero-price on the catalog
 * (OpenCode free tier), not for local runtimes that always advertise 0/0.
 */
export function isFreeTierModel(model: FreeTierSubject): boolean {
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

/** Stamp `freeTier` on every synced model (idempotent). */
export function annotateFreeTier<T extends FreeTierSubject>(models: T[]): Array<T & { freeTier: boolean }> {
  return models.map((m) => ({ ...m, freeTier: isFreeTierModel(m) }))
}
