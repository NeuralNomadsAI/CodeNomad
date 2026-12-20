import type { ModelStatus } from "../../../ui/src/types/session"

/**
 * True only when the provider says the model itself doesn't exist (410, or a
 * 404 that says not found / deprecated). OpenRouter also answers 404 for
 * models that exist but are blocked by account settings (privacy/ZDR, BYOK)
 * or are batch-only; those must not be removed.
 */
export function isGoneResponse(httpStatus: number, message: string): boolean {
  if (httpStatus === 410) return true
  if (httpStatus !== 404) return false
  const lower = message.toLowerCase()
  if (/guardrail|data policy|zdr|privacy|byok|endpoint/.test(lower)) return false
  return /not found|does not exist|deprecated|no longer|retired|decommission/.test(lower)
}

const MODEL_UNAVAILABLE =
  /model[^.\n]{0,60}\bnot supported|not supported (for|by|on) (this |the )?model|unsupported model|does not support this model|model[^.\n]{0,30}\b(unavailable|not available)|no longer available/i

/** True when an auth failure says the key itself is wrong (not a model-level 403 or a missing key). */
export function isKeyRejection(details: string | undefined): boolean {
  if (!details || !/^authentication error/i.test(details)) return false
  const message = details.replace(/^authentication error:\s*/i, "")
  if (/\bmissing\b|\bno api key\b/i.test(message)) return false
  return /invalid[ _-]?credential|invalid[ _-]?(x-)?api[ _-]?key|incorrect api key|unauthorized|\b401\b|invalid[ _-]?token|expired/i.test(message)
}

/**
 * Only definite answers about the model make it unselectable: "error" (not
 * found, retired, batch-only, blocked, BYOK) and "insufficient_funds". A
 * missing or rejected key, a timeout, a rate limit or a server/network error
 * says nothing about the model, so those stay "unknown" with the reason in
 * errorDetails. "error" hides a model from the picker and drops it from
 * favourites, so a test run without keys must not produce it.
 */
/**
 * The provider says a daily/weekly/monthly allowance is used up ("daily limit
 * reached", "monthly quota exceeded", 429 "…per day…"). Different from a
 * transient rate limit: it stays blocked until the period resets. Requires an
 * explicit period word so a bare "quota exceeded" keeps its billing meaning.
 */
const PERIOD_LIMIT_PATTERNS: readonly RegExp[] = [
  /\b(daily|weekly|monthly)\s+(usage\s+|request\s+|token\s+|message\s+|free\s+)?(limit|quota|cap|allowance|allocation)\b/i,
  /\b(limit|quota|cap|allowance)\b[^.]{0,40}\b(per|for the|this)\s+(day|week|month)\b/i,
  /\b(reached|exceeded|exhausted|used up|hit)\b[^.]{0,40}\b(daily|weekly|monthly)\b/i,
  /\b(daily|weekly|monthly)\b[^.]{0,40}\b(reached|exceeded|exhausted|used up|depleted)\b/i,
]

/**
 * The model exists but the provider only serves it through its own desktop
 * app / first-party client (OAuth "only authorized for use with Claude Code",
 * "only available in the desktop app"), so API calls from here can never work.
 */
const DESKTOP_ONLY_PATTERNS: readonly RegExp[] = [
  /\bonly\s+(be\s+)?(authori[sz]ed|available|supported|permitted|allowed|accessible|usable|works?)\b[^.]{0,60}\b(desktop|native app|official (app|client)|claude code|codex|cli)\b/i,
  /\b(desktop|native)\s+(app|application|client)\b[^.]{0,40}\b(only|required)\b/i,
  /\b(requires?|use)\s+(the\s+)?(official\s+)?(desktop|native)\s+(app|application|client)\b/i,
  /\bnot\s+(available|supported)\s+(via|through|in|over)\s+(the\s+)?api\b/i,
]

/** Which period an allowance message refers to, for the details prefix. */
function limitPeriod(message: string): string {
  const match = message.match(/\b(daily|weekly|monthly|day|week|month)\b/i)
  const word = match?.[1]?.toLowerCase() ?? "usage"
  return ({ day: "daily", week: "weekly", month: "monthly" } as Record<string, string>)[word] ?? word
}

export function classifyError(error: unknown): { status: ModelStatus; details: string; unsupported?: boolean } {
  const message = error instanceof Error ? error.message : String(error)
  const lower = message.toLowerCase()

  // Desktop-app-only models: usable only inside the provider's own client.
  // Kept (not `unsupported`) so the user can see and bulk-remove them.
  if (DESKTOP_ONLY_PATTERNS.some((pattern) => pattern.test(message))) {
    return { status: "error", details: `Desktop app only: ${message}` }
  }

  // Daily/weekly/monthly allowance exhausted: blocked until the period resets.
  if (PERIOD_LIMIT_PATTERNS.some((pattern) => pattern.test(message))) {
    return { status: "insufficient_funds", details: `Usage limit reached (${limitPeriod(message)}): ${message}` }
  }

  // OpenCode free-tier models (price $0 on /models) share a separate allowance from
  // Console paid inference. Hitting it returns 429 FreeUsageLimitError even when
  // paid balance has credits — prefix so UI maps to usage_limit, not billing.
  if (lower.includes("free usage limit") || lower.includes("freeusagelimiterror")) {
    return {
      status: "insufficient_funds",
      details: `Usage limit reached (OpenCode free tier): ${message}`,
    }
  }

  // Insufficient funds / billing errors
  if (
    lower.includes("insufficient") ||
    lower.includes("billing") ||
    lower.includes("quota exceeded") ||
    lower.includes("credit") ||
    lower.includes("balance") ||
    lower.includes("payment") ||
    lower.includes("402") ||
    lower.includes("insufficient_funds") ||
    lower.includes("your balance is empty")
  ) {
    return { status: "insufficient_funds", details: message }
  }
  
  // Provider-side capacity ("This model is currently experiencing high demand.
  // Spikes in demand are usually temporary."): the model exists and works, the
  // provider is just full right now. Unverified, never a model error.
  if (/high demand|overloaded|at capacity/i.test(message)) {
    return { status: "unknown", details: `Server error: provider is busy (${message})` }
  }

  // Rate limited
  if (
    lower.includes("rate limit") ||
    lower.includes("429") ||
    lower.includes("too many requests") ||
    lower.includes("throttle")
  ) {
    return { status: "unknown", details: `Rate limited: ${message}` }
  }
  
  // Exists, but only for batch jobs (OpenRouter ":batch" variants). The model
  // can never be tested or used for chat here, so it is unsupported.
  if (lower.includes("cannot be used with the chat/completions endpoint")) {
    return { status: "error", details: `Batch-only model, not usable for chat: ${message}`, unsupported: true }
  }

  // Exists, but excluded by the account's privacy / data-policy settings.
  if (lower.includes("guardrail") || lower.includes("data policy") || lower.includes("zdr")) {
    return { status: "error", details: `Blocked by your provider privacy settings: ${message}`, unsupported: true }
  }

  // Exists, but needs the user's own upstream key.
  if (lower.includes("byok")) {
    return { status: "error", details: `Needs your own provider key (BYOK): ${message}`, unsupported: true }
  }

  // Version-group aliases (OpenRouter "~latest") whose whole group has no live
  // endpoints: nothing can route to the model right now. Definite for the
  // moment but possibly transient, so flag it — never auto-remove it.
  if (/no endpoints available/i.test(message) && /(version group|~latest|alias)/i.test(message)) {
    return { status: "error", details: `Model unavailable: no live endpoints for this model's version group: ${message}` }
  }

  // A specific upstream endpoint is down ("Upstream request failed: Endpoint is
  // unavailable."). That says nothing about the model — it can come back — so it
  // is unverified, not a model error, and is never auto-removed.
  if (/\bendpoint (is )?unavailable\b/i.test(message)) {
    return { status: "unknown", details: `Server error: ${message}` }
  }

  // The provider answers for the model but says it cannot serve it:
  // "Upstream request failed: Model is unavailable.", "model X is not supported",
  // "no longer available". A bare "503 Service Unavailable" is not about the model.
  if (MODEL_UNAVAILABLE.test(message)) {
    return { status: "error", details: `Model unavailable or not supported: ${message}`, unsupported: true }
  }

  // Model retired by the provider
  if (lower.includes("410") || lower.includes("gone")) {
    return { status: "error", details: `Model retired: ${message}`, unsupported: true }
  }

  // Model not found
  if (
    lower.includes("not found") ||
    lower.includes("does not exist") ||
    lower.includes("404") ||
    lower.includes("model_not_found") ||
    lower.includes("invalid model")
  ) {
    return { status: "error", details: `Model not found: ${message}`, unsupported: true }
  }
  
  // Auth errors
  if (
    lower.includes("unauthorized") ||
    lower.includes("401") ||
    lower.includes("403") ||
    lower.includes("invalid key") ||
    lower.includes("authentication") ||
    lower.includes("api key") ||
    // OpenRouter's 401 body when no key is sent; OpenCode's 401 body for a wrong key
    lower.includes("credential") ||
    // Anthropic's 401 body when no key is sent
    lower.includes("header is required")
  ) {
    return { status: "unknown", details: `Authentication error: ${message}` }
  }
  
  // Timeout (an AbortController abort surfaces as "The operation was aborted.")
  if (
    lower.includes("timeout") ||
    lower.includes("timed out") ||
    lower.includes("etimedout") ||
    lower.includes("aborted")
  ) {
    return { status: "unknown", details: `Timeout: ${message}` }
  }
  
  // Server errors
  if (
    lower.includes("500") ||
    lower.includes("502") ||
    lower.includes("503") ||
    lower.includes("504") ||
    lower.includes("server error") ||
    lower.includes("internal error")
  ) {
    return { status: "unknown", details: `Server error: ${message}` }
  }
  
  // Network errors
  if (
    lower.includes("network") ||
    lower.includes("econnrefused") ||
    lower.includes("enotfound") ||
    lower.includes("fetch failed") ||
    lower.includes("unable to connect")
  ) {
    return { status: "unknown", details: `Network error: ${message}` }
  }
  
  // Unknown error
  return { status: "error", details: message }
}
