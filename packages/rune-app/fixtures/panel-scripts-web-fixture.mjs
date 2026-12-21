import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {readFile} from 'node:fs/promises'
import path from 'node:path'
import {activateControl,launchChromium} from '../../../scripts/rune/web-chromium.mjs'
import {bundleAssetPaths,routeGithubStars} from '../../../scripts/rune/web-workspace-policy.mjs'

const bundle = path.resolve(process.argv[2] ?? 'target/rune-web-connected')
const files = await bundleAssetPaths(bundle)
const directory = '/fixture/project'
const project = {id:'catalogue',path:directory,location:{directory}}
const base = '/workspaces/catalogue/instance/api/'
const digest = 'a'.repeat(64)
const sessionId = 'ses_web1'
const tsxSource = `
const ui = require("@rune/ui");
const codenomad = require("@codenomad");

interface DocEntry {
  title: string;
  status: string;
}

const docs: DocEntry[] = [
  { title: "CodeNomad Rust Rewrite Impact", status: "consumed" },
];
let clicks = 0;

module.exports = {
  render() {
    const ctx = codenomad.context();
    const stamped = codenomad.formatTime(1796800000000, "time");
    return ui.col([
      ui.text("Session Docs (" + (ctx.sessionId ?? "none") + ")"),
      ui.text(docs[0].title + " - " + docs[0].status),
      ui.text("Updated " + (/^\\d{2}:\\d{2}$/.test(stamped) ? "ok" : "bad:" + stamped)),
      ui.button("Refresh (" + clicks + ")", {
        onPress() {
          clicks += 1;
          codenomad.preferences.set({ clicks });
        },
      }),
    ]);
  },
};
`

const mime = {
  '.html':'text/html',
  '.js':'text/javascript',
  '.wasm':'application/wasm',
  '.css':'text/css',
  '.json':'application/json',
  '.ttf':'font/ttf',
  '.woff2':'font/woff2',
  '.png':'image/png',
}

let enabled = true
const calls = []
const patchCalls = []
const streams = new Set()

const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, 'http://127.0.0.1')
    const p = url.pathname
    const json = (value, status = 200) => {
      res.writeHead(status, {'content-type':'application/json','cache-control':'no-store'}).end(JSON.stringify(value))
    }
    const bodyJson = async () => {
      let raw = ''
      for await (const chunk of req) raw += chunk
      return raw ? JSON.parse(raw) : {}
    }

    if (p === '/api/meta') {
      return json({apiContract:1,serverId:'web-fixture',capabilities:[],localRequest:true})
    }
    if (p === '/api/auth/status') return json({authenticated:true})
    if (p === '/api/workspaces' && req.method === 'GET') return json([project])
    if (p === '/api/workspaces' && req.method === 'POST') {
      const body = await bodyJson()
      return json({...project,requestId:body.requestId})
    }
    if (p === '/api/events') {
      res.writeHead(200,{'content-type':'text/event-stream','cache-control':'no-cache'})
      res.write(': ready\n\n')
      streams.add(res)
      res.on('close', () => streams.delete(res))
      return
    }
    if (p === '/api/storage/config/ui') return json({settings:{locale:'en'}})
    if (p === '/api/storage/state/ui') {
      return json({appearancePreferences:{mode:'dark'},recentFolders:[{path:directory,lastAccessed:Date.now()}]})
    }
    if (p.startsWith('/api/storage/')) return json({})
    if (p === '/api/workspaces/catalogue/worktrees') return json({repository:'uninitialized',worktrees:[]})
    if (p === '/api/workspaces/catalogue/session-history/window' && req.method === 'POST') {
      return json({status:'window',messages:[],older:null,newer:null,resume:{kind:'latest'},latest:true})
    }
    if (p === `${base}session`) {
      return json({data:[{id:sessionId,title:'Web Panel Test',location:{directory},time:{created:1796800000000,updated:1796800000000}}],cursor:{}})
    }
    if (p === `${base}session/${sessionId}`) {
      return json({data:{id:sessionId,title:'Web Panel Test',location:{directory},time:{created:1796800000000,updated:1796800000000}}})
    }
    if (p.startsWith(base)) return json({location:{directory},data:[]})
    if (p === '/api/panel-scripts' && req.method === 'GET') {
      return json([{
        id:'demo.docs',
        digest,
        enabled,
        manifest:{
          id:'demo.docs',
          name:'Session Docs',
          version:'1.0.0',
          author:'Fixture',
          license:'MIT',
          repository:'https://github.com/NeuralNomadsAI/CodeNomad',
          apiVersion:1,
          permissions:['session.context','panel.preferences'],
        },
      }])
    }
    if (p === '/api/panel-scripts/demo.docs/sources' && req.method === 'GET') {
      assert.equal(url.searchParams.get('digest'), digest)
      return json({files:{'init.tsx': tsxSource}})
    }
    if (p === '/api/panel-scripts/demo.docs/call' && req.method === 'POST') {
      const body = await bodyJson()
      assert.equal(body.digest, digest)
      calls.push(body)
      return json('saved')
    }
    if (p === '/api/panel-scripts/demo.docs' && req.method === 'PATCH') {
      const body = await bodyJson()
      assert.equal(body.digest, digest)
      patchCalls.push(body)
      enabled = body.enabled
      return json({changed:true})
    }
    if (p === '/api/speech/capabilities') return json({available:false})
    if (req.method === 'GET' && !url.search && p === '/api/direct/threads') return json({threads:[]})
    if (p.startsWith('/api/workspaces/catalogue/')) return json({})
    if (files.has(p)) {
      const filename = p === '/' ? '/index.html' : p
      const bytes = await readFile(path.join(bundle, filename))
      return res.writeHead(200,{'content-type':mime[path.extname(filename)] ?? 'application/octet-stream'}).end(bytes)
    }
    res.writeHead(404).end()
  } catch {
    if (!res.headersSent) res.writeHead(500).end()
  }
})

await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve))
const origin = `http://127.0.0.1:${server.address().port}`
let browser
const errors = []
try {
  browser = await launchChromium(process.env.CODENOMAD_BROWSER_PATH)
  const page = await browser.newPage({viewport:{width:1280,height:800},colorScheme:'dark'})
  page.on('pageerror', err => errors.push(`pageerror: ${err.message}`))
  page.on('console', msg => { if (msg.type() === 'error') errors.push(`console: ${msg.text()}`) })
  await routeGithubStars(page, origin)
  await page.goto(`${origin}/?locale=en`)

  const click = async (locator, timeout = 15_000) => {
    await locator.waitFor({state:'attached', timeout})
    await activateControl(page, locator, {timeout})
  }

  const connectButton = page.getByRole('button', {name:'Connect', exact:true})
  const projectButton = page.getByRole('button', {name:`project · ${directory}`, exact:true})
  await connectButton.or(projectButton).waitFor({state:'attached', timeout:15_000})
  if (await connectButton.count()) {
    await activateControl(page, connectButton, {timeout:15_000}).catch(async err => {
      if (!await projectButton.count()) throw err
    })
  }
  await click(projectButton)

  const panelTab = page.getByRole('tab', {name:'Session Docs', exact:true})
  await click(panelTab, 30_000)

  await page.getByText('CodeNomad Rust Rewrite Impact - consumed', {exact:true}).waitFor({state:'attached', timeout:15_000})
  await page.getByText('Updated ok', {exact:true}).waitFor({state:'attached', timeout:15_000})
  await Promise.all([
    page.waitForResponse(
      r => r.request().method() === 'POST' && new URL(r.url()).pathname === '/api/panel-scripts/demo.docs/call',
      {timeout:15_000},
    ),
    click(page.getByRole('button', {name:'Refresh (0)', exact:true})),
  ])

  await page.getByRole('button', {name:'Refresh (1)', exact:true}).waitFor({state:'attached', timeout:15_000})
  assert.equal(calls.length, 1, `expected 1 host call, got ${calls.length}`)
  assert.equal(calls[0].method, 'preferences.set')
  assert.deepEqual(calls[0].input, {clicks:1})

  await click(page.getByRole('treeitem', {name:'Web Panel Test', exact:true}))
  await page.getByText(`Session Docs (${sessionId})`, {exact:true}).waitFor({state:'attached', timeout:15_000})

  await click(page.getByRole('button', {name:'Customize right panel', exact:true}))
  await click(page.getByRole('checkbox', {name:'Session Docs', exact:true}))
  await panelTab.waitFor({state:'detached', timeout:15_000})
  assert.equal(patchCalls.length, 1, `expected 1 PATCH toggle call, got ${patchCalls.length}`)
  assert.equal(patchCalls[0].enabled, false)

  assert.deepEqual(errors, [], `unexpected browser errors: ${errors.join('; ')}`)
} finally {
  for (const res of streams) res.end()
  await browser?.close()
  server.closeAllConnections()
  await new Promise(resolve => server.close(resolve))
}
