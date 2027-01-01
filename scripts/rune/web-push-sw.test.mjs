// Behavioral coverage for the push-only Service Worker (`scripts/rune/web-push-sw.mjs`)
// running verbatim inside a mocked ServiceWorkerGlobalScope sandbox.
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {test} from 'node:test'
import {runInNewContext} from 'node:vm'

const source = await readFile(new URL('./web-push-sw.mjs', import.meta.url), 'utf8')
assert.equal(source.split('__RUNE_WEB_PUSH_MESSAGES__').length, 2)

const MESSAGES = {
  en: {title: 'CodeNomad', directMessage: 'New Direct message', needsInput: 'Input needed', sessionDone: 'Session completed'},
  fr: {title: 'CodeNomad', directMessage: 'Nouveau message Fil direct', needsInput: 'Réponse attendue', sessionDone: 'Session terminée'},
  'pt-BR': {title: 'CodeNomad', needsInput: 'Aguardando resposta'},
}

function loadSw({languages = ['en'], scope = 'https://host.example/', matchedClients = []} = {}) {
  const listeners = new Map()
  const shown = []
  const opened = []
  const posted = []
  let skipWaitingCalled = false
  let claimCalled = false

  const clients = matchedClients.map(client => ({
    ...client,
    focused: Boolean(client.focused),
    visibilityState: client.visibilityState ?? 'hidden',
    focus: async () => { client._focused = true },
    postMessage: msg => posted.push({url: client.url, msg: structuredClone(msg)}),
  }))

  const self = {
    navigator: {languages, language: languages[0]},
    location: {href: `${scope}push-sw.js`},
    registration: {
      scope,
      showNotification: async (title, options) => { shown.push({title, options}) },
    },
    clients: {
      claim: async () => { claimCalled = true },
      matchAll: async () => clients,
      openWindow: async url => { opened.push(url); return null },
    },
    skipWaiting: () => { skipWaitingCalled = true },
    addEventListener: (name, fn) => { listeners.set(name, fn) },
  }
  const code = source.replace('__RUNE_WEB_PUSH_MESSAGES__', JSON.stringify(MESSAGES))
  runInNewContext(code, {self, URL})

  async function dispatch(name, event = {}) {
    const fn = listeners.get(name)
    assert(fn, `Missing listener for ${name}`)
    const waits = []
    fn({...event, waitUntil: p => waits.push(p)})
    await Promise.all(waits)
  }

  return {
    listeners,
    shown,
    opened,
    posted,
    clients,
    dispatch,
    state: () => ({skipWaitingCalled, claimCalled}),
  }
}

test('push-sw registers no fetch listener and handles install/activate', async () => {
  const sw = loadSw()
  assert.equal(sw.listeners.has('fetch'), false, 'push-sw must never intercept fetch events')
  await sw.dispatch('install')
  await sw.dispatch('activate')
  assert.deepEqual(sw.state(), {skipWaitingCalled: true, claimCalled: true})
})

test('push event shows static localized banner without leaking server body text and rejects invalid payloads', async () => {
  const sw = loadSw({languages: ['fr-FR']})
  const token = 'rtok_0123456789abcdef_valid'
  await sw.dispatch('push', {
    data: {
      json: () => ({
        v: 1,
        kind: 'direct_message',
        tag: 'direct-dth1',
        routeToken: token,
        secret: 'MUST_NEVER_APPEAR',
      }),
    },
  })
  assert.equal(sw.shown.length, 1)
  assert.equal(sw.shown[0].title, 'CodeNomad')
  assert.equal(sw.shown[0].options.body, 'Nouveau message Fil direct')
  assert.equal(sw.shown[0].options.tag, 'direct-dth1')
  assert.equal(sw.shown[0].options.data.routeToken, token)
  assert.equal(JSON.stringify(sw.shown[0]).includes('MUST_NEVER_APPEAR'), false)

  // Invalid payloads or wrong schema version are silently ignored.
  await sw.dispatch('push', {data: {json: () => ({v: 2, kind: 'direct_message'})}})
  await sw.dispatch('push', {data: {json: () => ({v: 1, kind: 'unknown'})}})
  await sw.dispatch('push', {data: {json: () => { throw new Error('bad json') }}})
  assert.equal(sw.shown.length, 1)
})

test('a Portuguese browser gets Brazilian Portuguese notifications', async () => {
  const sw = loadSw({languages: ['pt', 'en']})
  await sw.dispatch('push', {data: {json: () => ({v: 1, kind: 'needs_input'})}})
  assert.equal(sw.shown[0].options.body, 'Aguardando resposta')
})

test('notificationclick focuses existing same-scope client and posts routeToken without opening a new window', async () => {
  const token = 'rtok_0123456789abcdef_focus'
  const sw = loadSw({
    scope: 'https://host.example/app/',
    matchedClients: [
      {url: 'https://host.example/other/', visibilityState: 'visible'},
      {url: 'https://host.example/app/', visibilityState: 'visible'},
    ],
  })
  let closed = false
  await sw.dispatch('notificationclick', {
    notification: {
      close: () => { closed = true },
      data: {routeToken: token},
    },
  })
  assert.equal(closed, true)
  assert.equal(sw.opened.length, 0)
  assert.deepEqual(sw.posted, [{url: 'https://host.example/app/', msg: {type: 'codenomad.push.open', routeToken: token}}])
})

test('notificationclick opens fragment URL (#push=...) when no window is open and drops invalid route tokens', async () => {
  const token = 'rtok_0123456789abcdef_open'
  const sw = loadSw({scope: 'https://host.example/app/', matchedClients: []})
  await sw.dispatch('notificationclick', {
    notification: {close: () => {}, data: {routeToken: token}},
  })
  assert.deepEqual(sw.opened, [`https://host.example/app/#push=${token}`])

  await sw.dispatch('notificationclick', {
    notification: {close: () => {}, data: {routeToken: '../bad?query=1'}},
  })
  assert.deepEqual(sw.opened, [`https://host.example/app/#push=${token}`, 'https://host.example/app/'])
})

test('pushsubscriptionchange notifies same-scope clients only', async () => {
  const sw = loadSw({
    scope: 'https://host.example/app/',
    matchedClients: [
      {url: 'https://host.example/other/'},
      {url: 'https://host.example/app/remote-pair'},
      {url: 'https://host.example/app/session'},
    ],
  })
  await sw.dispatch('pushsubscriptionchange')
  assert.deepEqual(sw.posted, [{url: 'https://host.example/app/session', msg: {type: 'codenomad.push.subscriptionChanged'}}])
})

test('notificationclick skips remote-pair page and opens app fragment instead', async () => {
  const pairClient = {url: 'https://host.example/remote-pair?code=123', focused: true}
  const sw = loadSw({
    scope: 'https://host.example/',
    matchedClients: [pairClient],
  })
  await sw.dispatch('notificationclick', {
    notification: {
      close() {},
      data: {kind: 'direct_message', routeToken: 'rtok_0123456789abcdef_pair'},
    },
  })
  assert.equal(pairClient._focused, undefined)
  assert.deepEqual(sw.posted, [])
  assert.deepEqual(sw.opened, ['https://host.example/#push=rtok_0123456789abcdef_pair'])
})
