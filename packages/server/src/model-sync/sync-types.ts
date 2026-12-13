import type { ModelAvailability, ModelCapabilities, ModelStatus } from "../../../ui/src/types/session"

export interface SyncedModel {
  id: string
  name: string
  providerId: string
  limit: { context: number; input: number; output: number }
  cost: { input: number; output: number }
  capabilities: ModelCapabilities
  status: ModelStatus
  lastTested: number
  errorDetails?: string
  source: "config" | "live" | "merged"
  /**
   * API surface the provider serves this model on (`chat-completions`,
   * `messages`, `responses`, ...). Set for the OpenCode endpoints, whose models
   * are each reachable on exactly one API; the tester routes by it.
   */
  apiFormat?: string
  /**
   * When the model's reply to the test prompt last acknowledged it. Set only by
   * a passing model test, cleared by a failing one, kept across re-syncs. The
   * picker offers a model only while this is set.
   */
  verifiedAt?: number
  /**
   * Cloud zero-price / free-allowance model (OpenCode *-free, big-pickle, cost
   * 0/0). Not set for local no-bill providers that always report 0/0. Bulk
   * "Test Models" skips these by default; single/selected Test Model still runs.
   */
  freeTier?: boolean
  /** Canonical gating record. Legacy `status` is mirrored, not re-interpreted. */
  availability?: ModelAvailability
}

export interface ModelSyncResult {
  providerId: string
  providerName: string
  models: SyncedModel[]
  added: number
  removed: number
  updated: number
  errors: string[]
}

export interface ProviderConfig {
  id: string
  name: string
  enabled: boolean
  apiKey?: string
  baseUrl?: string
}
