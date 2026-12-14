import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import test from 'node:test'
import {createContext, runInContext} from 'node:vm'

const script = readFileSync(new URL('../../../crates/codenomad-desktop-webview/src/comment.js', import.meta.url), 'utf8')

function select(fields) {
  class Element {
    localName = 'button'
    getAttribute(name) { return fields[name] ?? null }
  }
  let click
  const page = createContext({
    Element,
    location: new URL('https://example.test/'),
    CSS: {escape: id => id},
    document: {createElement: () => ({}), documentElement: {append() {}}},
    window: {addEventListener(type, handler) { if (type === 'click') click = handler }},
  })
  runInContext(script, page)
  const target = Object.assign(new Element(), fields)
  click({isTrusted: true, target, preventDefault() {}, stopImmediatePropagation() {}})
  return JSON.parse(runInContext(script, page))
}

for (const [source, field, limit, prefix = ''] of [
  ['textContent', 'text', 120],
  ['role', 'role', 128],
  ['aria-label', 'ariaLabel', 256],
  ['id', 'selector', 512, 'button#'],
]) {
  test(`preview comment ${field} keeps whole characters within ${limit} UTF-16 units`, () => {
    const base = 'a'.repeat(limit - prefix.length - 2)
    assert.equal(select({[source]: base + '😀x'})[field], prefix + base + '😀')
    assert.equal(select({[source]: base + 'x😀'})[field], prefix + base + 'x')
  })
}

test('preview comment omits missing text and attributes', () => {
  const selection = select({textContent: null})
  for (const field of ['text', 'role', 'ariaLabel']) assert.ok(!(field in selection))
})
