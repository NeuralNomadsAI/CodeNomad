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
const DEFAULT_SCOPE = 'http://127.0.0.1:9899/'
const DEFAULT_PRECACHE = `workbox-precache-v2-${DEFAULT_SCOPE}`

function prepareScript(moduleUrl = `${DEFAULT_SCOPE}boot.js`) {
  return source
    .replace('__RUNE_WEB_MESSAGES__', JSON.stringify({
      en: {direction: 'ltr', title: 'CodeNomad', loading: 'Chargement', failed: 'Connexion échouée', retry: 'Réessayer'},
      'zh-Hans': {direction: 'ltr', title: 'CodeNomad', loading: '加载中', failed: '连接失败', retry: '重试'},
    }))
    .replace("await import('./app.js')", 'await __importApp()')
    .replaceAll('import.meta.url', JSON.stringify(moduleUrl))
}

function fakeCaches(state, names = [DEFAULT_PRECACHE]) {
  return {keys: async () => [...names], delete: async name => state.cleared.push(name)}
}

function fakeServiceWorker(registrations, controllerScriptURL = `${DEFAULT_SCOPE}sw.js`) {
  return {
    getRegistrations: async () => registrations,
    ...(controllerScriptURL ? {controller: {scriptURL: controllerScriptURL}} : {}),
  }
}

// Real ServiceWorkerRegistration shape: scriptURL lives on the worker slots,
// and scope identifies the registration boundary on the origin.
function registration(scriptURL, state, options = {}) {
  const {
    slot = 'active',
    waiting = null,
    installing = null,
    failUnregister = false,
  } = options
  const scope = Object.hasOwn(options, 'scope') ? options.scope : DEFAULT_SCOPE
  const slots = {active: null, waiting: null, installing: null}
  if (scriptURL) slots[slot] = {scriptURL}
  if (waiting) slots.waiting = {scriptURL: waiting}
  if (installing) slots.installing = {scriptURL: installing}
  return {
    ...(scope === undefined ? {} : {scope}),
    ...slots,
    unregister: async () => {
      if (failUnregister) throw new Error('denied')
      state.unregistered.push({scriptURL, scope})
    },
  }
}

async function boot({
  serviceWorker,
  caches,
  moduleUrl = `${DEFAULT_SCOPE}boot.js`,
  locationHref = DEFAULT_SCOPE,
  initialGuard = null,
} = {}) {
  const state = {reloads: 0, unregistered: [], cleared: []}
  const storage = new Map(initialGuard === null ? [] : [['codenomadRuneSwHeal', initialGuard]])
  const sandbox = {
    addEventListener() {},
    console: {error() {}},
    URL,
    navigator: {languages: ['en'], ...(serviceWorker ? {serviceWorker} : {})},
    location: {href: locationHref, reload: () => state.reloads += 1},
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
  runInNewContext(`(async () => {${prepareScript(moduleUrl)}\n})()`, sandbox)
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

test('web boot self-heal removes a 1.x CodeNomad worker, clears its scoped precache, and reloads once', async () => {
  const state = {unregistered: [], cleared: []}
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker([registration(`${DEFAULT_SCOPE}sw.js`, state, {slot: 'waiting'})]),
    caches: fakeCaches(state),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 1)
  assert.equal(guard, '1')
  assert.deepEqual(state.unregistered, [{scriptURL: `${DEFAULT_SCOPE}sw.js`, scope: DEFAULT_SCOPE}])
  assert.deepEqual(state.cleared, [DEFAULT_PRECACHE])
})

test('web boot mixed shared-origin heal removes only identifiable CodeNomad 1.x artifacts and keeps third-party and ambiguous entries', async () => {
  const state = {unregistered: [], cleared: []}
  const siblingScope = `${DEFAULT_SCOPE}other-app/`
  const registrations = [
    registration(`${DEFAULT_SCOPE}sw.js`, state, {scope: DEFAULT_SCOPE}),
    registration(`${siblingScope}sw.js`, state, {scope: siblingScope}),
    registration(`${DEFAULT_SCOPE}third-party-sw.js`, state, {scope: DEFAULT_SCOPE}),
    registration(`${DEFAULT_SCOPE}sw.js`, state, {scope: undefined}),
    registration(`${DEFAULT_SCOPE}sw.js`, state, {scope: siblingScope}),
    registration(null, state, {scope: DEFAULT_SCOPE}),
    registration(`${DEFAULT_SCOPE}sw.js`, state, {scope: DEFAULT_SCOPE, waiting: `${DEFAULT_SCOPE}other-sw.js`}),
  ]
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker(registrations, `${DEFAULT_SCOPE}sw.js`),
    caches: fakeCaches(state, [
      DEFAULT_PRECACHE,
      `workbox-precache-v2-${siblingScope}`,
      'workbox-precache-v2',
      'asset-cache',
      'other-app-offline-v1',
    ]),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 1)
  assert.equal(guard, '1')
  assert.deepEqual(state.unregistered, [{scriptURL: `${DEFAULT_SCOPE}sw.js`, scope: DEFAULT_SCOPE}])
  assert.deepEqual(state.cleared, [DEFAULT_PRECACHE])
})

test('web boot preserves third-party, sibling-path, and ambiguous workers and caches without reloading', async () => {
  const state = {unregistered: [], cleared: []}
  const siblingScope = `${DEFAULT_SCOPE}other-app/`
  const registrations = [
    registration(`${siblingScope}sw.js`, state, {scope: siblingScope}),
    registration(`${DEFAULT_SCOPE}third-party-sw.js`, state, {scope: DEFAULT_SCOPE}),
    registration(null, state, {scope: DEFAULT_SCOPE}),
  ]
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker(registrations, `${DEFAULT_SCOPE}third-party-sw.js`),
    caches: fakeCaches(state, [
      DEFAULT_PRECACHE,
      `workbox-precache-v2-${siblingScope}`,
      'workbox-precache-v2',
      'asset-cache',
      'other-app-offline-v1',
    ]),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 0)
  assert.equal(guard, null)
  assert.deepEqual(state.unregistered, [])
  assert.deepEqual(state.cleared, [])
})

test('web boot refuses to heal via a controller when a non-legacy or ambiguous registration blocks it', async () => {
  const cases = [
    state => registration(`${DEFAULT_SCOPE}sw.js`, state, {scope: undefined}),
    state => registration(`${DEFAULT_SCOPE}sw.js`, state, {scope: '   '}),
    state => registration(`${DEFAULT_SCOPE}sw.js`, state, {scope: './'}),
    state => registration(`${DEFAULT_SCOPE}sw.js`, state, {scope: '.'}),
    state => registration(`${DEFAULT_SCOPE}sw.js`, state, {scope: DEFAULT_SCOPE, waiting: `${DEFAULT_SCOPE}other-sw.js`}),
    state => registration(null, state, {scope: DEFAULT_SCOPE}),
    state => ({scope: DEFAULT_SCOPE, active: {}, waiting: null, installing: null, unregister: async () => state.unregistered.push('bad-slot')}),
    state => ({scope: DEFAULT_SCOPE, active: {scriptURL: `${DEFAULT_SCOPE}sw.js`}, waiting: {}, installing: null, unregister: async () => state.unregistered.push('bad-waiting')}),
    state => ({active: {}, waiting: null, installing: null, unregister: async () => state.unregistered.push('no-scope-slot')}),
    state => registration(`${DEFAULT_SCOPE}third-party-sw.js`, state, {scope: DEFAULT_SCOPE}),
  ]
  for (const buildRegistration of cases) {
    const state = {unregistered: [], cleared: []}
    const {observed, state: reloadState, guard} = await boot({
      serviceWorker: fakeServiceWorker([buildRegistration(state)], `${DEFAULT_SCOPE}sw.js`),
      caches: fakeCaches(state, [DEFAULT_PRECACHE, 'asset-cache', 'other-app-offline-v1']),
    })
    assert.equal(observed.state, 'ready')
    assert.equal(reloadState.reloads, 0)
    assert.equal(guard, null)
    assert.deepEqual(state.unregistered, [])
    assert.deepEqual(state.cleared, [])
  }
})

test('web boot under a subpath preserves root and sibling workers and caches while healing its own scope', async () => {
  const state = {unregistered: [], cleared: []}
  const origin = 'https://shared.example/'
  const appScope = `${origin}codenomad/`
  const siblingScope = `${origin}docs/`
  const registrations = [
    registration(`${origin}sw.js`, state, {scope: origin}),
    registration(`${siblingScope}sw.js`, state, {scope: siblingScope}),
    registration(`${appScope}sw.js`, state, {scope: appScope}),
  ]
  const {observed, state: reloadState, guard} = await boot({
    moduleUrl: `${appScope}boot.js`,
    locationHref: appScope,
    serviceWorker: fakeServiceWorker(registrations, `${appScope}sw.js`),
    caches: fakeCaches(state, [
      `workbox-precache-v2-${origin}`,
      `workbox-precache-v2-${siblingScope}`,
      `workbox-precache-v2-${appScope}`,
      'asset-cache',
    ]),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 1)
  assert.equal(guard, '1')
  assert.deepEqual(state.unregistered, [{scriptURL: `${appScope}sw.js`, scope: appScope}])
  assert.deepEqual(state.cleared, [`workbox-precache-v2-${appScope}`])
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
    serviceWorker: fakeServiceWorker([registration(`${DEFAULT_SCOPE}sw.js`, state)]),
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
    registration(`${DEFAULT_SCOPE}sw.js`, state, {failUnregister: true}),
    registration(`${DEFAULT_SCOPE}sw.js`, state),
  ]
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker(registrations),
    caches: fakeCaches(state),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 1)
  assert.equal(guard, '1')
  assert.deepEqual(state.unregistered, [{scriptURL: `${DEFAULT_SCOPE}sw.js`, scope: DEFAULT_SCOPE}])
  assert.deepEqual(state.cleared, [DEFAULT_PRECACHE])
})

test('web boot clears only its scoped precache for a lingering 1.x controller without a registration entry', async () => {
  const state = {unregistered: [], cleared: []}
  const siblingScope = `${DEFAULT_SCOPE}other-app/`
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker(
      [registration(`${siblingScope}sw.js`, state, {scope: siblingScope})],
      `${DEFAULT_SCOPE}sw.js`,
    ),
    caches: fakeCaches(state, [
      DEFAULT_PRECACHE,
      `workbox-precache-v2-${siblingScope}`,
      'asset-cache',
      'other-app-offline-v1',
    ]),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 1)
  assert.equal(guard, '1')
  assert.deepEqual(state.unregistered, [])
  assert.deepEqual(state.cleared, [DEFAULT_PRECACHE])
})

test('web boot still reloads when the cache sweep rejects', async () => {
  const state = {unregistered: [], cleared: []}
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker([registration(`${DEFAULT_SCOPE}sw.js`, state)]),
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

test('web boot does not loop-reload once the sessionStorage guard is set', async () => {
  const state = {unregistered: [], cleared: []}
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker([registration(`${DEFAULT_SCOPE}sw.js`, state)]),
    caches: fakeCaches(state),
    initialGuard: '1',
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 0)
  assert.equal(guard, '1')
  assert.equal(state.unregistered.length, 1)
  assert.deepEqual(state.cleared, [DEFAULT_PRECACHE])
})

test('web boot preserves first-party push-sw.js without reloading', async () => {
  const state = {unregistered: [], cleared: []}
  const {observed, state: reloadState, guard} = await boot({
    serviceWorker: fakeServiceWorker(
      [registration(`${DEFAULT_SCOPE}push-sw.js`, state, {scope: DEFAULT_SCOPE})],
      `${DEFAULT_SCOPE}push-sw.js`,
    ),
    caches: fakeCaches(state),
  })
  assert.equal(observed.state, 'ready')
  assert.equal(reloadState.reloads, 0)
  assert.equal(guard, null)
  assert.deepEqual(state.unregistered, [])
  assert.deepEqual(state.cleared, [])
})
