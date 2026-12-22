import assert from 'node:assert/strict'
import path from 'node:path'
import {bundleAssetPaths, workspacePolicy} from './web-workspace-policy.mjs'
import {openTypedProject} from './web-launcher.mjs'

function samePath(a, b) {
  if (typeof a !== 'string' || typeof b !== 'string') return false
  return process.platform === 'win32'
    ? a.replaceAll('\\', '/').toLowerCase() === b.replaceAll('\\', '/').toLowerCase()
    : a === b
}

const activeDescendant = page => page.evaluate(() => {
  const active = document.activeElement
  const id = active?.getAttribute('aria-activedescendant')
  const el = (id && document.getElementById(id)) || active
  const role = el?.getAttribute('role')
    ?? (el?.localName === 'button' ? 'button' : el?.localName === 'input' && el.type === 'search' ? 'searchbox' : null)
  return {role, label: el?.getAttribute('aria-label') || el?.textContent?.trim()}
})

const focusedSearchInput = (page, name) =>
  page.locator('input[type="search"]:focus').and(page.getByRole('searchbox', {name, exact: true}))

// Rune's web a11y mirror omits the focused field's mirror textbox on its next
// coalesced/deferred flush (250 ms commit coalesce, or 750 ms max scroll defer + 250 ms idle).
const FILES_SEARCH_MIRROR_SYNC_MS = 1200

export async function isOwnedFilesSearchInput({page, rightRegion, m, cur}) {
  const filesTabLabel = m['instanceShell.rightPanel.tabs.files']
  const filesSearchLabel = m['files.contentSearch.ariaLabel']
  if (!filesTabLabel || !filesSearchLabel) return false
  const isSearchStop = stop => stop?.role === 'searchbox' && stop?.label === filesSearchLabel
  if (!isSearchStop(cur)) return false
  const filesTab = rightRegion.getByRole('tab', {name: filesTabLabel, exact: true})
  const filesRegion = rightRegion.getByRole('region', {name: filesTabLabel, exact: true})
  const filesSearch = filesRegion.getByRole('search', {name: filesSearchLabel, exact: true})
  const mirrorTextbox = filesSearch.getByRole('textbox', {name: filesSearchLabel, exact: true})
  const searchboxes = page.getByRole('searchbox', {name: filesSearchLabel, exact: true})
  const focusedSearch = focusedSearchInput(page, filesSearchLabel)
  const hasOwnedSearch = async () => (
    (await rightRegion.count()) === 1 &&
    (await filesTab.count()) === 1 &&
    (await filesTab.getAttribute('aria-selected')) === 'true' &&
    (await filesRegion.count()) === 1 &&
    (await filesSearch.count()) === 1 &&
    (await searchboxes.count()) === 1 &&
    (await focusedSearch.count()) === 1
  )
  if (!(await hasOwnedSearch())) return false
  const mirrorCount = await mirrorTextbox.count()
  if (mirrorCount === 0) return true
  if (mirrorCount !== 1) return false
  try {
    await mirrorTextbox.waitFor({state: 'detached', timeout: FILES_SEARCH_MIRROR_SYNC_MS})
  } catch (error) {
    if (error?.name === 'TimeoutError') return false
    throw error
  }
  return isSearchStop(await activeDescendant(page)) &&
    (await hasOwnedSearch()) &&
    (await mirrorTextbox.count()) === 0
}

export async function isInsideRightRegion({page, rightRegion, m, cur}) {
  if (!cur?.role || !cur?.label) return false
  if (cur.role === 'searchbox') {
    return isOwnedFilesSearchInput({page, rightRegion, m, cur})
  }
  if ((await page.locator('input:focus, textarea:focus').count()) > 0) return false
  return (await rightRegion.getByRole(cur.role, {name: cur.label, exact: true}).count()) > 0
}

export async function openRightDrawer({mirror, left, right, m, press, waitExpanded}) {
  await waitExpanded(left, false)
  await mirror.getByRole('img', {name: m['instanceShell.connection.connected'], exact: true}).waitFor()
  await press(left)
  await waitExpanded(left, true)
  await press(right)
  await waitExpanded(left, false)
  await waitExpanded(right, true)
}

export async function checkDrawerTabs(page, rightRegion, m, press, flush) {
  const files = m['instanceShell.rightPanel.tabs.files']
  const status = m['instanceShell.rightPanel.tabs.status']
  const tab = name => rightRegion.getByRole('tab', {name, exact: true})
  const checkFocus = async (role, name) => {
    await flush(page)
    const focused = await activeDescendant(page)
    assert.deepEqual(focused, {role, label: name}, `Expected focus on ${name}`)
    if (role === 'tab') assert.equal(await tab(name).getAttribute('aria-selected'), 'true', `Expected selection on ${name}`)
    return focused
  }

  await page.keyboard.press('Tab')
  await checkFocus('button', m['instanceShell.rightPanel.customize.toggle'])
  await page.keyboard.press('Tab')
  const tabFocused = await checkFocus('tab', files)
  await press(tab(status))
  await checkFocus('tab', status)
  await page.keyboard.press('ArrowRight')
  await checkFocus('tab', files)
  return tabFocused
}

export async function mobileDrawersBrowser({values, m, out, browser, storageState, fulfillWorkspaceCreation, restoreRead, writeOutput, recordCleanupError, url, root}) {
  assert(
    browser && typeof fulfillWorkspaceCreation === 'function' && typeof writeOutput === 'function',
    'Attested browser, fulfillWorkspaceCreation, and writeOutput required for mobileDrawersBrowser',
  )
  const assets = await bundleAssetPaths(path.resolve(root, process.env.RUNE_WEB_DIR ?? 'target/rune-web-connected'))
  const linked = path.join(path.dirname(values.project), 'linked')
  const ownedDirectory = dir => samePath(dir, values.project) || samePath(dir, linked)
  let routeError = null
  let cancelled = false
  let closing = false
  let rejectRoute = () => {}
  const routeFailed = new Promise((_, reject) => {
    rejectRoute = reject
  })
  routeFailed.catch(() => {})
  const failRoute = error => {
    cancelled = true
    if (!routeError) {
      routeError = error
      rejectRoute(error)
    }
    proof.errors.push(error?.message ?? String(error))
  }
  const isShutdownError = error =>
    closing && /Target page, context or browser has been closed|Browser has been closed/i.test(error?.message ?? '')
  const proof = {
    runner: 'web-mobile-drawers',
    emulation: 'Chromium Playwright (isMobile+hasTouch), not Android ADB/Gboard',
    origin: url.origin,
    phone: {},
    tablet: {},
    refused: [],
    errors: [],
  }

  const mirror = page => page.locator('[data-rune-a11y]')
  const button = (page, name) => mirror(page).getByRole('button', {name, exact: true})
  const paint = page => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))))
  const flush = async page => {
    await page.waitForTimeout(180)
    await paint(page)
  }
  const resize = async (page, size) => {
    await page.setViewportSize(size)
    await page.waitForFunction(({width, height}) => {
      const canvas = document.querySelector('canvas')?.getBoundingClientRect()
      return canvas && Math.abs(canvas.width - width) < 1 && Math.abs(canvas.height - height) < 1
    }, size)
    await flush(page)
  }
  const press = async locator => {
    await locator.waitFor({state: 'attached'})
    for (const deadline = Date.now() + 20000; await locator.evaluate(el => el.disabled || el.getAttribute('aria-disabled') === 'true');) {
      assert(Date.now() < deadline, 'Control remained disabled')
      await new Promise(resolve => setTimeout(resolve, 20))
    }
    await locator.click({force: true})
  }
  const waitExpanded = async (locator, expected) => {
    await locator.waitFor({state: 'attached'})
    for (const deadline = Date.now() + 10000; (await locator.getAttribute('aria-expanded')) !== String(expected);) {
      assert(Date.now() < deadline, `Expected aria-expanded=${expected}, got ${await locator.getAttribute('aria-expanded')}`)
      await new Promise(resolve => setTimeout(resolve, 25))
    }
  }

  const contexts = []
  const pendingContexts = new Set()
  const inflightRoutes = new Set()
  const createPage = async ({width, height, colorScheme}) => {
    if (cancelled) throw routeError ?? Error('Mobile drawers probe cancelled')
    const policy = workspacePolicy({origin: url.origin, project: values.project, assets, typedFolder: true})
    const task = (async () => {
      const created = await browser.newContext({
        viewport: {width, height},
        deviceScaleFactor: 1,
        colorScheme,
        isMobile: true,
        hasTouch: true,
        storageState,
      })
      if (cancelled) {
        await created.close()
        return null
      }
      contexts.push(created)
      return created
    })()
    pendingContexts.add(task)
    let context
    try {
      context = await task
    } finally {
      pendingContexts.delete(task)
    }
    if (!context || cancelled) throw routeError ?? Error('Mobile drawers probe cancelled')
    await context.route('**/*', route => {
      const handle = (async () => {
        try {
          const req = route.request(), u = new URL(req.url()), p = u.pathname
          const json = await policy.synthetic(req, {mobileDrawers: true})
          const synthetic = json ? {json} : req.method() === 'GET' && req.frame?.().url() === url.href && await restoreRead(req, u, policy)
          if (synthetic) {
            await route.fulfill(synthetic)
            return
          }
          let allowed = await policy.request(req)
          if (!allowed && u.origin === url.origin && (await req.allHeaders()).cookie) {
            const [, id, tail] = p.match(/^\/api\/workspaces\/([^/]+)\/(files|worktrees\/[^/]+\/git-status)$/) ?? []
            const [, nativeId, nativeTail] = p.match(/^\/workspaces\/([^/]+)\/instance\/api\/(location|worktree)$/) ?? []
            if (req.method() === 'GET' && policy.workspaces.has(id)) {
              if (tail === 'files') {
                const keys = [...u.searchParams.keys()]
                allowed = keys.every(k => k === 'directory' || k === 'path') && ownedDirectory(u.searchParams.get('directory')) && ['.', ''].includes(u.searchParams.get('path') ?? '')
              } else {
                allowed = u.search === ''
              }
            } else if (req.method() === 'GET' && policy.workspaces.has(nativeId)) {
              if (nativeTail === 'location') {
                const keys = [...u.searchParams.keys()]
                allowed = keys.length === 1 && keys[0] === 'location[directory]' && ownedDirectory(u.searchParams.get('location[directory]'))
              } else if (nativeTail === 'worktree') {
                allowed = u.search === ''
              }
            }
          }
          if (!allowed) {
            proof.refused.push(`${req.method()} ${p}${u.search}`)
            await route.abort('blockedbyclient')
            return
          }
          if (req.method() === 'POST' && p === '/api/workspaces') {
            await fulfillWorkspaceCreation(route, policy)
            return
          }
          await route.continue()
        } catch (error) {
          if (!isShutdownError(error)) {
            failRoute(error)
            try {
              await route.abort('failed')
            } catch (abortError) {
              if (!isShutdownError(abortError)) {
                proof.errors.push(`route.abort failed: ${abortError?.message ?? String(abortError)}`)
              }
            }
          }
        }
      })()
      inflightRoutes.add(handle)
      handle.finally(() => inflightRoutes.delete(handle))
      return handle
    })
    if (cancelled) throw routeError ?? Error('Mobile drawers probe cancelled')
    const page = await context.newPage()
    if (cancelled) throw routeError ?? Error('Mobile drawers probe cancelled')
    page.setDefaultTimeout(20000)
    page.on('pageerror', error => proof.errors.push(error.message))
    await page.goto(url.href, {waitUntil: 'domcontentloaded', timeout: 60000})
    await page.waitForFunction(() => globalThis.__codenomadRuneBoot?.state === 'ready', undefined, {timeout: 60000})
    await (await page.waitForFunction(() => ['web.handover.done', 'web.gpu.failed', 'web.handover.failed']
      .some(name => performance.getEntriesByName(name).length))).dispose()
    await press(button(page, m['folderSelection.servers.dialog.connect']))
    await openTypedProject(page, m, values.project, press)
    await mirror(page).getByRole('tab', {name: path.basename(values.project), exact: true}).waitFor()
    await button(page, m['window.menu.leftPanel']).waitFor()
    await flush(page)
    return {context, page}
  }

  let primaryError = null
  const runProbe = async () => {
    // 1. Phone portrait start (390x844): floating drawers, IME shrink, rotation, full-width Files, Escape layering, outside tap.
    const phone = await createPage({width: 390, height: 844, colorScheme: 'dark'})
    const page = phone.page
    const left = button(page, m['window.menu.leftPanel'])
    const right = button(page, m['window.menu.rightPanel'])
    await waitExpanded(left, false)
    await waitExpanded(right, false)

    // Open left floating drawer, reveal & focus session search, shrink height (simulated IME).
    await press(left)
    await waitExpanded(left, true)
    const leftRegion = mirror(page).getByRole('region', {name: m['window.menu.leftPanel'], exact: true})
    await leftRegion.waitFor({state: 'attached'})
    const leftBox = await leftRegion.boundingBox()
    assert(leftBox && leftBox.width >= 388, `Floating sessions drawer must fill 390px viewport, got ${JSON.stringify(leftBox)}`)

    await press(button(page, m['sessionList.filter.ariaLabel']))
    await flush(page)
    const searchGroup = leftRegion.getByRole('group', {name: m['sessionList.filter.ariaLabel'], exact: true})
    const searchBox = await searchGroup.getByRole('textbox', {name: m['sessionList.filter.ariaLabel'], exact: true}).boundingBox()
    assert(searchBox && searchBox.width > 100 && searchBox.height > 0, `Search field missing bounds: ${JSON.stringify(searchBox)}`)
    await page.mouse.click(searchBox.x + searchBox.width / 2, searchBox.y + searchBox.height / 2)
    await flush(page)
    const searchInput = focusedSearchInput(page, m['sessionList.filter.ariaLabel'])
    await searchInput.waitFor({state: 'attached'})
    assert.equal(await searchInput.evaluate(el => el.inputMode), 'search')
    assert.equal(await searchInput.getAttribute('enterkeyhint'), 'search')
    await page.keyboard.type('Existing')
    await flush(page)
    assert.equal(await searchInput.inputValue(), 'Existing')

    // Simulated virtual keyboard shrink (same width 390, height 844 -> 350): drawer & search focus must survive.
    await resize(page, {width: 390, height: 350})
    await waitExpanded(left, true)
    await leftRegion.waitFor({state: 'attached'})
    assert.equal(await searchInput.count(), 1, 'Search input must keep focus during virtual keyboard shrink')
    await page.keyboard.type(' history')
    await flush(page)
    assert.equal(await searchInput.inputValue(), 'Existing history', 'Search input must remain editable during IME shrink')
    proof.phone.imeShrinkPreserved = true

    // Rotate to landscape (even with keyboard height 844x240, then 844x390): floating drawer closes, no uninvited docked panels.
    await resize(page, {width: 844, height: 240})
    await waitExpanded(left, false)
    await waitExpanded(right, false)
    await leftRegion.waitFor({state: 'detached'})
    await resize(page, {width: 844, height: 390})
    await waitExpanded(left, false)
    await waitExpanded(right, false)
    proof.phone.landscapeStaysClosed = true

    // Return to portrait: select a session and wait for authoritative history sync so workspace/Git is online.
    await resize(page, {width: 390, height: 844})
    await press(left)
    await waitExpanded(left, true)
    await press(leftRegion.getByRole('treeitem', {name: 'Existing history', exact: true}))
    await mirror(page).getByRole('heading', {name: 'Existing history', exact: true}).waitFor()
    await page.waitForFunction(() => (document.querySelector('[data-rune-a11y]')?.textContent ?? '').includes('Existing project history'))
    await flush(page)
    await openRightDrawer({mirror: mirror(page), left, right, m, press, waitExpanded})

    const rightRegion = mirror(page).getByRole('region', {name: m['window.menu.rightPanel'], exact: true})
    await rightRegion.waitFor({state: 'attached'})
    const rightBox = await rightRegion.boundingBox()
    assert(rightBox && rightBox.width >= 388, `Floating right drawer must fill 390px viewport, got ${JSON.stringify(rightBox)}`)

    proof.phone.rightTabFocused = await checkDrawerTabs(page, rightRegion, m, press, flush)
    const worktreeTrigger = mirror(page).getByRole('combobox', {name: m['gitPanel.worktree'], exact: true})
      .or(button(page, m['gitPanel.worktree']))
    await worktreeTrigger.waitFor({state: 'attached'})
    for (const deadline = Date.now() + 15000; await worktreeTrigger.evaluate(el => el.disabled || el.getAttribute('aria-disabled') === 'true');) {
      assert(Date.now() < deadline, 'Worktree picker remained disabled')
      await page.waitForTimeout(30)
    }
    await flush(page)
    const worktreeBox = await worktreeTrigger.boundingBox()
    assert(worktreeBox && worktreeBox.width >= 340, `Floating worktree picker must fill 390px drawer (>=340px), got ${JSON.stringify(worktreeBox)}`)
    proof.phone.rightPanelWidth = Math.round(rightBox.width)
    proof.phone.worktreePickerWidth = Math.round(worktreeBox.width)

    // Open worktree picker via real canvas pointer click -> first Escape closes picker only, second Escape closes floating right panel.
    await page.mouse.click(worktreeBox.x + worktreeBox.width / 2, worktreeBox.y + worktreeBox.height / 2)
    await flush(page)
    const listbox = mirror(page).getByRole('listbox')
    await listbox.waitFor({state: 'attached'})
    assert((await listbox.getByRole('option').count()) >= 2, 'Worktree picker must list both synthetic and linked worktrees')
    await page.keyboard.press('Escape')
    await flush(page)
    await listbox.waitFor({state: 'detached'})
    await waitExpanded(right, true)
    await page.keyboard.press('Escape')
    await flush(page)
    await waitExpanded(right, false)
    await rightRegion.waitFor({state: 'detached'})
    proof.phone.escapeLayered = true

    // Enter right after Escape reopens the right drawer, proving focus returned to its toggle.
    await page.keyboard.press('Enter')
    await flush(page)
    await waitExpanded(right, true)
    proof.phone.escapeReturnedFocusToToggle = true

    // Verify full Tab wrap + F6 containment inside floating Files drawer: every stop stays in right panel or panel toggles.
    const isInsideFloatingRight = async cur => {
      if (
        cur?.role === 'button' &&
        (cur.label === m['window.menu.leftPanel'] || cur.label === m['window.menu.rightPanel']) &&
        (await page.locator('input:focus, textarea:focus').count()) === 0
      ) {
        return true
      }
      return isInsideRightRegion({page, rightRegion, m, cur})
    }
    let wrappedToLeft = false
    for (let step = 0; step < 24; step++) {
      await page.keyboard.press('Tab')
      await flush(page)
      const cur = await activeDescendant(page)
      assert(await isInsideFloatingRight(cur), `Tab escaped floating Files drawer to ${JSON.stringify(cur)}`)
      if (cur.role === 'button' && cur.label === m['window.menu.leftPanel']) {
        wrappedToLeft = true
        break
      }
    }
    assert(wrappedToLeft, 'Tab inside floating Files drawer must wrap back to left panel toggle')
    await page.keyboard.press('F6')
    await flush(page)
    const afterF6 = await activeDescendant(page)
    assert(await isInsideFloatingRight(afterF6), `F6 escaped floating Files drawer to ${JSON.stringify(afterF6)}`)
    await page.keyboard.press('Shift+Tab')
    await flush(page)
    const wrappedBack = await activeDescendant(page)
    const inRightRegion = await isInsideRightRegion({page, rightRegion, m, cur: wrappedBack})
    assert(
      inRightRegion &&
      wrappedBack.label !== m['window.menu.leftPanel'] &&
      wrappedBack.label !== m['window.menu.rightPanel'] &&
      wrappedBack.label !== m['instanceShell.rightPanel.tabs.files'],
      `Shift+Tab from left toggle must wrap to last Files control inside right panel, got ${JSON.stringify({...wrappedBack, inRightRegion})}`,
    )
    proof.phone.filesTabWrapped = wrappedBack
    await page.keyboard.press('Escape')
    await flush(page)
    await waitExpanded(right, false)

    // Outside non-modal top-bar tap (active project tab) dismisses floating left drawer immediately before any key press.
    await press(left)
    await waitExpanded(left, true)
    await press(mirror(page).getByRole('tab', {name: path.basename(values.project), exact: true}))
    await flush(page)
    await waitExpanded(left, false)
    await leftRegion.waitFor({state: 'detached'})
    proof.phone.outsideTabDismissed = true

    // Outside modal top-bar action (tab-strip overflow -> Notifications) dismisses floating left drawer without stealing focus from Notifications.
    await press(left)
    await waitExpanded(left, true)
    await press(button(page, m['messageItem.actions.more']).first())
    await flush(page)
    const overflowMenu = mirror(page).getByRole('menu', {name: m['messageItem.actions.more'], exact: true})
    await overflowMenu.waitFor({state: 'attached'})
    await press(overflowMenu.getByRole('menuitem', {name: m['toastHistory.title'], exact: true}))
    await flush(page)
    const notifDialog = mirror(page).getByRole('dialog', {name: m['toastHistory.title'], exact: true})
    await notifDialog.waitFor({state: 'attached'})
    await page.keyboard.press('Escape')
    await flush(page)
    await notifDialog.waitFor({state: 'detached'})
    await waitExpanded(left, false)
    await leftRegion.waitFor({state: 'detached'})
    // Pressing Enter right after closing Notifications must reopen the tab-strip overflow menu (not left drawer), proving focus returned to the overflow trigger.
    await page.keyboard.press('Enter')
    await flush(page)
    await overflowMenu.waitFor({state: 'attached'})
    await page.keyboard.press('Escape')
    await flush(page)
    await overflowMenu.waitFor({state: 'detached'})
    await waitExpanded(left, false)
    proof.phone.outsideTopBarDismissed = true

    // 2. Landscape tablet start (1366x1024): both panels docked, hide on portrait, independent per-orientation memory.
    const tablet = await createPage({width: 1366, height: 1024, colorScheme: 'light'})
    const tPage = tablet.page
    const tLeft = button(tPage, m['window.menu.leftPanel'])
    const tRight = button(tPage, m['window.menu.rightPanel'])
    await waitExpanded(tLeft, true)
    await waitExpanded(tRight, true)

    await resize(tPage, {width: 1024, height: 1366})
    await waitExpanded(tLeft, false)
    await waitExpanded(tRight, false)

    await press(tLeft)
    await waitExpanded(tLeft, true)
    await waitExpanded(tRight, false)

    await resize(tPage, {width: 1366, height: 1024})
    await waitExpanded(tLeft, true)
    await waitExpanded(tRight, true)

    await resize(tPage, {width: 1024, height: 1366})
    await waitExpanded(tLeft, true)
    await waitExpanded(tRight, false)
    proof.tablet.perOrientationMemory = true
  }
  const closeAllContexts = async () => {
    cancelled = true
    closing = true
    let closeError = null
    while (pendingContexts.size) {
      const settled = await Promise.allSettled([...pendingContexts])
      for (const outcome of settled) {
        if (outcome.status === 'rejected') {
          recordCleanupError?.('mobile-drawers pending context', outcome.reason)
          ;(proof.cleanupErrors ??= []).push(`pending context: ${outcome.reason?.message ?? outcome.reason}`)
          closeError ??= outcome.reason
        }
      }
    }
    const toClose = contexts.splice(0)
    const closed = await Promise.allSettled(toClose.map(ctx => ctx.close()))
    for (const outcome of closed) {
      if (outcome.status === 'rejected') {
        recordCleanupError?.('mobile-drawers context.close', outcome.reason)
        ;(proof.cleanupErrors ??= []).push(`context.close: ${outcome.reason?.message ?? outcome.reason}`)
        closeError ??= outcome.reason
      }
    }
    while (inflightRoutes.size) {
      await Promise.allSettled([...inflightRoutes])
    }
    return closeError
  }
  let probePromise = null
  let passed = false
  try {
    probePromise = runProbe()
    probePromise.catch(() => {})
    await Promise.race([probePromise, routeFailed])
    await Promise.allSettled([...inflightRoutes])
    const closeError = await closeAllContexts()
    if (routeError) throw routeError
    assert.deepEqual(proof.refused, [], `Forbidden requests: ${JSON.stringify(proof.refused)}`)
    assert.deepEqual(proof.errors, [], `Page errors: ${JSON.stringify(proof.errors)}`)
    if (closeError) throw closeError
    proof.result = 'pass'
    passed = true
  } catch (error) {
    primaryError = error
    cancelled = true
    proof.result = 'fail'
    proof.failure = error?.message ?? String(error)
    await Promise.allSettled(contexts.flatMap(ctx => ctx.pages()).map(async (p, i) => {
      await writeOutput(`mobile-drawers-fail-${i}.aria.yml`, await p.locator('body').ariaSnapshot({timeout: 2000}))
    }))
    throw error
  } finally {
    let cleanupError = await closeAllContexts()
    await probePromise?.catch(() => {})
    try {
      await writeOutput('mobile-drawers-proof.json', JSON.stringify(proof, null, 2))
    } catch (writeError) {
      recordCleanupError?.('mobile-drawers proof write', writeError)
      cleanupError ??= writeError
    }
    if (!primaryError && cleanupError) throw cleanupError
  }
  if (passed) {
    console.log(JSON.stringify({runner: 'web-mobile-drawers', result: proof.result, out}))
  }
}
