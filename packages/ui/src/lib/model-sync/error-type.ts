/**
 * Error-type classification for the Model Sync table (pure, no Solid/DOM).
 *
 * The server's `classifyError` (packages/server/src/model-sync/tester.ts)
 * prefixes `errorDetails` with the failure class, so the type can be derived
 * from the cached row without any extra server field. Rows with no
 * `errorDetails` and a non-failing status have no error type (`null`).
 */

export const ERROR_TYPES = [
  "no_key",
  "auth",
  "free_tier",
  "usage_limit",
  "desktop_only",
  "billing",
  "rate_limited",
  "timeout",
  "server",
  "network",
  "not_found",
  "batch_only",
  "privacy",
  "byok",
  "other",
] as const

export type ErrorType = (typeof ERROR_TYPES)[number]

/** Ordered (prefix → type) table; first match wins. Mirrors `classifyError` details prefixes. */
const PREFIX_RULES: ReadonlyArray<[RegExp, ErrorType]> = [
  [/^No API key/i, "no_key"],
  [/^Authentication error/i, "auth"],
  // OpenCode free-allowance before generic period limits / billing.
  [/^Usage limit reached \(OpenCode free tier\)/i, "free_tier"],
  [/^Usage limit reached/i, "usage_limit"],
  [/^Desktop app only/i, "desktop_only"],
  [/^Rate limited/i, "rate_limited"],
  [/^Timeout/i, "timeout"],
  [/^Server error/i, "server"],
  [/^Network error/i, "network"],
  [/^Batch-only/i, "batch_only"],
  [/^Blocked by your provider privacy/i, "privacy"],
  [/^Needs your own provider key/i, "byok"],
  [/^Model (not found|retired|no longer available)/i, "not_found"],
]

export interface ErrorTypeSubject {
  status: string
  errorDetails?: string
  /** Synced zero-price cloud model; never-tested free-tier rows use this. */
  freeTier?: boolean
}

/**
 * The failure class of a row, or `null` when it has none (available, testing,
 * or never tested). `insufficient_funds` is "billing" unless the details say
 * OpenCode free tier (`free_tier`). Untested free-tier catalog rows also map
 * to `free_tier` so they are not mixed with Unknown.
 */
export function errorTypeOf(row: ErrorTypeSubject): ErrorType | null {
  if (row.status === "available" || row.status === "testing") return null
  const details = row.errorDetails?.trim()
  // Prefix first: a "Usage limit reached" row also has status insufficient_funds.
  if (details) {
    for (const [pattern, type] of PREFIX_RULES) {
      if (pattern.test(details)) return type
    }
  }
  if (row.status === "insufficient_funds") return "billing"
  if (row.freeTier && row.status === "unknown" && !details) return "free_tier"
  if (!details) return row.status === "error" ? "other" : null
  return "other"
}

/** i18n key for each error type's label (values live in every locale file). */
export const ERROR_TYPE_LABEL_KEYS: Record<ErrorType, string> = {
  no_key: "settings.section.modelSync.errorType.noKey",
  auth: "settings.section.modelSync.errorType.auth",
  free_tier: "settings.section.modelSync.errorType.freeTier",
  usage_limit: "settings.section.modelSync.errorType.usageLimit",
  desktop_only: "settings.section.modelSync.errorType.desktopOnly",
  billing: "settings.section.modelSync.errorType.billing",
  rate_limited: "settings.section.modelSync.errorType.rateLimited",
  timeout: "settings.section.modelSync.errorType.timeout",
  server: "settings.section.modelSync.errorType.server",
  network: "settings.section.modelSync.errorType.network",
  not_found: "settings.section.modelSync.errorType.notFound",
  batch_only: "settings.section.modelSync.errorType.batchOnly",
  privacy: "settings.section.modelSync.errorType.privacy",
  byok: "settings.section.modelSync.errorType.byok",
  other: "settings.section.modelSync.errorType.other",
}

/** Count rows per error type, in canonical order, omitting types with no rows. */
export function errorTypeCounts(rows: readonly ErrorTypeSubject[]): Array<{ value: ErrorType; count: number }> {
  const counts = new Map<ErrorType, number>()
  for (const row of rows) {
    const type = errorTypeOf(row)
    if (type) counts.set(type, (counts.get(type) ?? 0) + 1)
  }
  return ERROR_TYPES.filter((type) => counts.has(type)).map((value) => ({ value, count: counts.get(value)! }))
}

/** Row statuses offered by the status facet, in table order. */
export const STATUS_FACETS = ["available", "free_tier", "insufficient_funds", "error", "unknown", "testing"] as const
export type StatusFacet = (typeof STATUS_FACETS)[number]

export const STATUS_FACET_LABEL_KEYS: Record<StatusFacet, string> = {
  available: "settings.section.modelSync.status.available",
  free_tier: "settings.section.modelSync.status.freeTier",
  insufficient_funds: "settings.section.modelSync.status.insufficientFunds",
  error: "settings.section.modelSync.status.error",
  unknown: "settings.section.modelSync.status.unknown",
  testing: "settings.section.modelSync.status.testing",
}

/**
 * Facet key for chips/filters: free-tier catalog (and free-tier limit hits)
 * use `free_tier` instead of raw `unknown` / `insufficient_funds`.
 */
export function statusFacetOf(row: ErrorTypeSubject): string {
  if (errorTypeOf(row) === "free_tier") return "free_tier"
  return row.status
}

/** Count rows per display status facet, in canonical order. */
export function statusCounts(
  rows: ReadonlyArray<ErrorTypeSubject>,
): Array<{ value: StatusFacet; count: number }> {
  const counts = new Map<string, number>()
  for (const row of rows) {
    const key = statusFacetOf(row)
    counts.set(key, (counts.get(key) ?? 0) + 1)
  }
  return STATUS_FACETS.filter((status) => counts.has(status)).map((value) => ({ value, count: counts.get(value)! }))
}
