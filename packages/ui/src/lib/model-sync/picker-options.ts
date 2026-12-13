/**
 * Pure picker-option helpers for the CodeNomad sidebar model picker
 * (SCR-2026-12-04-001, TASK T7/T8).
 *
 * Dependency-free: no Solid, no fetch, no clock reads at import time. `now`
 * and translations are injected so every decision is deterministic and
 * unit-testable with the existing `node:test` runner (D-7 — no component
 * harness). This module never deletes or mutates a model; it only decides
 * which models are offered and which are shown in the read-only disclosure.
 *
 * Invariants (architecture §2/§5):
 *  - `blocking()` from T1 is the only gate; legacy `ModelStatus` is a bridge
 *    for rows with no fresh availability record, never a second gate.
 *  - All ordering uses numeric `limit.context` — the "1M"/"128K" display
 *    string in `filter-models.ts` is never parsed.
 *  - A model past its `availableAt` stays hidden until a sync confirms
 *    recovery; the 30 s tick only refreshes countdown text.
 */

import type { AvailabilityReason, ModelAvailability, ModelStatus } from '../../types/session'
import { availabilityFromLegacy, blocking } from './availability'
import { isSlowOrTransientProbeFailure } from './inconclusive-probe'

export type Translate = (key: string, params?: Record<string, unknown>) => string

/** Structural slice of `Model` that the picker needs. `FlatModel` satisfies it. */
export interface PickerModelLike {
  id: string
  name: string
  providerId: string
  status?: ModelStatus
  errorDetails?: string
  availability?: ModelAvailability
  verifiedAt?: number
  installedLocally?: boolean
  /** SCR-2026-12-08-002: the user soft-disabled this model (reversible, persisted server-side). */
  deactivated?: boolean
  limit?: { context?: number }
  providerName?: string
}

export interface PickerGroupLike<M extends PickerModelLike> {
  providerId: string
  models: M[]
}

/** Same tie-break the picker used before D-3; kept here so helpers and view share it. */
export const compareIds = (left: string, right: string): number =>
  left.localeCompare(right, undefined, { sensitivity: "base" })

/**
 * The availability record the picker gates on. A fresh record always wins;
 * legacy rows (no record yet) are bridged without changing their status
 * literals (architecture §2 invariants 6/7).
 */
export function pickerAvailability(model: PickerModelLike, checkedAt = 0): ModelAvailability {
  return model.availability ?? availabilityFromLegacy(model, checkedAt)
}

/** The single picker gate: true means the model is absent from options. */
export function isUnavailableForPicker(model: PickerModelLike, checkedAt = 0): boolean {
  return blocking(pickerAvailability(model, checkedAt))
}

/**
 * The deactivation gate (SCR-2026-12-08-002, D-3): a model the user quieted
 * is absent from the picker regardless of its availability — an
 * available-but-deactivated model stays hidden (MS-AC-13). Independent of
 * the availability gate above and of the removed-models filter, which the
 * provider fetch applies upstream (`session-api.ts` / `fetchProviders`);
 * a model is offered only when NOT removed AND NOT deactivated AND it
 * passes availability. Setting this flag requires no rebuild of the cache:
 * the server persists the set and the picker refetches on toggle.
 */
export function isDeactivatedForPicker(model: Pick<PickerModelLike, 'deactivated'>): boolean {
  return model.deactivated === true
}

/** The server's marker for an embedding model, which cannot answer a chat prompt. */
const EMBEDDING_ONLY = /embedding model/i

/**
 * The picker offers a model only after a model test got a reply that
 * acknowledged the test prompt (`verifiedAt`, set by the server). Untested,
 * unverifiable and failed models are left out: a model that merely exists in a
 * provider list proves nothing about whether it answers.
 *
 * Exceptions:
 *  - A model the local Ollama server reports as installed (`installedLocally`)
 *    is offered without a test. It costs nothing to call, so a missing or failed
 *    test must not hide it. Embedding models stay out, since they cannot chat.
 *  - A timeout, network error or rate limit alone must not hide a model: local
 *    warm-up and transient delays are not evidence it cannot answer.
 */
export function isVerifiedForPicker(
  model: Pick<PickerModelLike, 'status' | 'verifiedAt' | 'installedLocally' | 'errorDetails'>,
): boolean {
  if (model.installedLocally) return !EMBEDDING_ONLY.test(model.errorDetails ?? '')
  if (model.status === 'available' && typeof model.verifiedAt === 'number' && model.verifiedAt > 0) return true
  return model.status === 'unknown' && isSlowOrTransientProbeFailure(model.errorDetails)
}

/**
 * Recovery gate (AV-AC-7). Crossing `availableAt` never un-hides a model:
 * only a confirmed sync that clears the blocking record does. `confirmedAvailable`
 * is the sync outcome, never a clock reading.
 */
export function remainsHiddenAfterWait(
  model: PickerModelLike,
  _now: number,
  confirmedAvailable: boolean,
): boolean {
  return isUnavailableForPicker(model) && !confirmedAvailable
}

/** Numeric context only. Never parses display strings such as "1M" or "128K". */
export function contextLimit(model: { limit?: { context?: number } }): number | null {
  const value = model.limit?.context
  return typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : null
}

/** Models by context descending; no-context last; deterministic compareIds ties. */
export function compareModelsByContext(left: PickerModelLike, right: PickerModelLike): number {
  const leftContext = contextLimit(left)
  const rightContext = contextLimit(right)
  if (leftContext !== rightContext) {
    if (leftContext === null) return 1
    if (rightContext === null) return -1
    return rightContext - leftContext
  }
  const byName = compareIds(left.name, right.name)
  if (byName !== 0) return byName
  const byId = compareIds(left.id, right.id)
  if (byId !== 0) return byId
  return compareIds(left.providerId, right.providerId)
}

export function sortModelsByContext<T extends PickerModelLike>(models: readonly T[]): T[] {
  return [...models].sort(compareModelsByContext)
}

/** A provider's rank is the largest numeric context among its models. */
export function largestContext<M extends PickerModelLike>(group: PickerGroupLike<M>): number | null {
  let largest: number | null = null
  for (const model of group.models) {
    const context = contextLimit(model)
    if (context !== null && (largest === null || context > largest)) largest = context
  }
  return largest
}

/** Provider groups by largest model context descending; no-context last. */
export function compareProviderGroupsByContext<M extends PickerModelLike>(
  left: PickerGroupLike<M>,
  right: PickerGroupLike<M>,
): number {
  const leftContext = largestContext(left)
  const rightContext = largestContext(right)
  if (leftContext !== rightContext) {
    if (leftContext === null) return 1
    if (rightContext === null) return -1
    return rightContext - leftContext
  }
  return compareIds(left.providerId, right.providerId)
}

export function sortProviderGroupsByContext<T extends PickerGroupLike<M>, M extends PickerModelLike>(
  groups: readonly T[],
): T[] {
  return [...groups].sort((left, right) => compareProviderGroupsByContext(left, right))
}

/** One read-only disclosure row for each hidden model, in D-3 order. */
export interface UnavailableEntry {
  key: string
  providerId: string
  modelId: string
  name: string
  providerName: string
  reason: AvailabilityReason
  availableAt: number | null
  remainingCredits: number | null
}

export function unavailableEntries(models: readonly PickerModelLike[], checkedAt = 0): UnavailableEntry[] {
  return sortModelsByContext(models.filter((model) => isUnavailableForPicker(model, checkedAt))).map((model) => {
    const availability = pickerAvailability(model, checkedAt)
    return {
      key: `${model.providerId}/${model.id}`,
      providerId: model.providerId,
      modelId: model.id,
      name: model.name,
      providerName: model.providerName ?? model.providerId,
      reason: availability.reason,
      availableAt: availability.availableAt,
      remainingCredits: availability.remainingCredits,
    }
  })
}

export const UNAVAILABLE_REASON_KEYS: Record<Exclude<AvailabilityReason, null>, string> = {
  rate_limited: 'modelSelector.unavailable.reason.rateLimited',
  insufficient_funds: 'modelSelector.unavailable.reason.insufficientFunds',
  quota_exhausted: 'modelSelector.unavailable.reason.quotaExhausted',
  out_of_credits: 'modelSelector.unavailable.reason.creditsExhausted',
  error: 'modelSelector.unavailable.reason.error',
}

export function unavailableReasonKey(reason: AvailabilityReason): string | null {
  return reason === null ? null : UNAVAILABLE_REASON_KEYS[reason]
}

export const DISCLOSURE_KEYS = {
  one: 'modelSelector.unavailable.disclosure.one',
  other: 'modelSelector.unavailable.disclosure.other',
  row: 'modelSelector.unavailable.row',
  creditsRemaining: 'modelSelector.unavailable.creditsRemaining',
} as const

/** Separate plural keys — no ICU/messageformat in this i18n layer. */
export function disclosureKey(count: number): string {
  return count === 1 ? DISCLOSURE_KEYS.one : DISCLOSURE_KEYS.other
}

export type WaitBucket = 'seconds' | 'minutes' | 'hours' | 'unknown'

export const WAIT_KEYS: Record<WaitBucket, string> = {
  seconds: 'modelSelector.wait.seconds',
  minutes: 'modelSelector.wait.minutes',
  hours: 'modelSelector.wait.hours',
  unknown: 'modelSelector.wait.unknown',
}

/** Remaining-time bucket. Past-due and absent times are always `unknown`. */
export function waitBucket(availableAt: number | null, now: number): WaitBucket {
  if (availableAt === null || !Number.isFinite(availableAt)) return 'unknown'
  const remaining = availableAt - now
  if (!Number.isFinite(remaining) || remaining <= 0) return 'unknown'
  if (remaining < 60_000) return 'seconds'
  if (remaining < 3_600_000) return 'minutes'
  if (remaining < 86_400_000) return 'hours'
  return 'unknown'
}

export interface WaitFormat {
  bucket: WaitBucket
  key: string
  params: Record<string, number>
}

/**
 * Pure formatter: returns the translation key and its numeric params. The
 * caller applies `t()`. Never emits a negative or `0s` countdown.
 */
export function formatWait(availableAt: number | null, now: number): WaitFormat {
  const bucket = waitBucket(availableAt, now)
  const remaining = Math.max(0, (availableAt ?? now) - now)
  if (bucket === 'seconds') {
    return { bucket, key: WAIT_KEYS.seconds, params: { seconds: Math.max(1, Math.ceil(remaining / 1000)) } }
  }
  if (bucket === 'minutes') {
    return {
      bucket,
      key: WAIT_KEYS.minutes,
      params: {
        minutes: Math.floor(remaining / 60_000),
        // Clamp sub-second remainders to 1: the SCR forbids rendering a
        // `0s` countdown, and a one-second over-estimate is harmless.
        seconds: Math.max(1, Math.floor((remaining % 60_000) / 1000)),
      },
    }
  }
  if (bucket === 'hours') {
    return {
      bucket,
      key: WAIT_KEYS.hours,
      params: {
        hours: Math.floor(remaining / 3_600_000),
        minutes: Math.floor((remaining % 3_600_000) / 60_000),
      },
    }
  }
  return { bucket: 'unknown', key: WAIT_KEYS.unknown, params: {} }
}

export interface SwitchTarget {
  providerId: string
  modelId: string
}

export interface SwitchNotice {
  key: string
  params: Record<string, string>
}

export type AutoSwitchResult =
  | { kind: 'switch'; to: SwitchTarget; transitionKey: string; notice: SwitchNotice }
  | { kind: 'no-available'; transitionKey: string; notice: SwitchNotice }
  | { kind: 'none' }

/**
 * Auto-switch decision (D-4/D-8) for the interactive picker's current model.
 * The caller stores `transitionKey` after acting; repeating the same sync then
 * returns `none`, so `onModelChange` fires at most once per transition.
 *
 * The wait text for the notice is formatted by the injected callback (which
 * calls `t()`), keeping this helper free of i18n imports.
 */
export function resolveAutoSwitch(
  current: SwitchTarget,
  models: readonly PickerModelLike[],
  now: number,
  lastTransitionKey: string | null,
  formatWaitText: (availableAt: number | null, now: number) => string,
): AutoSwitchResult {
  const currentModel = models.find(
    (model) => model.providerId === current.providerId && model.id === current.modelId,
  )
  if (!currentModel || !isUnavailableForPicker(currentModel, now)) return { kind: 'none' }

  const availability = pickerAvailability(currentModel, now)
  const selectable = sortModelsByContext(models.filter((model) => !isUnavailableForPicker(model, now)))
  // Include the selectable set in the transition key: after a no-available
  // state, a model recovering on the next sync must be re-evaluated even if
  // the current model's own blocking record (and checkedAt) did not change.
  const selectableKeys = selectable.map((model) => `${model.providerId}/${model.id}`).join(',')
  const transitionKey = `${current.providerId}/${current.modelId}|${availability.availableAt ?? 'none'}|${availability.checkedAt}|${selectableKeys}`
  if (transitionKey === lastTransitionKey) return { kind: 'none' }

  if (selectable.length === 0) {
    return {
      kind: 'no-available',
      transitionKey,
      notice: { key: 'modelSelector.noAvailable', params: {} },
    }
  }

  // Prefer a model that has passed a prompt test; fall back to any selectable one.
  const replacement = selectable.find((model) => isVerifiedForPicker(model)) ?? selectable[0]
  const wait =
    waitBucket(availability.availableAt, now) === 'unknown'
      ? ''
      : formatWaitText(availability.availableAt, now)
  return {
    kind: 'switch',
    to: { providerId: replacement.providerId, modelId: replacement.id },
    transitionKey,
    notice: {
      key: wait ? 'modelSelector.autoSwitched' : 'modelSelector.autoSwitched.noWait',
      params: { model: currentModel.name, replacement: replacement.name, wait },
    },
  }
}
