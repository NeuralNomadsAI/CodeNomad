import assert from 'node:assert/strict'
import {test} from 'node:test'
import {scrollMeasure} from './web-android-metrics.mjs'

const row = (index, y) => [`Mobile history row ${index}`, y]

function measure(afterSnapshots, {before = [row(12, 200)], settleMs} = {}) {
  let swipes = 0
  let readIndex = 0
  const head = [before, undefined, {started: true, frames: [16, 16, 17, 16, 17]}]
  const nextSample = () => afterSnapshots[Math.min(readIndex++, afterSnapshots.length - 1)]
  const page = {
    evaluate: () => (head.length ? head.shift() : nextSample()),
    waitForTimeout: ms => new Promise(resolve => setTimeout(resolve, ms)),
  }
  return scrollMeasure(page, async () => { swipes++ }, undefined, settleMs)
    .then(result => ({result, swipes}))
}

for (const [reason, after] of [
  ['upward movement', [row(12, 140)]],
  ['a missing transcript', []],
  ['newer history', [row(13, 200)]],
  ['unchanged rows', [row(12, 200)]],
]) {
  test(`a downward Android swipe rejects ${reason}`, async () => {
    await assert.rejects(measure([after], {settleMs: 60}), /swipe/)
  })
}

test('a downward Android swipe moves a visible row down or reveals older history', async () => {
  await measure([[row(12, 260)]])
  await measure([[row(9, 200)]])
})

test('a downward Android swipe waits within budget for a deferred accessibility mirror update', async () => {
  const before = [row(65, 197), row(69, 492)]
  const settled = [row(58, 203), row(63, 573)]
  const {result, swipes} = await measure([before, before, before, settled], {before})
  assert.equal(swipes, 1)
  assert.deepEqual(result.after, settled)
  assert.equal(result.frames, 5)
})
