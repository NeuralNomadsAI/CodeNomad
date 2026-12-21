import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {test} from 'node:test'
import {pairShell, shell, themeCss, themeMetric, themeNumbers, webManifest} from './web-shell.mjs'

test('HTML escapes catalogue values, enables viewport-fit=cover, and preserves browser zoom', () => {
  const html = shell({title: '<title>', failed: '"<error>', loading: '<loading>', retry: '<retry>'}, 'rtl', 'he')
  assert(html.includes('lang="he"') && html.includes('dir="rtl"'))
  assert(shell({title: 'CodeNomad'}, 'ltr').includes('lang="en"'))
  assert(html.includes('&lt;title&gt;') && html.includes('&quot;&lt;error&gt;'))
  assert(html.includes('content="width=device-width,initial-scale=1,viewport-fit=cover,interactive-widget=resizes-content"'))
  assert(!html.includes('user-scalable=no') && !html.includes('maximum-scale=1'))

  const pairHtml = pairShell({title: '<pair>', heading: '<head>', guidance: '"guide"'}, '', '')
  assert(pairHtml.includes('&lt;pair&gt;') && pairHtml.includes('&lt;head&gt;') && pairHtml.includes('&quot;guide&quot;'))
  assert(pairHtml.includes('content="width=device-width,initial-scale=1,viewport-fit=cover"'))
  assert(!pairHtml.includes('user-scalable=no') && !pairHtml.includes('maximum-scale=1'))
})
test('the normal and unread favicons are ordinary PNG assets and PWA manifest uses credentials', () => {
  const html = shell({title: 'CodeNomad'}, 'ltr')
  assert(html.includes('type="image/png" href="./favicon.png" data-unread-href="./favicon-unread.png"'))
  assert(html.includes('<link rel="manifest" href="./manifest.webmanifest" crossorigin="use-credentials">'))
  assert(html.includes('<link rel="apple-touch-icon" href="./icon-192.png">'))
  const manifest = JSON.parse(webManifest({title: 'CodeNomad'}, {strings: {dark: {'surface-canvas': '#18181b'}}}))
  assert.equal(manifest.name, 'CodeNomad')
  assert.equal(manifest.start_url, './')
  assert.equal(manifest.display, 'standalone')
  assert.equal(manifest.icons.length, 2)
})
test('web boot theme uses both generated appearances and refuses CSS injection', async () => {
  const theme = JSON.parse(await readFile(new URL('../../crates/rune-theme-codenomad/assets/theme.json', import.meta.url), 'utf8'))
  const css = themeCss(theme)
  assert(css.includes(`--surface-canvas:${theme.strings.light['surface-canvas']}`))
  assert(css.includes(`--surface-canvas:${theme.strings.dark['surface-canvas']}`))
  assert(css.includes('(prefers-color-scheme:dark)'))
  const invalid = structuredClone(theme)
  invalid.strings.light['surface-canvas'] = 'red;}body{display:none'
  assert.throws(() => themeCss(invalid), /Unsafe CSS token/)
})
test('web theme CSS stays in exact sync with web-shell.css', async () => {
  const [themeRaw, shellCss] = await Promise.all([
    readFile(new URL('../../crates/rune-theme-codenomad/assets/theme.json', import.meta.url), 'utf8'),
    readFile(new URL('../../crates/rune-theme-codenomad/assets/web-shell.css', import.meta.url), 'utf8'),
  ])
  const theme = JSON.parse(themeRaw)
  const css = themeCss(theme)
  const used = new Set([...shellCss.matchAll(/var\((--[a-zA-Z0-9_-]+)\)/g)].map(match => match[1]))
  const [rootBlock, darkBlock] = css.trim().split('\n')
  const definedIn = block => [...block.matchAll(/(--[a-zA-Z0-9_-]+):/g)].map(match => match[1])
  const rootDefined = definedIn(rootBlock)
  const darkDefined = definedIn(darkBlock)
  const defined = new Set([...rootDefined, ...darkDefined])

  assert.deepEqual([...defined].sort(), [...used].sort())
  assert.deepEqual([...rootDefined].sort(), [...used].sort())
  assert.deepEqual(
    [...darkDefined].sort(),
    Object.keys(theme.strings.dark).map(key => `--${key}`).sort(),
  )
  assert(!defined.has('--font-family-mono'))
})
test('themeNumbers and themeMetric resolve shared tokens and honor mode overrides', async () => {
  const theme = JSON.parse(await readFile(new URL('../../crates/rune-theme-codenomad/assets/theme.json', import.meta.url), 'utf8'))
  for (const appearance of ['light', 'dark']) {
    const numbers = themeNumbers(theme, appearance)
    assert.deepEqual(numbers, theme.numbers.shared)
    assert.equal(themeMetric(theme, appearance, 'tabActive', 'height'), theme.metrics.shared.tabActive.height)
  }

  const overridden = structuredClone(theme)
  overridden.numbers.dark = {'space-md': 0}
  overridden.metrics.dark = {button: {borderTopWidth: 0}}
  assert.equal(themeNumbers(overridden, 'dark')['space-md'], 0)
  assert.equal(themeNumbers(overridden, 'dark')['space-sm'], theme.numbers.shared['space-sm'])
  assert.equal(themeNumbers(overridden, 'light')['space-md'], theme.numbers.shared['space-md'])
  assert.equal(themeMetric(overridden, 'dark', 'button', 'borderTopWidth'), 0)
  assert.equal(themeMetric(overridden, 'dark', 'input', 'outlineWidth'), theme.metrics.shared.input.outlineWidth)
  assert.equal(themeMetric(overridden, 'light', 'button', 'borderTopWidth'), theme.metrics.shared.button.borderTopWidth)

  assert.throws(() => themeNumbers({numbers: {}}, 'dark'), /Missing generated theme numbers/)
  assert.throws(() => themeMetric(theme, 'dark', 'button', 'nonexistentProp'), /Missing generated theme metric/)
})
