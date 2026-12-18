import assert from 'node:assert/strict'
import {writeFile} from 'node:fs/promises'
import path from 'node:path'
import {browseProject} from '../web-launcher.mjs'
import {mobileTabBar} from '../web-mobile.mjs'
import {openSessionSearch} from '../web-live.mjs'
import {themeMetric} from '../web-shell.mjs'

export async function connectAndCheckMobile({
  page,
  context,
  values,
  messages,
  palette,
  out,
  name,
  colorScheme,
  width,
  recallScene,
  searchOnly,
  controls,
  tap,
  attestedGet,
  routes,
  gates,
  flushTouches,
  forbiddenRequests,
  errors,
  touches,
}) {
  const {press, sessions, openSessions, row} = controls
  let tabBar
  let linkedAcrossSwitch
  let linkedContinuationRecovered

  await press(messages['folderSelection.servers.dialog.connect'])
  await Promise.all([
    values.mobile &&
      page.waitForResponse(response => {
        const req = response.request()
        if (req.method() !== 'PATCH' || new URL(response.url()).pathname !== '/api/storage/state/ui') return false
        const windows = req.postDataJSON()?.deviceTabs?.mobile?.windows ?? {}
        return response.ok() && Object.values(windows).some(w => w.open.some(tab => tab.path === values.project))
      }),
    browseProject(page, messages, values.project, (target, label, role) => press(label, role, target)),
  ])
  const folderBrowse = true

  if (values.mobile) {
    const state = await attestedGet('/api/storage/state/ui', context)
    assert(state.ok, 'Read paired phone history')
    const phone = (await state.json()).deviceTabs?.mobile
    assert.equal(phone?.os, 'web')
    assert(
      phone.open.some(tab => tab.path === values.project && phone.rows?.[tab.key]?.path === tab.path),
      'An open browser project must also appear in phone recents',
    )
  }

  if (values.mobile && !recallScene) {
    const right = messages['window.menu.rightPanel']
    const drawer = page.getByRole('region', {name: right, exact: true})
    const toggle = page.getByRole('button', {name: right, exact: true})
    if ((await toggle.getAttribute('aria-expanded')) !== 'true') await press(right)
    await drawer.waitFor()
    const sourceHeight = themeMetric(palette, colorScheme, 'tabActive', 'height')
    const rightTablist = drawer.getByRole('tablist', {name: messages['instanceShell.rightPanel.tabs.ariaLabel'], exact: true})
    await rightTablist.waitFor()
    const tabHeights = []
    for (const key of ['status', 'files']) {
      const tab = rightTablist.getByRole('tab', {name: messages[`instanceShell.rightPanel.tabs.${key}`], exact: true})
      await tab.waitFor()
      const box = await tab.boundingBox()
      assert(box && Math.abs(box.height - sourceHeight) <= 1, `${key}: height ${box?.height}, Solid ${sourceHeight}`)
      tabHeights.push({key, height: box.height})
    }
    await page.screenshot({path: path.join(out, `${name}-${colorScheme}-right-panel.png`), scale: 'css'})
    await writeFile(
      path.join(out, `${name}-${colorScheme}-right-panel.json`),
      JSON.stringify({sourceHeight, tabHeights, tablistGrouped: true}),
    )
    await press(right)
    await drawer.waitFor({state: 'hidden'})
    const projectTablist = page.getByRole('tablist', {name: messages['instanceShell.rightPanel.customize.tabs'], exact: true})
    await projectTablist.waitFor()
    await projectTablist.getByRole('tab', {name: path.basename(values.project), exact: true, selected: true}).waitFor()
    tabBar = await mobileTabBar(page, [
      messages['instanceTabs.new.ariaLabel'],
      messages['messageItem.actions.more'],
    ])
    const permission = page.getByRole('button', {
      name: messages['settings.notifications.requestPermission.action'],
      exact: true,
    })
    assert.equal(await permission.count(), 0, 'Notification permission belongs in Preferences, not the tab bar')
    const tabBarOverflow = page
      .getByRole('button', {name: messages['messageItem.actions.more'], exact: true, disabled: false})
      .first()
    await press(messages['messageItem.actions.more'], 'button', tabBarOverflow)
    await press(messages['settings.title'], 'menuitem')
    await press(messages['settings.navigationAriaLabel'], 'combobox')
    await press(messages['settings.nav.notifications'], 'option')
    await permission.waitFor({state: 'attached'})
    assert.equal(await permission.count(), 1)
    await press(messages['settings.close'])
    await permission.waitFor({state: 'detached'})
    await writeFile(
      path.join(out, `${name}-${colorScheme}-tab-bar.json`),
      JSON.stringify({tabBar, permissionOnlyInPreferences: true}, null, 2),
    )
  } else if (values.mobile) {
    await page.getByRole('tab', {name: path.basename(values.project), exact: true, selected: true}).waitFor()
  }

  await openSessions()

  if (values.mobile && !recallScene) {
    await row('Existing history').waitFor()
    if (colorScheme === 'dark') {
      await gates.linkedRequested
      await press(messages['instanceTabs.new.ariaLabel'])
      const blank = page.getByRole('tab', {name: messages['newTab.title'], exact: true})
      await page.waitForFunction(
        tab => [...document.querySelectorAll('[role=tab][aria-selected=true]')].some(el => el.textContent === tab),
        messages['newTab.title'],
      )
      assert.equal(await blank.getAttribute('aria-selected'), 'true')
      await writeFile(
        path.join(out, `${name}-${colorScheme}-tab-bar.json`),
        JSON.stringify({tabBar, permissionOnlyInPreferences: true, newTabSelected: true}, null, 2),
      )
      const continuation = page.waitForResponse(response => {
        const requested = new URL(response.url())
        return (
          requested.pathname.endsWith('/instance/api/session') &&
          requested.searchParams.has('cursor') &&
          requested.searchParams.get('directory') === path.join(path.dirname(values.project), 'linked') &&
          response.ok()
        )
      })
      void continuation.catch(() => {})
      gates.releaseLinked()
      await continuation
      const projectName = path.basename(values.project)
      const strip = page.getByRole('tablist', {name: messages['instanceShell.rightPanel.customize.tabs'], exact: true})
      const projectTab = strip.getByRole('tab', {name: projectName, exact: true})
      // Selecting the new tab scrolls the leading edge of the project tab out of the strip.
      const [bar, tab] = await Promise.all([strip.boundingBox(), projectTab.boundingBox()])
      const start = Math.max(bar.x, tab.x, 0)
      const end = Math.min(bar.x + bar.width, tab.x + tab.width, width)
      assert(end > start, 'The project tab must remain reachable')
      await tap((start + end) / 2, tab.y + tab.height / 2, {label: projectName, role: 'tab'})
      await strip.getByRole('tab', {name: projectName, exact: true, selected: true}).waitFor()
      await openSessions()
      linkedAcrossSwitch = true
    } else {
      gates.releaseLinked()
    }
    await row('Linked checkout session').waitFor()
    if (gates.failLinkedPage) {
      await sessions.getByText(messages['rune.list_error'], {exact: true}).waitFor()
      assert.equal(await row('Linked checkout next page').count(), 0, 'The acquired first page remains visible after the failed continuation')
      await press(messages['sessionList.loadError.retry'])
    }
    await row('Linked checkout next page').waitFor()
    if (gates.failLinkedPage) {
      assert(gates.linkedReads[1])
      assert.deepEqual(gates.linkedReads, [null, gates.linkedReads[1], gates.linkedReads[1]], 'Refresh resumes the precise linked cursor')
      linkedContinuationRecovered = true
    }
    assert.equal(await row('Another session').count(), 0)
    const searchEditor = await openSessionSearch(page, sessions, messages, tap)
    await searchEditor.fill('Another session')
    await row('Another session').waitFor()
    assert(routes.some(entry => entry.query.includes('search=Another+session')), 'Use the native search before loading the next ordinary page')
    await press(messages['sessionList.filter.ariaLabel'])
    await row('Existing history').waitFor()
    gates.nextPage.resolve()
    if (searchOnly) {
      await flushTouches()
      assert.deepEqual(forbiddenRequests, [])
      assert.deepEqual(errors, [])
      return {
        earlyRecord: {name, colorScheme, sessionSearchOpened: true, routes, touches},
        folderBrowse,
        tabBar,
        linkedAcrossSwitch,
        linkedContinuationRecovered,
      }
    }
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))
  }

  return {
    earlyRecord: null,
    folderBrowse,
    tabBar,
    linkedAcrossSwitch,
    linkedContinuationRecovered,
  }
}

export async function selectInitialSessions({page, values, messages, recallScene, controls, gates}) {
  const {present, row, select, reading} = controls
  if (!values['history-search']) {
    gates.releaseLinked?.()
    await row('Another session').waitFor()
    if (values.mobile && !recallScene) {
      await select('Linked checkout next page', 'ses_linked_next')
      await page.getByText('Linked checkout answer', {exact: true}).waitFor()
    }
    if (recallScene) {
      await select('Existing history', 'ses_existing')
      await reading()
    }
    await select('Another session', 'ses_another')
    await page.waitForFunction(
      () =>
        document.querySelector('[data-rune-a11y]')?.textContent.includes('Another session') &&
        !document.querySelector('[data-rune-a11y]')?.textContent.includes('Existing project history'),
    )
    if (recallScene) {
      gates.setHoldRecall(true)
      const composer = page.getByRole('group', {name: messages['rune.prompt'], exact: true})
      await present()
      const field = await composer.boundingBox()
      await page.touchscreen.tap(field.x + field.width / 2, field.y + 20)
      await page.locator('textarea:focus').waitFor({state: 'attached'})
      let timer
      try {
        assert.equal(
          await Promise.race([
            gates.recallHeld,
            new Promise((_, reject) => {
              timer = setTimeout(() => reject(Error('The focused composer did not request project history')), 15000)
            }),
          ]),
          200,
        )
      } finally {
        clearTimeout(timer)
      }
    }
  }
  await select('Existing history', 'ses_existing')
  await reading()
}
