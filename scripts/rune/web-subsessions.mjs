// Connected paired-HTTPS Chromium verification for web sidebar sub-sessions, linked retry, and live SSE children.
import assert from 'node:assert/strict'
import {mkdir, readFile, writeFile} from 'node:fs/promises'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {parseArgs} from 'node:util'
import {verifyLoopbackListenerOwner, verifyPrivateFixtureServer} from '../native-fixture-http.mjs'
import {activateControl, launchOwnedChromium} from './web-chromium.mjs'
import {command, navigatePair} from './web-live.mjs'
import {bundleAssetPaths, privateChromiumEnv, workspacePolicy} from './web-workspace-policy.mjs'

const root = fileURLToPath(new URL('../../', import.meta.url))
const {values} = parseArgs({
  options: {
    url: {type: 'string'},
    out: {type: 'string'},
    executable: {type: 'string'},
    locale: {type: 'string', default: 'en'},
    'target-pid': {type: 'string'},
    'launcher-pid': {type: 'string'},
    profile: {type: 'string'},
    workspace: {type: 'string'},
    project: {type: 'string'},
  },
})

const url = new URL(values.url)
assert(url.hostname === '127.0.0.1' && url.protocol === 'https:' && !url.username && !url.password, 'Private 127.0.0.1 HTTPS origin required')
const targetPid = Number(values['target-pid'])
const launcherPid = Number(values['launcher-pid'])
assert(Number.isSafeInteger(targetPid) && targetPid > 0, 'Attested --target-pid required')
assert(Number.isSafeInteger(launcherPid) && launcherPid > 0, 'Attested --launcher-pid required')
assert(values.profile && values.workspace && values.project && values.out, 'Missing required fixture arguments')

await verifyLoopbackListenerOwner(Number(url.port), targetPid)
const attested = await verifyPrivateFixtureServer({targetPid, launcherPid, profile: values.profile, root})
const messages = JSON.parse(await readFile(path.join(root, `crates/rune-theme-codenomad/assets/catalogues/${values.locale}.json`), 'utf8'))
const uiDir = path.resolve(root, process.env.RUNE_WEB_DIR ?? 'target/rune-web-connected')
const assets = await bundleAssetPaths(uiDir)
assets.add('/remote-pair')
await mkdir(values.out, {recursive: true})

const browserProfile = path.join(values.profile, 'subsessions-chromium')
await mkdir(browserProfile, {recursive: true})
const env = await privateChromiumEnv(browserProfile)
const linkedDir = path.join(path.dirname(values.project), 'linked')

const normDir = value => (process.platform === 'win32' ? value?.replace(/^\\\\\?\\/, '').replaceAll('\\', '/').toLowerCase() : value)
const sameDir = (a, b) => Boolean(a && b) && normDir(a) === normDir(b)

let ownedBrowser
try {
  ownedBrowser = await launchOwnedChromium({
    profile: browserProfile,
    env,
    origin: url.origin,
    targetPid,
    targetStartId: attested.targetStartId,
    executablePath: values.executable,
  })
  const context = await ownedBrowser.browser.newContext({
    viewport: {width: 1280, height: 860},
    deviceScaleFactor: 1,
    colorScheme: 'dark',
    ignoreHTTPSErrors: true,
  })
  const page = await context.newPage()
  page.setDefaultTimeout(20000)

  // Step 1: Real cross-origin HTTPS pairing exchange via /remote-pair#<token>.
  const {url: rawPairUrl} = await command('issue-pairing')
  const pairUrl = new URL(rawPairUrl)
  assert.equal(pairUrl.origin, url.origin)
  pairUrl.searchParams.set('locale', values.locale)
  await navigatePair(page, pairUrl, {fromLink: true, assets})
  const cookies = await context.cookies(url.origin)
  assert(cookies.some(c => c.name === '__Host-codenomad_device' && c.secure && c.httpOnly && c.sameSite === 'Lax'), 'Expected paired device cookie')

  // Step 2: Enforce strict workspacePolicy (no /instance/api/location, no /git/worktrees, no /api/project).
  const policy = workspacePolicy({origin: url.origin, project: values.project, assets, mobilePreferences: true, subsessions: true})
  policy.workspaces.add(values.workspace)
  const extraReadAllowed = async (req, u) => {
    if (req.method() !== 'GET' || !(await req.allHeaders()).cookie) return false
    const scoped = u.pathname.match(/^\/workspaces\/([^/]+)\/instance\/api\/(.*)$/)
    if (scoped && policy.workspaces.has(scoped[1])) return scoped[2] === 'session/active' || scoped[2] === 'agent'
    const owned = u.pathname.match(/^\/api\/workspaces\/([^/]+)\/(.*)$/)
    return Boolean(owned && policy.workspaces.has(owned[1]) && ['session-favorites', 'background-shells', 'files'].includes(owned[2]))
  }
  const errors = []
  const forbiddenRequests = []
  const observedSessionCalls = []
  const linkedCursors = []
  let failedLinkedOnce = false
  let eventSourceOpened = 0

  page.on('pageerror', err => errors.push(err.message))
  page.on('response', res => {
    const u = new URL(res.url())
    if (u.pathname === '/api/events' && res.status() === 200) eventSourceOpened++
  })

  await context.route('**/*', async route => {
    const req = route.request()
    const u = new URL(req.url())
    if (u.origin !== url.origin) {
      return route.abort('blockedbyclient')
    }
    if ((u.pathname === '/api/sidecars' || u.pathname === '/api/panel-scripts') && req.method() === 'GET') {
      return route.fulfill({status: 200, contentType: 'application/json', body: '[]'})
    }
    if (u.pathname === '/api/speech/capabilities' && req.method() === 'GET') {
      return route.fulfill({status: 200, contentType: 'application/json', body: '{}'})
    }
    if (u.pathname === '/api/storage/state/ui' && req.method() === 'PATCH') {
      return route.fulfill({status: 204, body: ''})
    }
    if (u.pathname === '/api/workspaces' && req.method() === 'POST') {
      const allowed = await policy.request(req, {allowApi: true})
      if (!allowed) {
        forbiddenRequests.push(`${req.method()} ${u.pathname}${u.search}`)
        return route.abort()
      }
      const res = await route.fetch({maxRedirects: 0, timeout: 30000})
      const bytes = await res.body()
      if (res.ok()) policy.admit(req.postDataJSON(), JSON.parse(bytes.toString('utf8')), res.url())
      return route.fulfill({response: res, body: bytes})
    }
    const allowed = (await policy.request(req, {allowApi: true})) || (await extraReadAllowed(req, u))
    if (!allowed) {
      forbiddenRequests.push(`${req.method()} ${u.pathname}${u.search}`)
      return route.abort()
    }
    if (u.pathname.endsWith('/instance/api/session') && req.method() === 'GET') {
      const dir = u.searchParams.get('directory')
      const cursor = u.searchParams.get('cursor')
      const parentID = u.searchParams.get('parentID')
      observedSessionCalls.push({directory: dir, cursor: Boolean(cursor), parentID})
      if (sameDir(dir, linkedDir)) {
        linkedCursors.push(cursor)
        if (cursor && !failedLinkedOnce) {
          failedLinkedOnce = true
          return route.fulfill({status: 503, contentType: 'application/json', body: JSON.stringify({error: 'simulated linked continuation failure'})})
        }
      }
    }
    return route.continue()
  })

  // Reload into the routed paired session so every API call is policy-checked.
  await page.goto(`${url.origin}/?locale=${values.locale}`, {waitUntil: 'domcontentloaded'})
  await page.waitForFunction(() => globalThis.__codenomadRuneBoot?.state === 'ready', undefined, {timeout: 60000})

  const clickControl = async locator => {
    await locator.waitFor({state: 'attached'})
    await locator.scrollIntoViewIfNeeded().catch(() => {})
    const box = await locator.boundingBox()
    assert(box && box.width > 0 && box.height > 0, 'Expected visible control bounding box')
    await activateControl(page, locator, {touch: false, rect: box})
  }

  try {
    // Step 3: Browse to and open the isolated synthetic project folder.
    const projectBase = path.basename(values.project)
    const connectBtn = page.getByRole('button', {name: messages['folderSelection.servers.dialog.connect'], exact: true})
    const browseBtn = page
      .getByRole('button', {name: messages['folderSelection.browseMenu.remoteComputer'], exact: true})
      .or(page.getByRole('button', {name: messages['folderSelection.browseMenu.thisComputer'], exact: true}))
      .first()
    await connectBtn.or(browseBtn).first().waitFor({state: 'attached', timeout: 20000})
    if (await connectBtn.count()) await clickControl(connectBtn)
    await clickControl(browseBtn)
    await clickControl(page.getByRole('option', {name: projectBase, exact: true}))
    await clickControl(page.getByRole('button', {name: messages['directoryBrowser.openCurrent'], exact: true}))
  } catch (err) {
    const a11y = await page.evaluate(() => [...document.querySelectorAll('[data-rune-a11y] button, [data-rune-a11y] [role="textbox"]')].map(el => ({id: el.id, role: el.getAttribute('role') || el.tagName, text: el.textContent, label: el.getAttribute('aria-label')}))).catch(() => '<eval-err>')
    throw new Error(`${err.message}\nforbidden=${JSON.stringify(forbiddenRequests)}\nerrors=${JSON.stringify(errors)}\ncontrols=${JSON.stringify(a11y)}`, {cause: err})
  }

  const sidebar = page.getByRole('region', {name: messages['window.menu.leftPanel'], exact: true})
  await sidebar.waitFor({state: 'attached'})
  const treeItem = name => sidebar.getByRole('treeitem', {name, exact: true})
  const expandLabel = messages['sessionList.expand.expandAriaLabel']
  const collapseLabel = messages['sessionList.expand.collapseAriaLabel']

  // Step 4: Verify linked worktree failure + Retry + exact cursor resume, plus root & linked rows.
  await treeItem('Existing history').waitFor({state: 'attached'})
  await treeItem('Another session').waitFor({state: 'attached'})
  await treeItem('Linked checkout session').waitFor({state: 'attached'})
  await sidebar.getByText(messages['rune.list_error'], {exact: true}).waitFor({state: 'attached'})
  assert.equal(await treeItem('Linked checkout next page').count(), 0, 'Failed linked continuation must keep first page visible before Retry')
  await clickControl(sidebar.getByRole('button', {name: messages['sessionList.loadError.retry'], exact: true}))
  await treeItem('Linked checkout next page').waitFor({state: 'attached'})
  assert(linkedCursors[1], 'Expected linked continuation cursor')
  assert.deepEqual(linkedCursors, [null, linkedCursors[1], linkedCursors[1]], 'Retry must resume the exact linked cursor')

  // Step 5: Verify expand chevrons on BOTH root and linked parents, expand & navigate to sub-sessions.
  const rowExpander = async (parentTitle, label) => {
    const row = treeItem(parentTitle)
    await row.waitFor({state: 'attached'})
    const box = await row.boundingBox()
    assert(box, `Missing bounding box for ${parentTitle}`)
    const buttons = sidebar.getByRole('button', {name: label, exact: true})
    const count = await buttons.count()
    for (let i = 0; i < count; i++) {
      const btn = buttons.nth(i)
      const b = await btn.boundingBox()
      if (b && Math.abs(b.y + b.height / 2 - (box.y + box.height / 2)) <= Math.max(box.height, 28)) return btn
    }
    return null
  }

  const rootExpandBtn = await rowExpander('Existing history', expandLabel)
  assert(rootExpandBtn, 'Root session with sub-session must show an expand chevron on web')
  await clickControl(rootExpandBtn)
  await treeItem('Child subsession').waitFor({state: 'attached'})

  const childWin = page.waitForResponse(res => res.url().endsWith('/session-history/window') && res.ok() && res.request().postDataJSON()?.sessionID === 'ses_child')
  await clickControl(treeItem('Child subsession'))
  assert.equal((await (await childWin).json()).status, 'window')
  await page.waitForFunction(() => document.querySelector('[data-rune-a11y]')?.textContent.includes('Child subsession answer'))

  const linkedExpandBtn = await rowExpander('Linked checkout session', expandLabel)
  assert(linkedExpandBtn, 'Linked worktree parent session with sub-session must show an expand chevron on web')
  await clickControl(linkedExpandBtn)
  await treeItem('Linked child subsession').waitFor({state: 'attached'})
  const linkedChildWin = page.waitForResponse(res => res.url().endsWith('/session-history/window') && res.ok() && res.request().postDataJSON()?.sessionID === 'ses_linked_child')
  await clickControl(treeItem('Linked child subsession'))
  assert.equal((await (await linkedChildWin).json()).status, 'window')
  await page.waitForFunction(() => document.querySelector('[data-rune-a11y]')?.textContent.includes('Linked child answer'))

  // Step 6: Live SSE child creation & rename without any whole-project inventory rescan.
  assert(eventSourceOpened >= 1, 'Expected active authenticated /api/events SSE stream')
  const statsBeforeSse = await command('stats')
  const sessionCallsBeforeSse = observedSessionCalls.length

  await command('emit-live-child')
  await treeItem('Live spawned subagent').waitFor({state: 'attached'})

  await command('rename-live-child')
  await treeItem('Live renamed subagent').waitFor({state: 'attached'})
  assert.equal(await treeItem('Live spawned subagent').count(), 0)

  const liveWin = page.waitForResponse(res => res.url().endsWith('/session-history/window') && res.ok() && res.request().postDataJSON()?.sessionID === 'ses_child_live')
  await clickControl(treeItem('Live renamed subagent'))
  assert.equal((await (await liveWin).json()).status, 'window')
  await page.waitForFunction(() => document.querySelector('[data-rune-a11y]')?.textContent.includes('Live subagent answer'))

  const statsAfterSse = await command('stats')
  assert.equal(statsAfterSse.lists, statsBeforeSse.lists, 'Live SSE child events must NOT trigger /api/session rescans on web')
  assert.equal(observedSessionCalls.length, sessionCallsBeforeSse, 'Browser must not issue extra GET /instance/api/session calls on SSE child arrival/rename')
  assert(observedSessionCalls.every(c => c.parentID === null), 'Web directory pages must omit parentID=null')
  assert.equal(await rowExpander('Existing history', collapseLabel) !== null, true)
  assert.deepEqual(forbiddenRequests, [], `Unexpected forbidden requests: ${JSON.stringify(forbiddenRequests)}`)
  assert.deepEqual(errors, [], `Unexpected page errors: ${JSON.stringify(errors)}`)

  await writeFile(
    path.join(values.out, 'subsessions-proof.json'),
    JSON.stringify({
      originType: 'direct-https-paired',
      paired: true,
      eventSourceOpened,
      linkedCursorResumed: true,
      rootSubsessionExpandedAndNavigated: true,
      linkedSubsessionExpandedAndNavigated: true,
      liveSseChildCreatedRenamedAndNavigated: true,
      sessionListsBeforeSse: statsBeforeSse.lists,
      sessionListsAfterSse: statsAfterSse.lists,
      forbiddenRequests,
      errors,
    }, null, 2),
  )
  await context.close()
} finally {
  await ownedBrowser?.close().catch(() => {})
}
