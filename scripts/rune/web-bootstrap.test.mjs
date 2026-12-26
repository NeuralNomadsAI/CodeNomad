import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {test} from 'node:test'
import {runInNewContext} from 'node:vm'

const messages = {
  en: {direction: 'ltr', title: 'title-en', loading: 'loading-en', failed: 'failed-en', retry: 'retry-en', crashed: 'crashed-en', reload: 'reload-en'},
  he: {direction: 'rtl', title: 'title-he', loading: 'loading-he', failed: 'failed-he', retry: 'retry-he'},
  'zh-Hans': {direction: 'ltr', title: 'title-zh', loading: 'loading-zh', failed: 'failed-zh', retry: 'retry-zh'},
  de: {direction: 'ltr', title: 'title-de', loading: 'loading-de', failed: 'failed-de', retry: 'retry-de'},
  'pt-BR': {direction: 'ltr', title: 'CodeNomad', loading: 'Carregando', failed: 'Falha', retry: 'Tentar novamente'},
}
// `import.meta.url` is the one expression a classic vm script cannot parse; the sandbox
// supplies its value and the dynamic import after it still rejects into the script's
// catch path, exactly like a module that fails to load.
const script = (await readFile(new URL('./web-bootstrap.mjs', import.meta.url), 'utf8'))
  .replaceAll('import.meta.url', "'https://example.test/boot.js'")

const runBoot = async ({url, languages = ['en'], saved = null, crash = null}) => {
  const boot = {dataset: {}, append(child) { this.child = child }}, listeners = {}, status = {}, retry = {addEventListener() {}}
  const storage = new Map(saved ? [['codenomad.locale', saved]] : [])
  const sandbox = {
    __RUNE_WEB_MESSAGES__: messages,
    addEventListener: (type, listener) => { listeners[type] = listener; if (crash) listener({detail: crash}) },
    URL, console: {error() {}}, performance: {now: () => 0},
    location: new URL(url),
    navigator: {languages, language: languages[0]},
    localStorage: {getItem: key => storage.get(key) ?? null, setItem: (key, value) => storage.set(key, String(value))},
    document: {
      documentElement: {},
      createElement: () => ({}),
      title: '',
      querySelector: selector => ({'#rune-boot': boot, '#rune-status': status, '#rune-retry': retry})[selector],
    },
  }
  await runInNewContext(`(async () => {${script}\n})()`, sandbox)
  return {boot: sandbox.__codenomadRuneBoot, document: sandbox.document, status, retry, panel: boot, listeners}
}

test('an explicit ?locale= query wins over the saved choice and the browser languages and drives RTL', async () => {
  const {boot, document, status, retry} = await runBoot({url: 'https://example.test/?locale=he', languages: ['fr-FR'], saved: 'de'})
  assert.equal(boot.locale, 'he')
  assert.equal(document.documentElement.lang, 'he')
  assert.equal(document.documentElement.dir, 'rtl')
  assert.equal(document.title, 'title-he')
  assert.equal(boot.state, 'failed')
  assert.equal(status.textContent, 'failed-he')
  assert.equal(retry.hidden, false)
})

test('a crash shows its error over the frozen page with a way to reload', async () => {
  const {listeners, panel, status, retry} = await runBoot({url: 'https://example.test/'})
  panel.hidden = retry.hidden = true
  listeners.runepanic({detail: {location: 'query.rs:69:21', message: 'index out of bounds'}})
  assert.equal(status.textContent, 'crashed-en')
  assert.equal(retry.textContent, 'reload-en')
  assert.equal(panel.child.textContent, 'query.rs:69:21: index out of bounds')
  assert.equal(panel.hidden || retry.hidden, false)
})

test('a crash during start-up is not reported as a failed connection', async () => {
  const {panel, status, retry} = await runBoot({url: 'https://example.test/', crash: {location: null, message: 'boom'}})
  assert.equal(panel.dataset.state, 'crashed')
  assert.equal(status.textContent, 'crashed-en')
  assert.equal(retry.textContent, 'reload-en')
  assert.equal(panel.child.textContent, 'boom')
})

test('the saved local choice beats the browser languages', async () => {
  const {boot, document} = await runBoot({url: 'https://example.test/', languages: ['fr-FR'], saved: 'de'})
  assert.equal(boot.locale, 'de')
  assert.equal(document.documentElement.lang, 'de')
  assert.equal(document.documentElement.dir, 'ltr')
  assert.equal(boot.state, 'failed')
})

test('without a query or saved choice the browser language resolves through the zh fallback', async () => {
  const {boot, document} = await runBoot({url: 'https://example.test/', languages: ['zh-CN', 'en']})
  assert.equal(boot.locale, 'zh-Hans')
  assert.equal(document.documentElement.lang, 'zh-Hans')
  assert.equal(document.documentElement.dir, 'ltr')
  assert.equal(boot.state, 'failed')
})

test('Portuguese browser preferences resolve to the Brazilian catalogue', async () => {
  for (const tag of ['pt', 'PT_br', 'pt-BR']) {
    const {boot, document, status} = await runBoot({url: 'https://example.test/', languages: [tag, 'en']})
    assert.equal(boot.locale, 'pt-BR')
    assert.equal(document.documentElement.lang, 'pt-BR')
    assert.equal(status.textContent, 'Falha')
  }
})

test('an unmatched browser language falls back to English', async () => {
  const {boot, document} = await runBoot({url: 'https://example.test/', languages: ['xx-YY']})
  assert.equal(boot.locale, 'en')
  assert.equal(document.documentElement.lang, 'en')
  assert.equal(document.documentElement.dir, 'ltr')
  assert.equal(boot.state, 'failed')
})
