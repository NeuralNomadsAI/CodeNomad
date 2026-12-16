// bun packages/rune-app/fixtures/integrations-web-fixture.mjs target/rune-web-connected
import assert from 'node:assert/strict'
import {mkdtemp, rm} from 'node:fs/promises'
import path from 'node:path'
import {activateControl, launchChromium} from '../../../scripts/rune/web-chromium.mjs'
import {bundleAssetPaths, privateChromiumEnv} from '../../../scripts/rune/web-workspace-policy.mjs'

const bundle = path.resolve(process.argv[2] ?? 'target/rune-web-connected')
const assets = await bundleAssetPaths(bundle)
const authority = 'x-codenomad-backend-authority'
const proof = crypto.getRandomValues(Buffer.alloc(32)).toString('base64url')
const studio = {id:'studio',name:'Studio',baseUrl:'https://studio.invalid',skipTlsVerify:false}
const relay = `/api/backends/${studio.id}`
const directory = '/fixture/project'
const location = {directory}
const project = {id:'catalogue',path:directory,location}
const workspace = `/api/workspaces/${project.id}`
const native = `/workspaces/${project.id}/instance/api/`
const plugin = {id:'neuralnomads.blender',state:{status:'active'},
  source:{type:'package',target:'@neuralnomads/opencode-blender',version:'1.2.0'}}
const controls = {location,runtime:[plugin],configured:{sources:[],rules:[]},
  targets:[{scope:'global',path:'/fixture/global.json',exists:true}],
  controls:[{id:plugin.id,runtime:plugin,global:'enabled',project:'default',effective:'enabled'}]}
const entry = (id,name) => ({id,displayName:`OpenCode for ${name}`,family:'native',app:{name},catalogStatus:'stable'})
const catalog = {location,catalog:{state:'fresh'},integrations:[
  {...entry('blender','Blender'),configured:true,plugin:{declared:false,runtime:'loaded',runtimeId:plugin.id},
    state:'ok',status:{version:'1.2.0',host:{state:'absent',action:'install'},connection:{offers:0}}},
  {...entry('godot','Godot'),configured:false,plugin:{declared:false},state:'absent'},
]}
const blender = `${workspace}/integrations/blender/install-host`
const godot = `${workspace}/integrations/godot/install`
const installs = []
const failures = []

async function respond(req, origin, useStudio) {
  const {pathname,searchParams} = new URL(req.url)
  if (assets.has(pathname)) {
    const file = Bun.file(path.join(bundle,pathname === '/' ? 'index.html' : decodeURIComponent(pathname)))
    return new Response(file,{headers:{'content-type':pathname.endsWith('.wasm') ? 'application/wasm' : file.type}})
  }
  const saved = pathname.startsWith(`${relay}/`)
  const route = saved ? pathname.slice(relay.length) : pathname
  const header = req.headers.get(authority)
  const json = Response.json
  if (route.includes('/integrations/') || (route === `${workspace}/integrations` && req.method !== 'GET')) {
    const mediaType = req.headers.get('content-type')?.split(';',1)[0].trim().toLowerCase()
    const body = await req.json().catch(() => null)
    installs.push({path:pathname,method:req.method,mediaType,body,query:[...searchParams],
      sameOrigin:req.headers.get('origin') === origin,
      authority:header === null ? 'absent' : header === proof ? 'exact' : 'invalid'})
    if (mediaType !== 'application/json') return json({error:'Expected JSON'},{status:mediaType === 'text/plain' ? 400 : 415})
  }
  if (pathname === `/api/remote-servers/${studio.id}/connect` && req.method === 'POST') {
    return json({ok:true},{headers:{[authority]:proof}})
  }
  const eventProof = route === '/api/events' && searchParams.get('__codenomad_authority') === proof
  if (saved && header !== proof && !eventProof) {
    return json({error:'unreachable'},{status:404})
  }
  if (route === '/api/auth/status') return json({authenticated:true})
  if (route === '/api/meta') return json({apiContract:1,serverId:saved ? 'fixture-studio' : 'fixture-home',
    capabilities:['integrations','plugin-controls','saved-profile-open','settings-atomic-patches'],
    serversUsable:true,localRequest:false,serversManageable:true,secretEntryAllowed:false})
  if (route === '/api/events') {
    const stream = new ReadableStream({start(controller) { controller.enqueue(new TextEncoder().encode(': ready\n\n')) }})
    return new Response(stream,{headers:{'content-type':'text/event-stream'}})
  }
  if (route === '/api/storage/config/ui') return json({settings:{locale:'en',multiBackend:true}})
  if (route === '/api/storage/state/ui') return json({remoteServers:saved ? [] : [studio],
    recentFolders:useStudio === saved ? [{path:directory,lastAccessed:Date.now()}] : []})
  if (route.startsWith('/api/storage/')) return json({})
  if (route === '/api/workspaces' && req.method === 'GET') return json([project])
  if (route === '/api/workspaces' && req.method === 'POST') return json({...project,requestId:(await req.json()).requestId})
  if (route === `${workspace}/creation/release` || (route === workspace && req.method === 'DELETE')) return new Response(null,{status:204})
  if (route === `${workspace}/worktrees`) return json({repository:'uninitialized',worktrees:[]})
  if (route === `${workspace}/plugin-controls`) return json(controls)
  if (route === `${workspace}/integrations` && req.method === 'GET') return json(catalog)
  if (route === blender && req.method === 'POST') return json({outcome:'installed'})
  if (route === godot && req.method === 'POST') return json({scope:'global',spec:'@neuralnomads/opencode-godot@^1.0',reloadPending:true})
  if (route === `${native}plugin`) return json({location,data:[plugin]})
  if (route === `${native}session`) return json({data:[],cursor:{}})
  if (route.startsWith(native)) return json({location,data:[]})
  return json({message:'Not Found'},{status:404})
}

async function exercise(page, origin, useStudio) {
  page.setDefaultTimeout(15000)
  page.on('pageerror',error => failures.push(error.message))
  const context = page.context()
  await context.routeWebSocket('**/*',socket => socket.close())
  await context.route('**/*',route => {
    const request = route.request()
    if (new URL(request.url()).origin === origin) return route.continue()
    if (request.method() !== 'GET' || Object.hasOwn(request.headers(),authority)) {
      failures.push('Unexpected write or backend authority outside the fixture origin')
    }
    return route.abort()
  })
  const control = (name,role = 'button') => page.getByRole(role,{name,exact:true})
  const enabled = page.locator(':not([disabled],[aria-disabled="true"])')
  const click = (name,role) => activateControl(page,control(name,role).and(enabled))
  const response = path => page.waitForResponse(r => new URL(r.url()).pathname === path)
  const recent = `project · ${directory}`
  const open = 'Open a project on Studio'
  await page.goto(`${origin}/?locale=en`,{timeout:30000})
  await control('Connect').or(control(useStudio ? open : recent)).first().waitFor({state:'attached',timeout:30000})
  if (await control('Connect').count()) await click('Connect')
  if (useStudio) await Promise.all([response(`${relay}/api/storage/state/ui`),click(open)])
  await click(recent)
  await click('Status','tab')
  const confirm = async (label,path) => {
    const [reply] = await Promise.all([response((useStudio ? relay : '') + path),click(label)])
    const result = `${reply.request().method()} ${new URL(reply.url()).pathname} ${reply.status()}`
    console.log(result)
    if (reply.status() !== 200) failures.push(result)
    await control('Cancel').waitFor({state:'detached'})
  }
  await click('Actions for OpenCode for Blender')
  await click('Install in application…','menuitem')
  await confirm('Install in application…',blender)
  await click('Add')
  await click('Add an integration…','menuitem')
  await click('Install — OpenCode for Godot')
  await confirm('Install',godot)
}

const profile = await mkdtemp(path.resolve('target/trial-integrations-web-'))
let browser
try {
  const env = await privateChromiumEnv(profile)
  for (const key of ['TEMP','TMP','TMPDIR']) process.env[key] = env[key]
  browser = await launchChromium(process.env.CODENOMAD_BROWSER_PATH || undefined,env)
  for (const useStudio of [false,true]) {
    const server = Bun.serve({hostname:'127.0.0.1',port:0,idleTimeout:0,
      fetch:req => respond(req,origin,useStudio),
      error(error) {
        failures.push(error.message)
        return new Response(null,{status:500})
      },
    })
    const origin = `http://127.0.0.1:${server.port}`
    try {
      const page = await browser.newPage({viewport:{width:1540,height:950},locale:'en-US',serviceWorkers:'block'})
      await exercise(page,origin,useStudio)
      await page.close()
    } finally {
      await server.stop(true)
    }
  }
  assert.deepEqual(installs,['',relay].flatMap(prefix => {
    const expected = {method:'POST',mediaType:'application/json',query:[['directory',directory]],
      sameOrigin:true,authority:prefix ? 'exact' : 'absent'}
    return [{...expected,path:prefix + blender,body:{}},{...expected,path:prefix + godot,body:{scope:'global'}}]
  }))
  assert.deepEqual(failures,[])
} finally {
  try {
    await browser?.close()
  } finally {
    await rm(profile,{recursive:true,force:true,maxRetries:4})
  }
}
