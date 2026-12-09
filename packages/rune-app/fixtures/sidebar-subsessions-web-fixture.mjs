import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {readFile} from 'node:fs/promises'
import path from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'
import {activateControl, launchChromium} from '../../../scripts/rune/web-chromium.mjs'
import {bundleAssetPaths} from '../../../scripts/rune/web-workspace-policy.mjs'
import {FixtureStore} from './fixture-store.mjs'

const bundle = path.resolve(process.argv[2] ?? 'target/rune-web-repro')
const reproMode = process.argv.includes('--repro')
const nonGitMode = process.argv.includes('--non-git')
const files = await bundleAssetPaths(bundle)
const directory = '/fixture/project'
const project = {id: 'catalogue', path: directory, location: {directory}}
const recentProject = `project · ${directory}`
const base = `/workspaces/${project.id}/instance/api/`
const mime = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.wasm': 'application/wasm',
  '.css': 'text/css',
  '.json': 'application/json',
  '.woff2': 'font/woff2',
  '.ttf': 'font/ttf',
  '.png': 'image/png',
}

const rootSession = {
  id: 'ses_root',
  title: 'Main Task Session',
  projectID: 'proj_fixture',
  location: {directory},
  time: {created: 1000, updated: 2000, busy: 0, idle: 2000},
}
const initialChild = {
  id: 'ses_child_initial',
  title: 'Explore Codebase Subsession',
  parentID: 'ses_root',
  projectID: 'proj_fixture',
  location: {directory},
  time: {created: 1100, updated: 2100, busy: 0, idle: 2100},
}
const liveChild = {
  id: 'ses_child_live',
  title: 'Live Spawned Subsession',
  parentID: 'ses_root',
  projectID: 'proj_fixture',
  location: {directory},
  time: {created: 1200, updated: 2200, busy: 0, idle: 2200},
}

let liveChildSpawned = false
const allSessions = () => (liveChildSpawned ? [rootSession, initialChild, liveChild] : [rootSession, initialChild])
const sessionById = id => allSessions().find(row => row.id === id)

const stores = new Map([
  ['ses_root', new FixtureStore(0)],
  ['ses_child_initial', new FixtureStore(0)],
  ['ses_child_live', new FixtureStore(0)],
])
stores.get('ses_root').append('user', 'Main task prompt')
stores.get('ses_root').append('assistant', 'Main task answer')
stores.get('ses_child_initial').append('user', 'Subsession prompt')
stores.get('ses_child_initial').append('assistant', 'Subsession transcript answer')
stores.get('ses_child_live').append('user', 'Live subsession prompt')
stores.get('ses_child_live').append('assistant', 'Live subsession transcript answer')

const streams = new Map()
const apiRequests = []
const unexpected = []

const server = createServer(async (req, res) => {
  const url = new URL(req.url, 'http://127.0.0.1')
  const p = url.pathname
  const json = value => res.writeHead(200, {'content-type': 'application/json'}).end(JSON.stringify(value))
  try {
    if (p.startsWith('/api/') || p.startsWith('/workspaces/')) {
      apiRequests.push(`${req.method} ${p}${url.search}`)
    }
    if (p === '/api/meta') {
      return json({apiContract: 1, serverId: 'fixture-subsessions', capabilities: ['settings-atomic-patches'], localRequest: true})
    }
    if (p === '/api/auth/status') return json({authenticated: true})
    if (p === '/api/workspaces' && req.method === 'GET') return json([project])
    if (p === '/api/workspaces' && req.method === 'POST') {
      let body = ''
      for await (const chunk of req) body += chunk
      const {requestId} = JSON.parse(body)
      return json({...project, requestId})
    }
    if (p === '/api/events') {
      const client = url.searchParams.get('clientId') ?? 'default'
      res.writeHead(200, {'content-type': 'text/event-stream', 'cache-control': 'no-cache'})
      res.write(': ready\n\n')
      streams.set(client, res)
      res.on('close', () => {
        if (streams.get(client) === res) streams.delete(client)
      })
      return
    }
    if (p === '/api/storage/config/ui') return json({settings: {locale: 'en'}})
    if (p === '/api/storage/state/ui') {
      if (req.method === 'PATCH') {
        for await (const _ of req) {}
      }
      return json({
        appearancePreferences: {mode: 'light', light: {scheme: {id: 'light'}}},
        recentFolders: [{path: directory, lastAccessed: Date.now()}],
      })
    }
    if (p.startsWith('/api/storage/')) return json({})
    if (p === `/api/workspaces/${project.id}/creation/release` && req.method === 'POST') {
      for await (const _ of req) {}
      return res.writeHead(204).end()
    }
    if (p === '/api/panel-scripts') return json([])
    if (p === '/api/speech/capabilities') return json({available: false})
    if (p === `/api/workspaces/${project.id}/files`) return json({entries: []})
    if (p === `/api/workspaces/${project.id}/worktrees`) {
      return json({
        gitAvailable: true,
        isGitRepo: !nonGitMode,
        worktrees: [{slug: 'root', directory, serviceDirectory: directory, branch: nonGitMode ? null : 'main', label: nonGitMode ? null : 'main'}],
      })
    }
    if (p === `/api/workspaces/${project.id}/pending-requests`) return json({permissions: [], forms: []})
    if (p === `/api/workspaces/${project.id}/session-favorites`) return json({favorites: []})
    if (p.startsWith(`/api/workspaces/${project.id}/sessions/`) && p.endsWith('/permission-mode')) {
      return json({mode: 'default'})
    }
    if (p.startsWith(`/api/workspaces/${project.id}/sessions/`) && p.endsWith('/permission-receipts')) {
      return json({receipts: []})
    }
    if (p === `/api/workspaces/${project.id}/session-history/window` && req.method === 'POST') {
      let body = ''
      for await (const chunk of req) body += chunk
      const {sessionID, target} = JSON.parse(body)
      const store = stores.get(sessionID)
      assert(store, `Unknown session history window request: ${sessionID}`)
      return json(store.window(target))
    }
    if (p === `/api/workspaces/${project.id}/session-history/outline` && req.method === 'POST') {
      let body = ''
      for await (const chunk of req) body += chunk
      const {sessionID} = JSON.parse(body)
      const store = stores.get(sessionID)
      assert(store, `Unknown session outline request: ${sessionID}`)
      const entries = store.rows.map((row, seq) => ({id: row.id, seq, type: row.type, tools: 0, reasoning: 0}))
      return json({
        status: 'outline',
        entries,
        total: entries.length,
        cursor: null,
        checkpoints: entries.length ? [{after: -1, through: entries.length - 1, digest: 'a'.repeat(64), changed: true}] : [],
      })
    }
    if (p === `${base}location`) {
      return json({directory, project: {id: 'proj_fixture', canonical: directory, directory}})
    }
    if (p === `${base}session` && req.method === 'GET') {
      const parentID = url.searchParams.get('parentID')
      const projectParam = url.searchParams.get('project')
      if (parentID === 'null') {
        return json({data: [rootSession], cursor: {}})
      }
      if (projectParam === 'proj_fixture') {
        return json({data: allSessions(), cursor: {}})
      }
      if (projectParam === 'global') {
        return json({data: [], cursor: {}})
      }
      return json({data: allSessions(), cursor: {}})
    }
    if (p.startsWith(`${base}session/`)) {
      const rest = p.slice(`${base}session/`.length)
      const [id, tail] = rest.split('/')
      const row = sessionById(id)
      if (!row) return res.writeHead(404).end()
      if (!tail) return json({data: row})
      if (['permission', 'form', 'inbox'].includes(tail)) return json({data: []})
    }
    if (p.startsWith(base) && ['command', 'model', 'agent', 'mcp', 'provider', 'integration'].includes(p.slice(base.length))) {
      return json({location: {directory}, data: []})
    }
    if (p === `${base}session/active`) return json({data: {}})
    if (files.has(p)) {
      const filename = p === '/' ? '/index.html' : p
      const bytes = await readFile(path.join(bundle, filename))
      return res.writeHead(200, {'content-type': mime[path.extname(filename)] ?? 'application/octet-stream'}).end(bytes)
    }
    unexpected.push(`${req.method} ${p}${url.search}`)
    res.writeHead(404).end()
  } catch (error) {
    unexpected.push(String(error))
    res.writeHead(500).end()
  }
})

await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
let browser, page
try {
  browser = await launchChromium(process.env.CODENOMAD_BROWSER_PATH || undefined)
  page = await browser.newPage({viewport: {width: 1280, height: 800}, hasTouch: false, isMobile: false})
  const pageErrors = []
  page.on('pageerror', error => pageErrors.push(String(error)))

  const click = (locator, label) => activateControl(page, locator, {touch: false, timeout: 15000, label})
  await page.goto(`http://127.0.0.1:${server.address().port}/?locale=en`)
  await page.waitForFunction(() => globalThis.__codenomadRuneBoot?.state === 'ready', undefined, {timeout: 30000})
  await click(page.getByRole('button', {name: 'Connect', exact: true}), 'Connect')
  await click(page.getByRole('button', {name: recentProject, exact: true}), recentProject)

  const sidebar = page.getByRole('region', {name: 'Left panel', exact: true})
  const row = name => sidebar.getByRole('treeitem', {name, exact: true})
  await row('Main Task Session').waitFor({state: 'attached', timeout: 15000})

  const expandButton = sidebar.getByRole('button', {name: 'Expand session', exact: true})

  if (reproMode) {
    await delay(1200)
    const expandCount = await expandButton.count()
    const childCount = await row('Explore Codebase Subsession').count()
    console.log(JSON.stringify({
      mode: 'repro',
      expandButtonCount: expandCount,
      initialChildVisibleCount: childCount,
      inventorySessionRequests: apiRequests.filter(r => r.includes('/instance/api/session') || r.includes('/instance/api/location') || r.includes('/worktrees')),
      pageErrors,
      unexpected,
    }, null, 2))
    assert.equal(expandCount, 0, 'Expected expand chevron to be missing before the fix')
  } else {
    // 1. Expand chevron appears automatically on project open via full inventory.
    await expandButton.waitFor({state: 'attached', timeout: 15000})

    // 2. Clicking the expand chevron reveals the initial sub-session.
    await click(expandButton, 'Expand session')
    const initialChildRow = row('Explore Codebase Subsession')
    await initialChildRow.waitFor({state: 'attached', timeout: 15000})

    // 3. Clicking the sub-session navigates to and loads its transcript.
    await click(initialChildRow, 'Explore Codebase Subsession')
    await page.waitForFunction(
      () => document.querySelector('[data-rune-a11y]')?.textContent?.includes('Subsession transcript answer'),
      undefined,
      {timeout: 15000},
    )
    assert.equal(await initialChildRow.getAttribute('aria-selected'), 'true', 'Clicked sub-session must become selected')

    // 4. Live SSE session.created event triggers inventory refresh and shows newly spawned sub-session.
    assert(streams.size > 0, 'Expected active SSE stream')
    liveChildSpawned = true
    const frame = JSON.stringify({
      type: 'instance.event',
      instanceId: project.id,
      event: {type: 'session.created', data: {sessionID: liveChild.id, parentID: rootSession.id}},
    })
    for (const stream of streams.values()) {
      stream.write(`data: ${frame}\n\n`)
    }
    const liveChildRow = row('Live Spawned Subsession')
    await liveChildRow.waitFor({state: 'attached', timeout: 15000})

    // Click the live sub-session too to confirm navigation works for newly arrived children.
    await click(liveChildRow, 'Live Spawned Subsession')
    await page.waitForFunction(
      () => document.querySelector('[data-rune-a11y]')?.textContent?.includes('Live subsession transcript answer'),
      undefined,
      {timeout: 15000},
    )
    assert.equal(await liveChildRow.getAttribute('aria-selected'), 'true', 'Live-spawned sub-session must become selected')

    assert.deepEqual(pageErrors, [], `Unexpected page errors: ${pageErrors.join('; ')}`)
    console.log(JSON.stringify({
      mode: 'verify',
      expandedInitialChild: true,
      navigatedToInitialChild: true,
      liveSseChildAppeared: true,
      navigatedToLiveChild: true,
      inventorySessionRequests: apiRequests.filter(r => r.includes('/instance/api/session') || r.includes('/instance/api/location') || r.includes('/worktrees')),
      unexpected,
    }, null, 2))
  }
} catch (error) {
  const a11y = await page?.evaluate(() => document.querySelector('[data-rune-a11y]')?.innerHTML ?? '').catch(() => '')
  console.error('DIAGNOSTIC:', JSON.stringify({apiRequests, unexpected, a11y: a11y.slice(0, 2000)}, null, 2))
  throw error
} finally {
  await page?.close()
  await browser?.close()
  for (const stream of streams.values()) stream.end()
  await new Promise(resolve => server.close(resolve))
}
