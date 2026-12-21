import assert from 'node:assert/strict'

const SHARED_WEB_TOKENS = [
  'button-padding-x',
  'button-padding-y',
  'button-radius',
  'control-height',
  'font-family-sans',
  'font-size-base',
  'font-size-lg',
  'line-height-normal',
  'space-md',
  'space-sm',
  'space-xl',
]
const MODE_WEB_TOKENS = [
  'border-base',
  'focus-ring-color',
  'surface-canvas',
  'surface-control',
  'surface-overlay',
  'text-muted',
  'text-primary',
]

export function themeNumbers(theme, appearance) {
  const shared = theme?.numbers?.shared
  const scoped = theme?.numbers?.[appearance]
  assert(
    (shared && typeof shared === 'object') || (scoped && typeof scoped === 'object'),
    `Missing generated theme numbers for appearance: ${appearance}`,
  )
  return {...shared, ...scoped}
}

export function themeMetric(theme, appearance, group, prop) {
  const value = theme?.metrics?.[appearance]?.[group]?.[prop] ?? theme?.metrics?.shared?.[group]?.[prop]
  assert(value !== undefined && value !== null, `Missing generated theme metric: ${group}.${prop} (${appearance})`)
  return value
}

export function themeCss(theme) {
  const pick = (source, keys) => keys.map(key => {
    const value = source?.[key]
    assert(typeof value === 'string' && value.length > 0, `Missing generated web theme token: ${key}`)
    return [key, value]
  })
  const metrics = appearance => ({
    'web-button-border-width': `${themeMetric(theme, appearance, 'button', 'borderTopWidth')}px`,
    'web-outline-width': `${themeMetric(theme, appearance, 'input', 'outlineWidth')}px`,
    'web-outline-offset': `${themeMetric(theme, appearance, 'input', 'outlineOffset')}px`,
  })
  const format = entries => entries.map(([key, value]) => {
    assert(/^[a-zA-Z0-9_-]+$/.test(key) && !/[{}<>]/.test(value), `Unsafe CSS token: ${key}`)
    return `--${key}:${value};`
  }).join('')
  const lightMetrics = metrics('light')
  const darkMetrics = metrics('dark')
  const root = [
    ...pick(theme.strings.shared, SHARED_WEB_TOKENS),
    ...pick(theme.strings.light, MODE_WEB_TOKENS),
    ...Object.entries(lightMetrics),
  ]
  const dark = [
    ...pick(theme.strings.dark, MODE_WEB_TOKENS),
    ...Object.entries(darkMetrics).filter(([key, value]) => value !== lightMetrics[key]),
  ]
  return `:root{color-scheme:light;${format(root)}}\n@media(prefers-color-scheme:dark){:root{color-scheme:dark;${format(dark)}}}\n`
}
export const escapeHtml = value => String(value).replace(/[&<>"']/g, c => ({'&':'&amp;', '<':'&lt;', '>':'&gt;', '"':'&quot;', "'":'&#39;'}[c]))
export function shell(messages, direction, locale = 'en') {
  return `<!doctype html>
<html lang="${escapeHtml(locale)}" dir="${escapeHtml(direction)}">
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover,interactive-widget=resizes-content">
<meta name="color-scheme" content="light dark"><meta name="apple-mobile-web-app-capable" content="yes"><meta name="mobile-web-app-capable" content="yes"><title>${escapeHtml(messages.title)}</title>
<link id="rune-favicon" rel="icon" type="image/png" href="./favicon.png" data-unread-href="./favicon-unread.png">
<link rel="apple-touch-icon" href="./icon-192.png"><link rel="manifest" href="./manifest.webmanifest" crossorigin="use-credentials">
<link rel="stylesheet" href="./theme.css"><link rel="stylesheet" href="./shell.css">
<link rel="preload" href="./app_bg.wasm" as="fetch" type="application/wasm" crossorigin="anonymous"></head>
<body><div id="rune-boot" role="status" aria-live="polite" data-state="loading" data-failure="${escapeHtml(messages.failed)}">
<span id="rune-status">${escapeHtml(messages.loading)}</span><button id="rune-retry" hidden>${escapeHtml(messages.retry)}</button></div>
<script type="module" src="./boot.js"></script></body></html>\n`
}
export function webManifest(messages, theme) {
  const bg = theme?.strings?.dark?.['surface-canvas'] ?? '#141414'
  const title = String(messages?.title ?? 'CodeNomad')
  return JSON.stringify({
    name: title,
    short_name: title,
    start_url: './',
    scope: './',
    display: 'standalone',
    background_color: bg,
    theme_color: bg,
    icons: [
      {src: './icon-192.png', sizes: '192x192', type: 'image/png', purpose: 'any'},
      {src: './icon-512.png', sizes: '512x512', type: 'image/png', purpose: 'any'},
    ],
  }, null, 2) + '\n'
}
export function pairShell(messages, css, script) {
  return `<!doctype html>
<html lang="en" dir="ltr">
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="referrer" content="no-referrer"><meta name="color-scheme" content="light dark">
<title>${escapeHtml(messages.title)}</title><style>${css}</style></head>
<body class="rune-pair"><main><h1>${escapeHtml(messages.heading)}</h1>
  <p id="pair-guidance">${escapeHtml(messages.guidance)}</p>
  <button id="pair-request" type="button" hidden></button>
  <button id="pair-request-info" type="button" aria-expanded="false" aria-controls="pair-request-help" hidden>ⓘ</button>
  <p id="pair-request-help" hidden></p>
  <p id="pair-code" hidden><span></span> <bdi dir="ltr"></bdi></p><p id="pair-status" role="status"></p></main>
<script type="module">${script}</script></body></html>\n`
}
