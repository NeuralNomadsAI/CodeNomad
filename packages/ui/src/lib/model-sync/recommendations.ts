/**
 * Local remediation text for a model's last test result (pure, no Solid/DOM).
 *
 * The details dialog uses this when the server result is not at hand, so the
 * dialog stays useful after a reload. Keyed by the error class the row falls in.
 */

import { errorTypeOf } from "./error-type"
import { statusKind, type SyncedModelRow } from "./filter-models"

const USAGE_LIMIT = [
  "The daily/weekly/monthly allowance for this key or plan is used up. Wait for the limit to reset, upgrade the plan, or switch to another key or provider.",
]

const FREE_TIER = [
  "This is a free-tier / zero-price model. Free allowance is separate from paid Console credits — exhausting *-free models does not mean your paid balance is empty. Wait for the free allowance to reset, use a paid model id, or optionally subscribe to OpenCode Go. Bulk “Test all” skips free-tier rows; use Test Model on a single row if you need to probe one.",
]

const DESKTOP_ONLY = [
  "The provider only serves this model through its own desktop app, so it cannot be called from here. Use it in that app, or remove it from the model list.",
]

const EMBEDDING = [
  "This is an embedding model: it cannot answer chat prompts, so the model picker does not offer it for chat. Remove it from the model list if you do not use it for embeddings.",
]

const BY_STATUS_KIND: Record<string, string[]> = {
  key: [
    "Create or copy an API key in the provider console, then set it via the provider environment variable, provider.<id>.options.apiKey in opencode.json, or `opencode auth login`.",
  ],
  insufficient_funds: [
    "The provider account has no usable credits or quota. Top up or switch to a key with access to this model.",
  ],
  timeout: [
    "The provider did not answer within the timeout. For local providers verify the server is running (e.g. `ollama serve`), then raise the timeout and test again.",
  ],
  other: ["The result was inconclusive. Test again later; check the provider status page for outages."],
  // Rows only reach the dialog while they stay in the list: removed models
  // drop out of the table, so an error row is never one that was auto-removed.
  error: [
    "The provider rejected this model or the test failed with a definite error. The model stays in the list until you remove it — test again first if the failure may be transient.",
  ],
}

export function localRecommendations(
  model: Pick<SyncedModelRow, "status" | "errorDetails" | "freeTier">,
): string[] {
  const special = errorTypeOf(model)
  if (special === "free_tier") return FREE_TIER
  if (special === "usage_limit") return USAGE_LIMIT
  if (special === "desktop_only") return DESKTOP_ONLY
  if (/embedding model/i.test(model.errorDetails ?? "")) return EMBEDDING
  return BY_STATUS_KIND[statusKind(model)] ?? []
}
