import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import { availableAvailability, emptyAvailability, unavailableAvailability } from './availability'
import type { PickerModelLike } from './picker-options'
import {
  compareModelsByContext,
  compareProviderGroupsByContext,
  contextLimit,
  disclosureKey,
  formatWait,
  isDeactivatedForPicker,
  isUnavailableForPicker,
  isVerifiedForPicker,
  remainsHiddenAfterWait,
  resolveAutoSwitch,
  sortModelsByContext,
  sortProviderGroupsByContext,
  unavailableEntries,
  unavailableReasonKey,
  waitBucket,
} from './picker-options'

const NOW = 1_800_000_000_000

function model(overrides: Partial<PickerModelLike> & { id: string }): PickerModelLike {
  return { name: overrides.id, providerId: 'p', ...overrides }
}

// ── AV-AC-1 / AV-AC-2: the single gate ─────────────────────────────────────

describe('isUnavailableForPicker (T7 — blocking() is the only gate, AV-AC-1/2)', () => {
  it('excludes every blocking reason from the option set', () => {
    const reasons = ['error', 'insufficient_funds', 'rate_limited', 'quota_exhausted', 'out_of_credits'] as const
    const fixtures = reasons.map((reason) =>
      model({ id: `blocked-${reason}`, availability: unavailableAvailability(reason, 'response_429', NOW) }),
    )
    const selectable = [model({ id: 'ok', availability: availableAvailability(NOW) })]
    const options = [...fixtures, ...selectable].filter((entry) => !isUnavailableForPicker(entry, NOW))
    assert.deepEqual(options.map((entry) => entry.id), ['ok'])
  })

  it('keeps unknown/testing/available with reason null selectable', () => {
    for (const status of ['unknown', 'testing', 'available'] as const) {
      const entry = model({
        id: status,
        status,
        availability: status === 'available' ? availableAvailability(NOW) : emptyAvailability(NOW),
      })
      assert.equal(isUnavailableForPicker(entry, NOW), false, `${status} must be selectable`)
    }
  })

  it('bridges legacy error/insufficient_funds rows with no fresh record', () => {
    assert.equal(isUnavailableForPicker(model({ id: 'legacy-error', status: 'error' }), NOW), true)
    assert.equal(isUnavailableForPicker(model({ id: 'legacy-funds', status: 'insufficient_funds' }), NOW), true)
    assert.equal(isUnavailableForPicker(model({ id: 'legacy-429', errorDetails: 'Rate limited: HTTP 429' }), NOW), true)
    assert.equal(isUnavailableForPicker(model({ id: 'no-data' }), NOW), false)
  })

  it('never treats a fresh no-data record as unavailable', () => {
    const entry = model({ id: 'no-data', status: 'unknown', availability: emptyAvailability(NOW) })
    assert.equal(isUnavailableForPicker(entry, NOW), false)
    assert.equal(entry.availability?.reason, null)
  })
})

// ── AV-AC-3: disclosure dataset, excluded from the option set ───────────────

describe('unavailableEntries (T7/T8 — read-only disclosure, AV-AC-3)', () => {
  it('contains hidden models only, with reason/wait data, in D-3 order', () => {
    const hidden = model({
      id: 'hidden',
      name: 'hidden',
      providerId: 'p-hidden',
      providerName: 'Hidden Provider',
      availability: unavailableAvailability('rate_limited', 'response_429', NOW, { availableAt: NOW + 45_000 }),
    })
    const visible = model({ id: 'visible', name: 'visible', providerId: 'p-visible', availability: availableAvailability(NOW) })
    const entries = unavailableEntries([visible, hidden], NOW)
    assert.deepEqual(entries.map((entry) => entry.key), ['p-hidden/hidden'])
    assert.equal(entries[0].reason, 'rate_limited')
    assert.equal(entries[0].availableAt, NOW + 45_000)
    assert.equal(entries[0].providerName, 'Hidden Provider')
  })

  it('maps all reasons to i18n keys and pluralises the disclosure label', () => {
    assert.equal(unavailableReasonKey('rate_limited'), 'modelSelector.unavailable.reason.rateLimited')
    assert.equal(unavailableReasonKey('insufficient_funds'), 'modelSelector.unavailable.reason.insufficientFunds')
    assert.equal(unavailableReasonKey('quota_exhausted'), 'modelSelector.unavailable.reason.quotaExhausted')
    assert.equal(unavailableReasonKey('out_of_credits'), 'modelSelector.unavailable.reason.creditsExhausted')
    assert.equal(unavailableReasonKey('error'), 'modelSelector.unavailable.reason.error')
    assert.equal(unavailableReasonKey(null), null)
    assert.equal(disclosureKey(1), 'modelSelector.unavailable.disclosure.one')
    assert.equal(disclosureKey(3), 'modelSelector.unavailable.disclosure.other')
  })
})

// ── AV-AC-13/14/15: numeric context ordering ───────────────────────────────

describe('D-3 ordering (T7 — numeric context only, AV-AC-13/14/15)', () => {
  const providerGroups = () => [
    { providerId: 'p-none', models: [model({ id: 'n', providerId: 'p-none' })] },
    { providerId: 'p-mid', models: [model({ id: 'm', providerId: 'p-mid', limit: { context: 200_000 } })] },
    { providerId: 'p-big', models: [model({ id: 'b', providerId: 'p-big', limit: { context: 1_000_000 } })] },
  ]

  it('orders provider groups by largest context, no-context last', () => {
    assert.deepEqual(
      sortProviderGroupsByContext(providerGroups()).map((group) => group.providerId),
      ['p-big', 'p-mid', 'p-none'],
    )
  })

  it('orders models by context descending with deterministic ties', () => {
    const shuffled = [
      model({ id: 'ctx-8k', name: 'z', limit: { context: 8_000 } }),
      model({ id: 'ctx-none', name: 'a' }),
      model({ id: 'ctx-128k', name: 'z', limit: { context: 128_000 } }),
      model({ id: 'ctx-32k-b', name: 'a', limit: { context: 32_000 } }),
      model({ id: 'ctx-32k-a', name: 'a', limit: { context: 32_000 } }),
    ]
    const expected = ['ctx-128k', 'ctx-32k-a', 'ctx-32k-b', 'ctx-8k', 'ctx-none']
    assert.deepEqual(sortModelsByContext(shuffled).map((entry) => entry.id), expected)
    assert.deepEqual(sortModelsByContext(shuffled).map((entry) => entry.id), expected, 'stable on a second call')
  })

  it('never parses display strings and puts no-context last', () => {
    assert.equal(contextLimit(model({ id: 'x', limit: { context: 1_000_000 } })), 1_000_000)
    assert.equal(contextLimit(model({ id: 'x' })), null)
    assert.ok(compareModelsByContext(model({ id: 'x' }), model({ id: 'y', limit: { context: 8_000 } })) > 0)
    assert.ok(compareProviderGroupsByContext(providerGroups()[0], providerGroups()[2]) > 0, 'no-context last')
    const tieA = { providerId: 'a', models: [model({ id: 'm', providerId: 'a', limit: { context: 200_000 } })] }
    const tieB = { providerId: 'b', models: [model({ id: 'm', providerId: 'b', limit: { context: 200_000 } })] }
    assert.ok(compareProviderGroupsByContext(tieA, tieB) < 0, 'deterministic provider tie-break')
  })

  it('favorites inherit the sorted order because they derive from it', () => {
    const sorted = sortModelsByContext([
      model({ id: 'low', limit: { context: 8_000 } }),
      model({ id: 'high', limit: { context: 1_000_000 } }),
    ])
    const favorites = ['low', 'high']
    assert.deepEqual(sorted.filter((entry) => favorites.includes(entry.id)).map((entry) => entry.id), ['high', 'low'])
  })
})

// ── AV-AC-4/6/8: wait formatting and 30 s tick ─────────────────────────────

describe('formatWait / waitBucket (T8 — AV-AC-4/6/8)', () => {
  it('renders the four specified buckets exactly', () => {
    assert.deepEqual(formatWait(NOW + 45_000, NOW), { bucket: 'seconds', key: 'modelSelector.wait.seconds', params: { seconds: 45 } })
    assert.deepEqual(formatWait(NOW + 272_000, NOW), {
      bucket: 'minutes', key: 'modelSelector.wait.minutes', params: { minutes: 4, seconds: 32 },
    })
    assert.deepEqual(formatWait(NOW + 11_520_000, NOW), {
      bucket: 'hours', key: 'modelSelector.wait.hours', params: { hours: 3, minutes: 12 },
    })
    assert.deepEqual(formatWait(null, NOW), { bucket: 'unknown', key: 'modelSelector.wait.unknown', params: {} })
  })

  it('recomputes from availableAt - Date.now() on a 30 s tick', () => {
    assert.deepEqual(formatWait(NOW + 272_000, NOW).params, { minutes: 4, seconds: 32 })
    assert.deepEqual(formatWait(NOW + 272_000, NOW + 30_000).params, { minutes: 4, seconds: 2 })
    assert.equal(waitBucket(NOW + 272_000, NOW), 'minutes')
  })

  it('never emits a negative or 0s countdown', () => {
    assert.equal(waitBucket(NOW - 1, NOW), 'unknown')
    assert.equal(waitBucket(NOW, NOW), 'unknown')
    assert.equal(waitBucket(NOW + 86_400_000, NOW), 'unknown')
    assert.deepEqual(formatWait(NOW - 1, NOW).params, {})
    assert.deepEqual(formatWait(NOW, NOW).params, {})
  })
})

// ── AV-AC-7: recovery gate ─────────────────────────────────────────────────

describe('remainsHiddenAfterWait (T8 — AV-AC-7)', () => {
  it('stays hidden at now >= availableAt without a confirming sync', () => {
    const expired = model({
      id: 'expired',
      availability: unavailableAvailability('rate_limited', 'response_429', NOW - 120_000, { availableAt: NOW - 1 }),
    })
    assert.equal(remainsHiddenAfterWait(expired, NOW, false), true)
    assert.equal(remainsHiddenAfterWait(expired, NOW, true), false)
  })
})

// ── AV-AC-16/17/18: auto-switch ────────────────────────────────────────────

describe('resolveAutoSwitch (T8 — D-4/D-8, AV-AC-16/17/18)', () => {
  const waitText = (availableAt: number | null, now: number) => {
    const formatted = formatWait(availableAt, now)
    return formatted.bucket === 'unknown' ? '' : `${formatted.key}:${JSON.stringify(formatted.params)}`
  }

  const current = { providerId: 'p', modelId: 'current' }
  const curated = [
    model({ id: 'best', name: 'Best', providerId: 'p', limit: { context: 1_000_000 }, availability: availableAvailability(NOW) }),
    model({ id: 'second', name: 'Second', providerId: 'p', limit: { context: 32_000 }, availability: availableAvailability(NOW) }),
  ]

  const blockedCurrent = () =>
    model({
      id: 'current',
      name: 'Current',
      providerId: 'p',
      limit: { context: 128_000 },
      availability: unavailableAvailability('rate_limited', 'response_429', NOW, { availableAt: NOW + 45_000 }),
    })

  it('switches once to the largest-context selectable model with wait text', () => {
    const result = resolveAutoSwitch(current, [blockedCurrent(), ...curated], NOW, null, waitText)
    assert.equal(result.kind, 'switch')
    if (result.kind !== 'switch') return
    assert.deepEqual(result.to, { providerId: 'p', modelId: 'best' })
    assert.equal(result.notice.key, 'modelSelector.autoSwitched')
    assert.equal(result.notice.params.model, 'Current')
    assert.equal(result.notice.params.replacement, 'Best')
    assert.match(result.notice.params.wait, /modelSelector\.wait\.seconds/)
  })

  it('omits wait text in the notice when no restart time is known', () => {
    const noWait = model({
      id: 'current',
      name: 'Current',
      providerId: 'p',
      availability: unavailableAvailability('out_of_credits', 'openrouter_key', NOW),
    })
    const result = resolveAutoSwitch(current, [noWait, ...curated], NOW, null, waitText)
    assert.equal(result.kind, 'switch')
    if (result.kind !== 'switch') return
    assert.equal(result.notice.key, 'modelSelector.autoSwitched.noWait')
    assert.equal(result.notice.params.wait, '')
  })

  it('is idempotent for repeated identical updates (AV-AC-18)', () => {
    const models = [blockedCurrent(), ...curated]
    const first = resolveAutoSwitch(current, models, NOW, null, waitText)
    const second = resolveAutoSwitch(current, models, NOW, null, waitText)
    const third = resolveAutoSwitch(current, models, NOW, null, waitText)
    assert.equal(first.kind, 'switch')
    assert.equal(second.kind, 'switch')
    assert.equal(third.kind, 'switch')
    assert.equal(first.kind === 'switch' && second.kind === 'switch' && first.transitionKey === second.transitionKey, true)
    assert.equal(third.kind === 'switch' && first.transitionKey === third.transitionKey, true)
    const key = first.kind === 'switch' ? first.transitionKey : null
    assert.deepEqual(resolveAutoSwitch(current, models, NOW, key, waitText), { kind: 'none' })
  })

  it('does nothing when the current model is still selectable', () => {
    assert.deepEqual(resolveAutoSwitch(current, curated, NOW, null, waitText), { kind: 'none' })
  })

  it('keeps the selection and shows noAvailable when nothing is selectable (AV-AC-17)', () => {
    const allBlocked = [
      blockedCurrent(),
      model({ id: 'best', name: 'Best', providerId: 'p', availability: unavailableAvailability('error', 'other', NOW) }),
    ]
    const result = resolveAutoSwitch(current, allBlocked, NOW, null, waitText)
    assert.equal(result.kind, 'no-available')
    if (result.kind !== 'no-available') return
    assert.deepEqual(result.notice, { key: 'modelSelector.noAvailable', params: {} })
    assert.ok(!('to' in result), 'must never emit an empty selection')
  })

  it('re-evaluates after noAvailable when a model recovers on the next sync (AV-AC-17)', () => {
    const blocked = blockedCurrent()
    const alsoBlocked = model({
      id: 'best', name: 'Best', providerId: 'p',
      availability: unavailableAvailability('error', 'other', NOW),
    })
    const allBlocked = [blocked, alsoBlocked]
    const first = resolveAutoSwitch(current, allBlocked, NOW, null, waitText)
    assert.equal(first.kind, 'no-available')
    const noAvailableKey = first.kind === 'no-available' ? first.transitionKey : null
    assert.deepEqual(resolveAutoSwitch(current, allBlocked, NOW, noAvailableKey, waitText), { kind: 'none' })

    // The current model's record is unchanged; only its peer recovered.
    const recovered = [
      blocked,
      model({ id: 'best', name: 'Best', providerId: 'p', availability: availableAvailability(NOW + 1) }),
    ]
    const after = resolveAutoSwitch(current, recovered, NOW, noAvailableKey, waitText)
    assert.equal(after.kind, 'switch')
    if (after.kind !== 'switch') return
    assert.deepEqual(after.to, { providerId: 'p', modelId: 'best' })
    assert.notEqual(after.transitionKey, noAvailableKey)
  })
})

// ── Only models whose reply acknowledged the test prompt are offered ────────

describe('isVerifiedForPicker', () => {
  it('requires an available status AND a verifiedAt stamp from a passing prompt test', () => {
    assert.equal(isVerifiedForPicker({ status: 'available', verifiedAt: NOW }), true)
    // Status alone is not proof: older tests only checked for an HTTP 200.
    assert.equal(isVerifiedForPicker({ status: 'available' }), false)
    assert.equal(isVerifiedForPicker({ status: 'available', verifiedAt: 0 }), false)
    // A later failing test leaves a verifiedAt-less, non-available model.
    for (const status of ['unknown', 'error', 'insufficient_funds', 'testing', undefined] as const) {
      assert.equal(isVerifiedForPicker({ status, verifiedAt: NOW }), false, String(status))
    }
  })

  it('offers a locally installed model without a passing test, except embedding models', () => {
    assert.equal(isVerifiedForPicker({ installedLocally: true }), true)
    // A failed or timed-out test says nothing about a model that is installed.
    assert.equal(isVerifiedForPicker({ installedLocally: true, status: 'unknown', errorDetails: 'Timeout: model still loading' }), true)
    assert.equal(isVerifiedForPicker({ installedLocally: true, status: 'error' }), true)
    // Embedding models cannot chat.
    assert.equal(
      isVerifiedForPicker({ installedLocally: true, status: 'unknown', errorDetails: 'Not verified: embedding model, it cannot acknowledge a chat prompt' }),
      false,
    )
    // Untested with no probe details stays hidden.
    assert.equal(isVerifiedForPicker({ status: 'unknown' }), false)
  })

  it('offers models whose latest probe was only a timeout, network delay or rate limit', () => {
    assert.equal(
      isVerifiedForPicker({ status: 'unknown', errorDetails: 'Timeout: The operation was aborted.' }),
      true,
    )
    assert.equal(
      isVerifiedForPicker({ status: 'unknown', errorDetails: 'Network error: fetch failed' }),
      true,
    )
    assert.equal(
      isVerifiedForPicker({ status: 'unknown', errorDetails: 'Rate limited: HTTP 429' }),
      true,
    )
    // Server errors and empty replies stay hidden until a real acknowledgment.
    assert.equal(isVerifiedForPicker({ status: 'unknown', errorDetails: 'Server error: HTTP 500' }), false)
    assert.equal(isVerifiedForPicker({ status: 'unknown', errorDetails: 'Not verified: the model returned an empty reply' }), false)
  })

  it('auto-switch prefers a verified replacement over a larger unverified one', () => {
    const current = model({
      id: 'cur',
      availability: unavailableAvailability('rate_limited', 'response_429', NOW, { availableAt: NOW + 60_000 }),
    })
    const big = model({ id: 'big', limit: { context: 1_000_000 } })
    const verified = model({ id: 'ok', limit: { context: 8_000 }, status: 'available', verifiedAt: NOW })
    const result = resolveAutoSwitch({ providerId: 'p', modelId: 'cur' }, [current, big, verified], NOW, null, () => '')
    assert.equal(result.kind, 'switch')
    if (result.kind === 'switch') assert.equal(result.to.modelId, 'ok')
  })
})

// ── SCR-2026-12-08-002: the deactivated gate (MS-AC-10/11/13) ────────────

describe('isDeactivatedForPicker (SCR-2026-12-08-002 — deactivated gate)', () => {
  it('flags a model carrying the deactivated flag (MS-AC-10)', () => {
    assert.equal(isDeactivatedForPicker(model({ id: 'quiet', deactivated: true })), true)
  })

  it('leaves active and flag-less models selectable (MS-AC-11)', () => {
    assert.equal(isDeactivatedForPicker(model({ id: 'on', deactivated: false })), false)
    assert.equal(isDeactivatedForPicker(model({ id: 'unset' })), false)
  })

  it('composes independently with the availability gate (MS-AC-13)', () => {
    // Available-but-deactivated: availability passes, deactivation hides it.
    const quiet = model({ id: 'quiet', status: 'available', availability: availableAvailability(NOW), deactivated: true })
    assert.equal(isUnavailableForPicker(quiet, NOW), false)
    assert.equal(isDeactivatedForPicker(quiet), true)
    // Blocked-but-active: hidden for availability reasons only.
    const blocked = model({
      id: 'blocked',
      availability: unavailableAvailability('rate_limited', 'response_429', NOW),
      deactivated: false,
    })
    assert.equal(isUnavailableForPicker(blocked, NOW), true)
    assert.equal(isDeactivatedForPicker(blocked), false)
    // Available and active: neither gate hides it.
    const visible = model({ id: 'ok', status: 'available', availability: availableAvailability(NOW) })
    assert.equal(isUnavailableForPicker(visible, NOW), false)
    assert.equal(isDeactivatedForPicker(visible), false)
  })
})
