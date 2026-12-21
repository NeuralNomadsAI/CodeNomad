// Push-only Service Worker for CodeNomad Web/PWA (VAPID Web Push).
// Intentionally registers no `fetch` listener so it never caches or intercepts app loading.
// Replaced from the shared locale catalogues by scripts/rune/bundle-web.mjs.
const messages = __RUNE_WEB_PUSH_MESSAGES__
const ROUTE_TOKEN_RE = /^[A-Za-z0-9_-]{16,128}$/

function pickMessages() {
  const locales = Object.keys(messages)
  const requested = [...(self.navigator?.languages ?? []), self.navigator?.language, 'en']
  const locale = requested.filter(Boolean).map(candidate => {
    const normalized = String(candidate).trim().replaceAll('_', '-').toLowerCase()
    const language = normalized.split('-')[0]
    return locales.find(tag => tag.toLowerCase() === normalized)
      ?? locales.find(tag => tag === language)
      ?? (language === 'zh' ? 'zh-Hans' : undefined)
  }).find(Boolean) ?? 'en'
  return messages[locale] ?? messages.en
}

function validRouteToken(value) {
  return typeof value === 'string' && ROUTE_TOKEN_RE.test(value) ? value : null
}

function parseAlert(data) {
  if (!data) return null
  let parsed = null
  try {
    parsed = data.json()
  } catch {
    return null
  }
  if (!parsed || typeof parsed !== 'object' || parsed.v !== 1) return null
  const kind = parsed.kind
  if (kind !== 'direct_message' && kind !== 'needs_input' && kind !== 'session_done') return null
  const tag = typeof parsed.tag === 'string' && parsed.tag.length > 0 && parsed.tag.length <= 64
    ? parsed.tag
    : `codenomad-${kind}`
  const routeToken = validRouteToken(parsed.routeToken)
  return {kind, tag, routeToken}
}

self.addEventListener('install', () => {
  self.skipWaiting()
})

self.addEventListener('activate', event => {
  event.waitUntil(self.clients.claim())
})

self.addEventListener('push', event => {
  const alert = parseAlert(event.data)
  if (!alert) return
  const t = pickMessages()
  const body = alert.kind === 'direct_message'
    ? t.directMessage
    : alert.kind === 'needs_input'
      ? t.needsInput
      : t.sessionDone
  // Privacy invariant: OS push banners show only static localized labels, never server text or IDs.
  event.waitUntil(
    self.registration.showNotification(t.title, {
      body,
      tag: alert.tag,
      renotify: true,
      icon: './icon-192.png',
      badge: './favicon.png',
      data: {
        kind: alert.kind,
        routeToken: alert.routeToken,
      },
    }),
  )
})

self.addEventListener('notificationclick', event => {
  event.notification.close()
  const routeToken = validRouteToken(event.notification?.data?.routeToken)
  const scope = self.registration?.scope ?? new URL('./', self.location.href).href
  event.waitUntil((async () => {
    const list = await self.clients.matchAll({type: 'window', includeUncontrolled: true})
    const sameScope = list.filter(
      client => typeof client?.url === 'string'
        && client.url.startsWith(scope)
        && !client.url.startsWith(`${scope}remote-pair`),
    )
    const target = sameScope.find(client => client.focused)
      ?? sameScope.find(client => client.visibilityState === 'visible')
      ?? sameScope[0]
    if (target) {
      try { await target.focus() } catch {}
      if (routeToken && typeof target.postMessage === 'function') {
        target.postMessage({type: 'codenomad.push.open', routeToken})
      }
      return
    }
    // Pass the opaque route token in the URL fragment so it is never sent in HTTP requests or logs.
    const url = new URL(routeToken ? `./#push=${routeToken}` : './', scope).href
    if (typeof self.clients.openWindow === 'function') {
      await self.clients.openWindow(url)
    }
  })())
})

self.addEventListener('pushsubscriptionchange', event => {
  const scope = self.registration?.scope ?? new URL('./', self.location.href).href
  event.waitUntil((async () => {
    const list = await self.clients.matchAll({type: 'window', includeUncontrolled: true})
    for (const client of list) {
      if (
        typeof client?.url === 'string'
        && client.url.startsWith(scope)
        && !client.url.startsWith(`${scope}remote-pair`)
        && typeof client.postMessage === 'function'
      ) {
        client.postMessage({type: 'codenomad.push.subscriptionChanged'})
      }
    }
  })())
})
