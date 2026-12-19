// Behavioral coverage for the web boot self-heal: the bootstrap source runs
// verbatim inside a mocked browser sandbox, the way web-pair.test.mjs drives
// web-pair.mjs. Only the bundle import is stubbed (`__importApp`), mirroring
// how bundle-web.mjs substitutes tokens into the same file.
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {test} from 'node:test'
import {runInNewContext} from 'node:vm'

const source = await readFile(new URL('./web-bootstrap.mjs', import.meta.url), 'utf8')
assert.equal(source.split('__RUNE_WEB_MESSAGES__').length, 2)
// vm Scripts have no module context: substitute the messages token, the import
// and import.meta.url the same way bundle-web.mjs substitutes tokens into this
// file.
const script = source
  .replace('__RUNE_WEB_MESSAGES__', JSON.stringify({
    en: {direction: 'ltr', title: 'CodeNomad', loading: 'Chargement', failed: 'Connexion échouée', retry: 'Réessayer'},
    'zh-Hans': {direction: 'ltr', title: 'CodeNomad', loading: '加载中', failed: '连接失败', retry: '重试'},
  }))
  .replace("await import('./app.js')", 'await __importApp()')
  .replaceAll('import.meta.url', JSON.stringify('http://127.0.0.1:9899/app.js'))

function fakeCaches(state, names = ['workbox-precache-v2']) {
  return {keys: async () => [...names], delete: async name => state.cleared.push(name)}
}

function fakeServiceWorker(registrations, controllerScriptURL = '/sw.js') {
  return {
    getRegistrations: async () => registrations,
    ...(controllerScriptURL ? {controller: {scriptURL: controllerScriptURL}} : {}),
  }
}

// Real ServiceWorkerRegistration shape: scriptURL lives on the worker slots,
// never on the registration itself.
function registration(scriptURL, state, failUnregister = false) {
  const worker = scriptURL ? {scriptURL} : null
  return {
    ...(worker ? {active: worker, waiting: null, installing: null} : {active: null, waiting: null, installing: null}),
    unregister: async () => {
      if (failUnregister) throw new Error('denied')
      state.unregistered.push(scriptURL)
    },
  }
}

async function boot({serviceWorker, caches} = {}) {
  const state = {reloads: 0, unregistered: [], cleared: []}
  const storage = new Map()
  const sandbox = {
    console: {error() {}},
    URL,
    navigator: {languages: ['en'], ...(serviceWorker ? {serviceWorker} : {})},
    location: {href: 'http://127.0.0.1:9899/', reload: () => state.reloads += 1},
    document: {
      documentElement: {},
      title: '',
      querySelector: () => ({textContent: '', hidden: false, dataset: {}, addEventListener() {}}),
    },
    performance: {now: () => 0},
    sessionStorage: {getItem: key => storage.get(key) ?? null, setItem: (key, value) => storage.set(key, value)},
    // the parking after location.reload() escapes immediately so the test runs
    setTimeout: resolve => resolve(),
    ...(caches ? {caches} : {}),
    __importApp: async () => ({default: async () => {}}),
  }
  runInNewContext(`(async () => {${script}\n})()`, sandbox)
  const observed = await new Promise((resolve, reject) => {
    const deadline = Date.now() + 5000
    const poll = () => {
      const boot = sandbox.__codenomadRuneBoot
      if (boot && (boot.state === 'ready' || boot.state === 'failed')) resolve(boot)
      else if (Date.now() > deadline) reject(new Error(`bootstrap did not settle (state: ${boot?.state ?? 'absent'})`))
      else setTimeout(poll, 10)
    }
    poll()
  })
  return {observed, state, guard: storage.get('codenomadRuneSwHeal') ?? null}
}

test('web boot self-heal removes a legacy worker, clears its caches, and reloads once', async () => {
  const state = {unregistered: [], cleared: []}
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker([registration('/sw.js', state)]),
    caches: fakeCaches(state),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 1)
  assert.equal(guard, '1')
  assert.deepEqual(state.unregistered, ['/sw.js'])
  assert.deepEqual(state.cleared, ['workbox-precache-v2'])
})

test('web boot skips the heal entirely without a service worker', async () => {
  const {observed, state, guard} = await boot()
  assert.equal(observed.state, 'ready')
  assert.equal(state.reloads, 0)
  assert.equal(guard, null)
})

test('web boot still reloads after unregistering when the caches global is missing', async () => {
  const state = {unregistered: [], cleared: []}
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker([registration('/sw.js', state)]),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(state.unregistered.length, 1)
  assert.equal(state.cleared.length, 0)
  assert.equal(guard, '1')
  assert.equal(reloadState.reloads, 1)
})

test('web boot heals across a rejecting unregister and keeps reloading once', async () => {
  const state = {unregistered: [], cleared: []}
  const registrations = [
    registration('/legacy.js', state, true),
    registration('/sw.js', state),
  ]
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker(registrations),
    caches: fakeCaches(state),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 1)
  assert.equal(guard, '1')
  assert.deepEqual(state.unregistered, ['/sw.js'])
  assert.deepEqual(state.cleared, ['workbox-precache-v2'])
})

test('web boot clears caches for a foreign controller without a registration entry', async () => {
  const state = {unregistered: [], cleared: []}
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker([], '/sw.js'),
    caches: fakeCaches(state),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 1)
  assert.equal(guard, '1')
  assert.deepEqual(state.cleared, ['workbox-precache-v2'])
})

test('web boot still reloads when the cache sweep rejects', async () => {
  const state = {unregistered: [], cleared: []}
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker([registration('/sw.js', state)]),
    caches: {
      keys: async () => { throw new DOMException('denied', 'SecurityError') },
      delete: async () => {},
    },
  })
  assert.equal(observed.state, 'ready')
  assert.equal(state.unregistered.length, 1)
  assert.equal(state.cleared.length, 0)
  assert.equal(guard, '1')
  assert.equal(reloadState.reloads, 1)
})
