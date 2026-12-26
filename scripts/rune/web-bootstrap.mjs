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
    ?? locales.find(tag => tag.split('-')[0] === language)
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
// After a panic Rune draws nothing more, so the page has to say it.
addEventListener('runepanic', ({detail}) => {
  const error = document.createElement('code')
  error.textContent = [detail.location, detail.message].filter(Boolean).join(': ')
  error.dir = 'ltr'
  boot.append(error)
  // The app can have changed the page direction since these texts were chosen.
  Object.assign(boot, {lang: locale, dir: t.direction})
  boot.dataset.state = 'crashed'
  status.textContent = t.crashed
  retry.textContent = t.reload
  boot.hidden = retry.hidden = false
}, {once: true})
const observed = globalThis.__codenomadRuneBoot = {locale, state: 'loading', startedMs: performance.now()}
// A 1.x Workbox service worker left at this bundle's scope intercepts fetches
// and breaks boot. Limit cleanup to identifiable CodeNomad 1.x artifacts at
// this bundle's scope (`./sw.js` and `workbox-precache-v2-<scope>`) so sibling
// apps and ambiguous registrations or caches on a shared origin stay untouched.
// Unregistering does not uncontrol the current page, hence one reload.
const OWN_SERVICE_WORKERS = ['./push-sw.js']
const healed = 'codenomadRuneSwHeal'
try {
  if (navigator.serviceWorker?.getRegistrations) {
    const sw = navigator.serviceWorker
    const appScope = new URL('./', import.meta.url).href
    const legacyWorkerUrl = new URL('./sw.js', appScope).href
    const legacyPrecache = `workbox-precache-v2-${appScope}`
    const resolveUrl = (url, base) => {
      if (typeof url !== 'string' || !url.trim()) return null
      try { return (base ? new URL(url, base) : new URL(url)).href } catch { return null }
    }
    const workers = entry => [entry?.active, entry?.waiting, entry?.installing].filter(Boolean)
    const own = url => {
      const resolved = resolveUrl(url)
      if (!resolved) return false
      return OWN_SERVICE_WORKERS.some(candidate => resolveUrl(candidate, appScope) === resolved)
    }
    const isLegacyWorker = url => {
      const resolved = resolveUrl(url)
      return resolved !== null && resolved === legacyWorkerUrl && !own(resolved)
    }
    const isLegacyRegistration = entry => {
      const slots = workers(entry)
      return slots.length > 0 && slots.every(worker => isLegacyWorker(worker.scriptURL)) && resolveUrl(entry?.scope) === appScope
    }
    const registrations = await sw.getRegistrations()
    const ownedRegistrations = registrations.filter(entry => workers(entry).some(worker => own(worker.scriptURL)))
    const legacy = registrations.filter(isLegacyRegistration)
    const ambiguousLegacy = registrations.some(entry => {
      if (isLegacyRegistration(entry)) return false
      const scope = resolveUrl(entry?.scope)
      return scope === null || scope === appScope || workers(entry).some(worker => isLegacyWorker(worker.scriptURL))
    })
    const legacyController = !ambiguousLegacy && Boolean(sw.controller && isLegacyWorker(sw.controller.scriptURL))
    // one wedged registration must not strand the others unhealed
    await Promise.allSettled(legacy.map(registration => registration.unregister()))
    // delete only Workbox's scope-qualified precache for this app; unscoped or
    // foreign caches (including generic names such as asset-cache) stay untouched
    if ((legacy.length || legacyController) && !ownedRegistrations.length && globalThis.caches?.keys && globalThis.caches?.delete) {
      // a rejecting sweep (SecurityError in private browsing, for example)
      // must not abort the heal before the guarded reload
      try {
        for (const key of await caches.keys()) {
          if (key === legacyPrecache) await caches.delete(key)
        }
      } catch {}
    }
    if ((legacy.length || legacyController) && !sessionStorage.getItem(healed)) {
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
  boot.hidden = boot.dataset.state !== 'crashed'
} catch {
  observed.state = 'failed'
  if (boot.dataset.state !== 'crashed') {
    boot.dataset.state = 'failed'
    status.textContent = t.failed
    retry.hidden = false
  }
  console.error('Rune web bootstrap failed')
}
