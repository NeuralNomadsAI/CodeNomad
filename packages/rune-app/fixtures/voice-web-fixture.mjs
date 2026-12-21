// bun packages/rune-app/fixtures/voice-web-fixture.mjs <connected WASM bundle>
import assert from 'node:assert/strict'
import {mkdtemp, readFile, rm} from 'node:fs/promises'
import {createServer} from 'node:http'
import {tmpdir} from 'node:os'
import path from 'node:path'
import {activateControl, launchChromium} from '../../../scripts/rune/web-chromium.mjs'
import {bundleAssetPaths, privateChromiumEnv, routeGithubStars} from '../../../scripts/rune/web-workspace-policy.mjs'
import {until} from './fixture-host.mjs'

// 39 independent silent MP3 frames, MPEG-1 Layer III, mono 44.1 kHz, 64 kb/s.
const half = Buffer.concat(Array.from({length:39}, (_, i) => {
  const frame = Buffer.alloc(i ? 209 : 208, 0x55)
  frame.set(Buffer.from('fffb50c40003c00001a40000002000003480000004','hex'))
  if (i) frame[2] |= 2 // padding
  return frame
}))
const probeOnly = process.argv[2] === '--probe'
const bundle = path.resolve(process.argv[2] ?? 'target/rune-web-connected')
const assets = probeOnly ? new Set() : await bundleAssetPaths(bundle)
const directory = '/fixture/project'
const project = {id:'catalogue',path:directory,location:{directory}}
const tts = '/api/speech/synthesize/stream'
const failures = []
let held, requests = 0
const server = createServer(async (req,res) => {
  const url = new URL(req.url,'http://127.0.0.1')
  const p = url.pathname
  const json = body => res.writeHead(200,{'content-type':'application/json'}).end(JSON.stringify(body))
  const body = async () => {
    let raw = ''
    for await (const chunk of req) raw += chunk
    return JSON.parse(raw)
  }
  try {
    if (p === '/probe') return res.writeHead(200,{'content-type':'text/html'}).end('<!doctype html>')
    if (p === '/api/auth/status') return json({authenticated:true})
    if (p === '/api/meta') return json({apiContract:1,serverId:'voice',capabilities:[],localRequest:false})
    if (p === '/api/events') {
      res.writeHead(200,{'content-type':'text/event-stream'})
      return res.write(': ready\n\n')
    }
    if (p === '/api/workspaces' && req.method === 'GET') return json([project])
    if (p === '/api/workspaces' && req.method === 'POST') {
      const {path,requestId} = await body()
      assert.equal(path,directory)
      return json({...project,requestId})
    }
    if (p === '/api/workspaces/catalogue/creation/release' && req.method === 'POST') return res.writeHead(204).end()
    if (p === '/api/workspaces/catalogue' && req.method === 'DELETE') return res.writeHead(204).end()
    if (p === '/api/storage/config/ui') return json({settings:{locale:'en'}})
    if (p === '/api/storage/state/ui') return json({appearancePreferences:{mode:'light'},
      recentFolders:[{path:directory,lastAccessed:Date.now()}]})
    if (p === '/api/storage/config/server') {
      assert.equal(req.method,'GET','The sample must honor the draft without Save')
      return json({speech:{hasApiKey:true,playbackMode:'streaming',ttsFormat:'mp3'}})
    }
    if (p === '/api/memory/settings') return json({enabled:false})
    if (p === '/api/workspaces/catalogue/worktrees') return json({repository:'uninitialized',worktrees:[]})
    if (p === '/workspaces/catalogue/instance/api/session') return json({data:[],cursor:{}})
    if (p === '/workspaces/catalogue/instance/api/session/active') return json({paginated:true,data:{}})
    if (p === '/workspaces/catalogue/instance/api/form') return json({location:{directory},data:[]})
    if (p === '/api/speech/capabilities') return json({available:true,configured:true,supportsTts:true,
      supportsStreamingTts:true,ttsFormats:['mp3'],streamingTtsFormats:['mp3']})
    if (req.method === 'GET' && !url.search && p === '/api/direct/threads') return json({threads:[]})
    if (p === tts || p === '/probe.mp3') {
      if (p === tts) {
        assert.equal(req.method,'POST')
        assert.equal((await body()).format,'mp3')
        requests++
      }
      assert(!held,'overlapping requests')
      held = res
      res.writeHead(200,{'content-type':'audio/mpeg','cache-control':'no-store'})
      return res.write(half)
    }
    if (assets.has(p)) {
      const file = p === '/' ? 'index.html' : p
      const mime = {'.html':'text/html','.js':'text/javascript','.wasm':'application/wasm',
        '.css':'text/css','.json':'application/json','.woff2':'font/woff2','.png':'image/png'}
      const bytes = await readFile(path.join(bundle,file))
      return res.writeHead(200,{'content-type':mime[path.extname(file)] ?? 'application/octet-stream'}).end(bytes)
    }
    if (p !== '/favicon.ico') failures.push(`${req.method} ${p}`)
    res.writeHead(404).end()
  } catch (error) {
    failures.push(String(error))
    res.writeHead(500).end()
  }
})

async function check(page,origin) {
  await page.goto(`${origin}/probe`)
  await page.mouse.click(10,10)
  const control = await page.evaluate(async size => {
    if (!MediaSource.isTypeSupported('audio/mpeg')) throw Error('MP3 MediaSource unavailable')
    const source = new MediaSource()
    const opened = new Promise(resolve => source.addEventListener('sourceopen',resolve,{once:true}))
    const audio = new Audio(URL.createObjectURL(source))
    const timeout = new Promise((_,reject) => setTimeout(() => reject(Error('MP3 control stalled')),5000))
    try {
      const response = await fetch('/probe.mp3',{signal:AbortSignal.timeout(5000)})
      const reader = response.body.getReader()
      const bytes = new Uint8Array(size)
      for (let at=0; at<size;) {
        const {value,done} = await reader.read()
        if (done) throw Error('Unexpected control EOF')
        bytes.set(value,at)
        at += value.length
      }
      await Promise.race([opened,timeout])
      source.addSourceBuffer('audio/mpeg').appendBuffer(bytes)
      await Promise.race([audio.play(),timeout])
      while (audio.currentTime <= 0.05) await Promise.race([new Promise(resolve => requestAnimationFrame(resolve)),timeout])
      return {time:audio.currentTime,state:source.readyState}
    } finally {
      audio.pause()
      URL.revokeObjectURL(audio.src)
    }
  },half.length)
  held.end(half)
  held = undefined
  assert.equal(control.state,'open')
  console.log(JSON.stringify({control,bytesBeforeEOF:half.length}))
  if (probeOnly) return

  const cdp = await page.context().newCDPSession(page)
  await cdp.send('Network.enable')
  let id, received = 0, canceled = false
  cdp.on('Network.responseReceived', e => { if (e.response.url === origin + tts) id = e.requestId })
  cdp.on('Network.dataReceived', e => { if (id && e.requestId === id) received += e.dataLength })
  cdp.on('Network.loadingFailed', e => { if (id && e.requestId === id) canceled = e.canceled })
  await page.addInitScript(() => {
    const play = HTMLMediaElement.prototype.play
    window.samples = []
    HTMLMediaElement.prototype.play = function (...args) {
      const sample = {audio:this,playing:false}
      window.samples.push(sample)
      this.addEventListener('playing',() => { sample.playing = true },{once:true})
      return play.apply(this,args)
    }
  })
  const controls = page.locator('[data-rune-a11y]')
  const role = (role,name) => controls.getByRole(role,{name,exact:true})
  const button = name => role('button',name)
  const choose = async (label,name) => {
    await role('combobox',label).press('Enter')
    await role('option',name).press('Enter')
  }
  await routeGithubStars(page, origin)
  await page.goto(`${origin}/?locale=en`)
  await activateControl(page,button('Connect'))
  await activateControl(page,button(`project · ${directory}`))
  await page.getByText('Start a conversation',{exact:true}).waitFor({state:'attached'})
  await activateControl(page,button('More actions').first())
  await activateControl(page,role('menuitem','Settings'))
  await choose('Settings sections','Voice')
  // The adjacent info disclosure shares the action's accessible name.
  const test = button('Test playback').first().and(page.locator(':not([disabled],[aria-disabled="true"])'))
  const progressed = i => window.samples[i]?.playing && window.samples[i].audio.currentTime > 0.05
  const results = []
  for (const [i,mode] of ['Streaming','Buffered'].entries()) {
    if (i) await choose('Playback mode',mode)
    await until(async () => await role('combobox','Playback mode').textContent() === mode,mode,5000)
    id = undefined
    received = 0
    canceled = false
    await test.press('Enter')
    try {
      await until(() => received >= half.length,`${mode}: Chromium received first MP3 bytes`,5000)
      assert.equal(received,half.length)
      assert(held && !held.writableEnded && !held.destroyed)
      const early = await page.waitForFunction(progressed,i,{timeout:2000}).then(() => true,error => {
        if (error.name !== 'TimeoutError') throw error
        return false
      })
      const calls = await page.evaluate(() => window.samples.length)
      results.push({mode,early,playsBeforeEOF:calls-i,bytesBeforeEOF:received})
      if (early) {
        held.write(half)
        // The first fragment lasts 39 × 1152 / 44100 seconds.
        await page.waitForFunction(i => window.samples[i].audio.currentTime > 1.1,i,{timeout:5000})
        await button('Stop sample').press('Enter')
        await until(() => canceled,`${mode}: Stop cancels the pending response`,5000)
      }
    } finally {
      if (held && !held.destroyed) held.end(half)
      held = undefined
    }
    if (!results[i].early) {
      await page.waitForFunction(progressed,i,{timeout:5000})
      results[i].timeAfterEOF = await page.evaluate(i => window.samples[i].audio.currentTime,i)
      await button('Stop sample').press('Enter')
    }
    await button('Stop sample').waitFor({state:'detached'})
    await test.waitFor({state:'attached'})
    results[i].stopped = await page.evaluate(i => {
      const {audio} = window.samples[i]
      return audio.paused && !audio.hasAttribute('src')
    },i)
    assert(results[i].stopped,'Stop must pause playback and release the source')
  }
  assert.deepEqual(failures,[])
  console.log(JSON.stringify({fixture:'audit_prefs_voice_web_streaming_starts_before_eof',results,requests}))
  assert.equal(requests,2)
  assert.equal(await page.evaluate(() => window.samples.length),2)
  assert.equal(results[1].playsBeforeEOF,0,'Buffered played before EOF')
  assert(results[0].early,'Streaming did not play until EOF')
}

const profile = await mkdtemp(path.join(tmpdir(),'trial-voice-web-'))
let browser
try {
  await new Promise(resolve => server.listen(0,'127.0.0.1',resolve))
  browser = await launchChromium(process.env.CODENOMAD_BROWSER_PATH || undefined,await privateChromiumEnv(profile))
  const page = await browser.newPage({viewport:{width:390,height:844},hasTouch:true,isMobile:true})
  page.setDefaultTimeout(15000)
  page.on('pageerror',error => failures.push(error.message))
  await check(page,`http://127.0.0.1:${server.address().port}`)
} finally {
  if (failures.length) console.error(failures)
  if (held && !held.destroyed) held.end(half)
  await browser?.close()
  server.closeAllConnections()
  await new Promise(resolve => server.close(resolve))
  await rm(profile,{recursive:true,force:true})
}
