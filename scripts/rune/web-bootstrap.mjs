// Replaced from the generated shared catalogues by bundle-web.mjs.
const messages = __RUNE_WEB_MESSAGES__
let savedLocale = null
try { savedLocale = localStorage.getItem('codenomad.locale') } catch {}
const requested = [new URL(location.href).searchParams.get('locale'), savedLocale, ...(navigator.languages ?? []), navigator.language, 'en']
const locales = Object.keys(messages)
const locale = requested.filter(Boolean).map(candidate => {
  const normalized = candidate.trim().replaceAll('_', '-').toLowerCase()
  const language = normalized.split('-')[0]
  return locales.find(tag => tag.toLowerCase() === normalized)
    ?? locales.find(tag => tag === language)
    ?? (language === 'zh' ? 'zh-Hans' : undefined)
}).find(Boolean) ?? 'en'
const t = messages[locale]
document.documentElement.lang = locale
document.documentElement.dir = t.direction
document.title = t.title
const boot = document.querySelector('#rune-boot')
const status = document.querySelector('#rune-status')
const retry = document.querySelector('#rune-retry')
status.textContent = t.loading
retry.textContent = t.retry
retry.addEventListener('click', () => location.reload())
const observed = globalThis.__codenomadRuneBoot = {locale, state: 'loading', startedMs: performance.now()}
// A service worker left by an earlier generation of this app intercepts bundle
// fetches and permanently breaks boot. This bundle registers none, so any
// foreign registration is stale debris: remove it, clear its caches, reload
// once. Unregistering does not uncontrol the current page, hence the reload.
const OWN_SERVICE_WORKERS = []
const healed = 'codenomadRuneSwHeal'
try {
  if (navigator.serviceWorker?.getRegistrations) {
    const sw = navigator.serviceWorker
    const registrations = await sw.getRegistrations()
    const scriptUrl = ({active, waiting, installing}) => active?.scriptURL ?? waiting?.scriptURL ?? installing?.scriptURL
    const own = url => {
      if (!url) return false
      return OWN_SERVICE_WORKERS.some(candidate => new URL(candidate, location.href).href === new URL(url, location.href).href)
    }
    const foreign = registrations.filter(entry => !own(scriptUrl(entry)))
    const ownedRegistrations = registrations.filter(entry => own(scriptUrl(entry)))
    const controlled = sw.controller && !own(sw.controller.scriptURL)
    // one wedged registration must not strand the others unhealed
    await Promise.allSettled(foreign.map(registration => registration.unregister()))
    // a foreign controller without a registration entry reloads too, and an
    // owned worker keeps its own caches out of the sweep
    if ((foreign.length || controlled) && !ownedRegistrations.length && globalThis.caches?.keys) {
      // a rejecting sweep (SecurityError in private browsing, for example)
      // must not abort the heal before the guarded reload
      try {
        for (const key of await caches.keys()) await caches.delete(key)
      } catch {}
    }
    if ((foreign.length || controlled) && !sessionStorage.getItem(healed)) {
      sessionStorage.setItem(healed, '1')
      location.reload()
      // the navigation tears the page down; the timeout is an escape for
      // contexts that suppress reloads rather than parking forever
      await new Promise(resolve => setTimeout(resolve, 5000))
    }
  }
} catch {}
try {
  const {default: init} = await import('./app.js')
  await init({module_or_path: new URL('./app_bg.wasm', import.meta.url)})
  observed.moduleReadyMs = performance.now()
  observed.state = 'ready'
  boot.hidden = true
} catch {
  observed.state = 'failed'
  boot.dataset.state = 'failed'
  status.textContent = t.failed
  retry.hidden = false
  console.error('Rune web bootstrap failed')
}
