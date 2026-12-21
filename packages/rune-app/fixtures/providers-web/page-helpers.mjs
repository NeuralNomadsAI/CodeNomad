import assert from 'node:assert/strict'
import {activateControl} from '../../../../scripts/rune/web-chromium.mjs'
import {configFile} from './context.mjs'

export async function setupPageHooks(page, ctx) {
  if (ctx.configFiles) {
    // Drop the page's receipt after the PUT settles. A socket reset on a reused
    // connection would instead make Chromium retry the idempotent PUT itself.
    await page.route(`**${configFile}`, async route => {
      if (route.request().method() !== 'PUT') return route.continue()
      const response = await route.fetch({maxRetries:0})
      if (response.status() === 409) return route.fulfill({response})
      assert.equal(response.status(),204)
      await route.abort('failed')
    })
  }
  if (ctx.about) {
    await page.route('https://raw.githubusercontent.com/**',route=>route.abort())
    await page.addInitScript(() => {
      Object.defineProperty(navigator,'userAgentData',{value:{
        brands:navigator.userAgentData?.brands ?? [],platform:'Windows',mobile:false,
        getHighEntropyValues:async()=>({platformVersion:'15.0.0',architecture:'x86',bitness:'64'}),
      }})
      window.openedInfoLinks = []
      window.open = url => { window.openedInfoLinks.push(String(url)); return null }
      window.diagnosticClipboard = null
      window.rejectDiagnosticClipboard = true
      document.execCommand = () => false // Refuse the legacy copy fallback too.
      Clipboard.prototype.writeText = function(text) {
        if (window.rejectDiagnosticClipboard) return Promise.reject(new DOMException('Fixture refusal','NotAllowedError'))
        window.diagnosticClipboard = text
        return Promise.resolve()
      }
    })
  }
  if (ctx.notifications) await page.addInitScript(() => {
    window.permissionGestures = []
    window.Notification = class {
      static permission = 'default'
      static requestPermission() {
        window.permissionGestures.push(navigator.userActivation.isActive)
        this.permission = 'granted'
        return Promise.resolve(this.permission)
      }
    }
  })
  if (ctx.remoteAccess) await page.addInitScript(() => {
    Clipboard.prototype.writeText = function(text) {
      if (window.rejectPairingCopy) return Promise.reject(new DOMException('Fixture refusal','NotAllowedError'))
      window.pairingClipboard = text
      return Promise.resolve()
    }
  })
}

export function createPageHelpers(page) {
  // The canvas also exposes a separate active-descendant proxy for the focused control.
  const controls = page.locator('[data-rune-a11y]')
  const clickMenuItem = name => activateControl(page,controls.getByRole('menuitem',{name,exact:true}),{timeout:15000})
  const click = name => name === 'Settings'
    ? activateControl(page,controls.getByRole('button',{name:/^More actions/}).first(),{timeout:15000})
        .then(() => clickMenuItem('Settings'))
    : activateControl(page,controls.getByRole('button',{name,exact:true}),{timeout:15000})
  const afterPaint = () => page.evaluate(() => new Promise(resolve =>
    requestAnimationFrame(() => requestAnimationFrame(resolve))))
  const radio = name => controls.getByRole('radio',{name,exact:true})
  const pick = async (label,name) => {
    await controls.getByRole('combobox',{name:label,exact:true,disabled:false}).press('Enter')
    await controls.getByRole('option',{name,exact:true}).press('Enter')
  }
  const section = name => pick('Settings sections',name)
  const visible = name => page.getByText(name,{exact:true}).waitFor({state:'attached',timeout:15000})
  const mirrorTextbox = label => controls.locator(`[role="textbox"][aria-label="${label}"]`)
  const focusField = async label => {
    const mirror = mirrorTextbox(label)
    const enabledMirror = controls.locator(`[role="textbox"][aria-label="${label}"]:not([disabled],[aria-disabled="true"])`)
    const focused = page.locator('textarea:focus').and(page.getByRole('textbox',{name:label,exact:true}))
    if (!await focused.count()) {
      await enabledMirror.waitFor({state:'attached',timeout:15000})
      await enabledMirror.evaluate(el => el.click())
      await focused.waitFor({state:'attached',timeout:15000})
    }
    await mirror.waitFor({state:'detached',timeout:15000})
    assert.equal(await page.getByRole('textbox',{name:label,exact:true}).count(),1,`Focused textbox ${label} must not duplicate its mirror`)
    return focused
  }
  const fillField = async (label, value) => {
    const focused = await focusField(label)
    await focused.fill(value)
  }
  return {controls,click,clickMenuItem,afterPaint,radio,pick,section,visible,mirrorTextbox,focusField,fillField}
}
