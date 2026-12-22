import assert from 'node:assert/strict'
import {test} from 'node:test'
import {scrollMeasure} from './web-android-metrics.mjs'

const row = (index, y) => [`Mobile history row ${index}`, y]
const rejectSettle = {timeoutMs: 40, intervalMs: 5}

function measure(afterSnapshots, {
  before = [row(12, 200)],
  frames = [16, 16, 17, 16, 17],
  settle,
} = {}) {
  let swipes = 0
  let mirrorReads = 0
  const head = [before, undefined, {started: true, frames: [...frames]}]
  const nextSample = () => afterSnapshots[Math.min(mirrorReads++, afterSnapshots.length - 1)]
  return scrollMeasure({
    evaluate: () => (head.length ? head.shift() : nextSample()),
  }, async () => { swipes++ }, undefined, settle).then(result => ({result, swipes, mirrorReads}))
}

for (const [reason, after] of [
  ['upward movement', [row(12, 140)]],
  ['a missing transcript', []],
  ['newer history', [row(13, 200)]],
  ['unchanged rows', [row(12, 200)]],
]) {
  test(`a downward Android swipe rejects ${reason}`, async () => {
    await assert.rejects(measure([after], {settle: rejectSettle}), /swipe/)
  })
}

test('a downward Android swipe moves a visible row down or reveals older history', async () => {
  const shifted = await measure([[row(12, 260)]])
  assert.equal(shifted.swipes, 1)
  assert.equal(shifted.mirrorReads, 1)
  assert.deepEqual(shifted.result.after, [row(12, 260)])
  assert.equal(shifted.result.frames, 5)
  const older = await measure([[row(9, 200)]])
  assert.equal(older.swipes, 1)
  assert.equal(older.mirrorReads, 1)
  assert.deepEqual(older.result.after, [row(9, 200)])
})

test('a downward Android swipe waits within budget for a deferred accessibility mirror update', async () => {
  const before = [row(65, 197), row(69, 492)]
  const settled = [row(58, 203), row(63, 573)]
  const {result, swipes, mirrorReads} = await measure([before, before, before, settled], {
    before,
    frames: [16, 17, 33, 17, 16],
    settle: {intervalMs: 5},
  })
  assert.equal(swipes, 1)
  assert.equal(mirrorReads, 4)
  assert.deepEqual(result.after, settled)
  assert.equal(result.frames, 5)
  assert.equal(result.p50Ms, 17)
  assert.equal(result.p95Ms, 33)
  assert.equal(result.maxMs, 33)
  assert.equal(result.over25Ms, 1)
})
