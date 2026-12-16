import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {test} from 'node:test'
import {checkDrawerTabs, openRightDrawer} from './web-mobile-drawers.mjs'

const m = JSON.parse(await readFile(new URL('../../crates/rune-theme-codenomad/assets/catalogues/fr.json', import.meta.url), 'utf8'))
const files = m['instanceShell.rightPanel.tabs.files']
const status = m['instanceShell.rightPanel.tabs.status']
const customize = m['instanceShell.rightPanel.customize.toggle']
const right = m['window.menu.rightPanel']

test('the connected image is checked before either floating drawer hides the conversation', async () => {
  let opened = null
  const left = m['window.menu.leftPanel']
  const events = []
  const mirror = {
    getByRole: (role, options) => ({waitFor: () => {
      assert.equal(opened, null)
      assert.equal(role, 'img')
      assert.deepEqual(options, {name: m['instanceShell.connection.connected'], exact: true})
      events.push('connected')
    }}),
  }
  const press = async target => {
    opened = target
    events.push(target)
  }
  const waitExpanded = async (target, expanded) => assert.equal(opened === target, expanded)
  await openRightDrawer({mirror, left, right, m, press, waitExpanded})
  assert.deepEqual(events, ['connected', left, right])
})

function freshDrawer({ignoreSelection = false, ignoreArrow = false, skipCustomize = false} = {}) {
  let selected = files, focused = right
  const arrows = []
  const page = {
    evaluate: async () => ({role: focused === customize || focused === right ? 'button' : 'tab', label: focused}),
    keyboard: {press: async key => {
      if (key === 'Tab') {
        if (focused === right) focused = skipCustomize ? selected : customize
        else if (focused === customize) focused = selected
        else focused = m['gitPanel.worktree']
        return
      }
      assert.equal(key, 'ArrowRight')
      arrows.push({focused, selected})
      focused = focused === status ? files : status
      if (!ignoreArrow) selected = focused
    }},
  }
  const region = {
    getByRole(role, {name}) {
      assert.equal(role, 'tab')
      return {name, getAttribute: async attr => {
        assert.equal(attr, 'aria-selected')
        return String(selected === name)
      }}
    },
  }
  const press = async tab => {
    focused = tab.name
    if (!ignoreSelection) selected = focused
  }
  return {arrows, run: () => checkDrawerTabs(page, region, m, press, async () => {})}
}

test('a fresh drawer tabs through Customize to Files and returns from the selected Status tab', async () => {
  const drawer = freshDrawer()
  assert.deepEqual(await drawer.run(), {role: 'tab', label: files})
  assert.deepEqual(drawer.arrows, [{focused: status, selected: status}])
})

test('skipping the Customize stop fails before the tab interaction', async () => {
  const drawer = freshDrawer({skipCustomize: true})
  await assert.rejects(drawer.run(), /Expected focus on Personnaliser/)
  assert.deepEqual(drawer.arrows, [])
})

test('focus alone cannot stand in for selection before or after ArrowRight', async () => {
  const drawer = freshDrawer({ignoreSelection: true})
  await assert.rejects(drawer.run(), /Expected selection on Statut/)
  assert.deepEqual(drawer.arrows, [])
  await assert.rejects(freshDrawer({ignoreArrow: true}).run(), /Expected selection on Fichiers/)
})
