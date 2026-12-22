import {isExpectedWaitError, now, withBudget} from './web-budget.mjs'

export function movedTowardOlderHistory(before, after) {
  if (!before.length || !after.length) return false
  const prevByLabel = new Map(before)
  let shared = false
  for (const [label, top] of after) {
    const oldTop = prevByLabel.get(label)
    if (oldTop !== undefined) {
      shared = true
      if (top - oldTop >= 20) return true
    }
  }
  if (shared) return false
  const rowIndex = label => {
    const match = /^Mobile history row (\d+)$/.exec(label)
    return match ? Number(match[1]) : null
  }
  const beforeTop = rowIndex(before[0][0]), afterTop = rowIndex(after[0][0])
  return beforeTop !== null && afterTop !== null && afterTop < beforeTop
}

// Post-scroll accessibility mirror updates flush off-rAF after scroll settle and idle timeout.
export async function waitMovedTowardOlderHistory(before, readSample, {
  timeoutMs = 1500,
  sampleBudgetMs = 250,
  intervalMs = 25,
  label = 'touchScroll mirror',
  wait = ms => new Promise(resolve => setTimeout(resolve, ms)),
} = {}) {
  let after = []
  if (!before.length) return {moved: false, after}
  const settleDeadline = now() + timeoutMs
  while (now() < settleDeadline) {
    const sample = await withBudget(Math.min(settleDeadline, now() + sampleBudgetMs), label, () => readSample())
      .catch(err => { if (isExpectedWaitError(err)) return null; throw err })
    if (sample) {
      after = sample
      if (movedTowardOlderHistory(before, sample)) return {moved: true, after}
    }
    const pause = Math.min(intervalMs, settleDeadline - now())
    if (pause <= 0) break
    await wait(pause)
  }
  return {moved: false, after}
}
