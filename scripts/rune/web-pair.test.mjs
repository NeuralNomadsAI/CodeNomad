import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {test} from 'node:test'
import {runInNewContext} from 'node:vm'

test('a pending claim restores the waiting message after a temporary outage', async () => {
  const script = await readFile(new URL('./web-pair.mjs', import.meta.url), 'utf8')
  const request = {}, status = {}, displayed = []
  const elements = {'#pair-request': request, '#pair-status': status}
  const claims = [
    new Response(null, {status: 503}),
    Response.json({state: 'pending'}),
    Response.json({state: 'refused'}),
  ]
  await runInNewContext(`(async () => {${script}\n})()`, {
    __RUNE_WEB_PAIR_MESSAGES__: {en: {waiting: 'waiting', unavailable: 'unavailable', refused: 'refused'}},
    URL, AbortSignal, location: new URL('https://example.test/remote-pair'),
    navigator: {languages: ['en']}, history: {replaceState() {}},
    document: {
      documentElement: {},
      querySelector: selector => elements[selector] ?? {querySelector: () => ({}), setAttribute() {}},
    },
    performance: {now: () => displayed.length * 2000},
    setTimeout(resolve) {
      displayed.push(status.textContent)
      resolve()
    },
    fetch(path) {
      if (path === '/api/auth/status') return Response.json({deviceApprovalAvailable: true})
      if (path.endsWith('/claim')) return claims.shift()
      return Response.json({code: 'ABC234', proof: 'a'.repeat(43), expiresIn: 180})
    },
  })
  await request.onclick()
  assert.deepEqual(displayed, ['waiting', 'unavailable', 'waiting'])
  assert.equal(status.textContent, 'refused')
})
