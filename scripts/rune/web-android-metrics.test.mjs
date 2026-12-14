import assert from 'node:assert/strict'
import {test} from 'node:test'
import {scrollMeasure} from './web-android-metrics.mjs'

const row = (index, y) => [`Mobile history row ${index}`, y]

function measure(after) {
  const results = [[row(12, 200)], undefined, after, {started: true, frames: [16, 16, 17, 16, 17]}]
  return scrollMeasure({evaluate: () => results.shift()}, async () => {})
}

for (const [reason, after] of [
  ['upward movement', [row(12, 140)]],
  ['a missing transcript', []],
  ['newer history', [row(13, 200)]],
]) {
  test(`a downward Android swipe rejects ${reason}`, async () => {
    await assert.rejects(measure(after), /swipe/)
  })
}

test('a downward Android swipe moves a visible row down or reveals older history', async () => {
  await measure([row(12, 260)])
  await measure([row(9, 200)])
})
