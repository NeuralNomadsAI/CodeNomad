import type { ModelStatus } from "../../../ui/src/types/session"
import { PROVIDER_KEY_ENV } from "./tester-provider-settings"

/**
 * Where the user can go to fix each failure class, per provider. Keys are
 * failure-class ids used by buildRecommendations; values are doc/console URLs
 * plus concrete steps. Unknown providers fall back to the provider-agnostic
 * "openrouter" entry (most synced models route through it) when present.
 */
const RECOMMENDATION_DOCS: Record<string, { url: string; label: string }> = {
  openrouter: { url: "https://openrouter.ai/settings/keys", label: "OpenRouter keys" },
  anthropic: { url: "https://console.anthropic.com/settings/keys", label: "Anthropic keys" },
  google: { url: "https://aistudio.google.com/apikey", label: "Google AI Studio keys" },
  openai: { url: "https://platform.openai.com/api-keys", label: "OpenAI keys" },
  nvidia: { url: "https://build.nvidia.com/settings/api-keys", label: "NVIDIA NIM keys" },
  nous: { url: "https://inference-api.nousresearch.com/", label: "Nous Research Inference API" },
  "opencode-go": { url: "https://opencode.ai/docs/go/", label: "OpenCode Go docs" },
  opencode: { url: "https://opencode.ai/docs/console/models/", label: "OpenCode docs" },
  ollama: { url: "https://github.com/ollama/ollama/blob/main/docs/faq.md", label: "Ollama FAQ" },
}

/**
 * Concrete, user-facing remediation steps for a non-available test result.
 * `details` is the classified errorDetails string; `httpStatus` is the raw
 * response status when the provider answered with one.
 */
export function buildRecommendations(
  providerId: string,
  status: ModelStatus,
  details: string | undefined,
  httpStatus?: number,
): string[] {
  const lower = (details ?? "").toLowerCase()
  const out: string[] = []
  const keyDocs = RECOMMENDATION_DOCS[providerId]
  const keyEnv = PROVIDER_KEY_ENV[providerId] ?? []

  if (status === "unknown" && lower.startsWith("no api key")) {
    if (keyDocs) out.push(`Create or copy an API key at ${keyDocs.label}: ${keyDocs.url}`)
    if (keyEnv.length > 0) out.push(`Set ${keyEnv.join(" or ")} in the server environment, or add provider.${providerId}.options.apiKey to opencode.json, or run \`opencode auth login\`.`)
  } else if (status === "unknown" && lower.startsWith("authentication error")) {
    out.push("The provider rejected the stored credentials. Re-run `opencode auth login` or refresh the API key, then test again.")
    if (keyDocs) out.push(`Manage keys at ${keyDocs.label}: ${keyDocs.url}`)
  } else if (status === "unknown" && lower.startsWith("timeout")) {
    if (providerId === "google" && lower.includes("generatecontent")) {
      out.push(
        "Google listed this model but generateContent never returned a response. That is often a provider-side hang on newer Gemini Flash tiers, not a wrong API key. Try gemini-3.5-flash-lite or gemini-3-flash-preview, check AI Studio rate limits / billing, or route this model through OpenRouter instead of the direct Google provider.",
      )
      out.push("See https://aistudio.google.com/docs/rate-limits and retry later if the model was recently released.")
    } else if (providerId === "ollama") {
      out.push(
        "The provider did not answer within the timeout. Verify Ollama is running (`ollama serve`), then raise OLLAMA_TEST_TIMEOUT_MS or the test request timeoutMs.",
      )
    } else {
      out.push(
        "The provider did not answer within the timeout. For local providers verify the server is running (e.g. `ollama serve`), then raise the timeout and test again.",
      )
    }
  } else if (status === "unknown" && lower.startsWith("rate limited")) {
    out.push("Rate limited — wait for the window to pass and test again. Check usage/billing dashboards for quota.")
  } else if (status === "unknown" && lower.startsWith("server error")) {
    out.push("The provider returned a 5xx server error. Retry later; if it persists check the provider status page.")
  } else if (status === "unknown" && lower.startsWith("network error")) {
    out.push("Network unreachable. Verify connectivity and the provider base URL, then test again.")
  } else if (status === "unknown" && lower.includes("embedding model")) {
    out.push("This is an embedding model: it cannot answer chat prompts, so the model picker does not offer it for chat. Remove it from the model list if you do not use it for embeddings.")
  } else if (status === "insufficient_funds" && lower.startsWith("usage limit reached")) {
    if (lower.includes("opencode free tier")) {
      out.push(
        "OpenCode free-tier models (zero price on the inference API — names ending in \"-free\", big-pickle, etc.) use a separate allowance from Console paid inference. Your paid balance can be fine while every free-tier model fails with this message.",
      )
      out.push(
        "Wait for the free allowance to reset, pick a paid model on the same OpenCode provider, or use OpenCode Go only if you want that subscription tier — it does not spend Console credits on these free ids.",
      )
    } else {
      out.push("The daily/weekly/monthly allowance for this key or plan is used up. Wait for the limit to reset, upgrade the plan, or switch to another key or provider.")
    }
    if (keyDocs) out.push(`Check usage and limits at ${keyDocs.label}: ${keyDocs.url}`)
  } else if (
    status === "insufficient_funds" &&
    (lower.includes("free usage limit") || lower.includes("freeusagelimit"))
  ) {
    out.push(
      "OpenCode free-tier limit (separate from Console credits). Paid models on the same provider can still test as Available.",
    )
    if (keyDocs) out.push(`See ${keyDocs.label}: ${keyDocs.url}`)
  } else if (status === "error" && lower.startsWith("desktop app only")) {
    out.push("The provider only serves this model through its own desktop app / first-party client, so it cannot be called from here. Use it in that app, or remove it from the model list.")
  } else if (status === "insufficient_funds") {
    if (keyDocs) out.push(`Add credits / update billing at ${keyDocs.label}: ${keyDocs.url}`)
    out.push("The provider account has no usable credits or quota. Top up or switch to a key with access to this model.")
  } else if (status === "error") {
    if (lower.includes("batch-only")) {
      out.push("This model only exists for batch endpoints; it can never be tested or used for chat here. It is removed from the model list.")
    } else if (lower.includes("byok")) {
      out.push("This model requires your own upstream provider key (BYOK) configured in the provider account settings. It is removed from the model list.")
    } else if (lower.includes("privacy settings") || lower.includes("guardrail")) {
      out.push("Your account's privacy/data-policy settings block this model. Adjust them in the provider console, or the model stays removed.")
    } else if (lower.includes("no live endpoints")) {
      out.push("Nothing can route to this model right now: its version group has no live endpoints. This can be temporary — test again later; if it persists, the model family appears retired and you can remove it from the model list.")
    } else if (lower.includes("retired") || lower.includes("not found")) {
      out.push("The provider no longer offers this model. It is removed from the model list; re-sync will not bring it back.")
    }
  }
  if (out.length === 0 && keyDocs) {
    out.push(`See provider troubleshooting: ${keyDocs.label} — ${keyDocs.url}`)
  }
  return out
}
