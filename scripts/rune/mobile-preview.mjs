import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {setTimeout as delay} from 'node:timers/promises'
import {accessibility, request} from './mobile-html.mjs'

const page = `<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Preview exercise</title>
<style>body{height:3000px;font:20px sans-serif}header{position:fixed;top:10px}input,button{font:inherit}input{background:#ffe2aa}</style>
<header><input aria-label="Note"><button>Count</button><p>Clicks: 0</p><span></span><div id="position"></div>
<select aria-label="Choice"><option value="a">Ready</option><option value="b">Done</option></select>
<div id="frames"></div><canvas width="300" height="90"></canvas></header>
<div style="padding-top:560px">Scroll marker</div><output id="viewport"></output>
<script>
let clicks=0,wheels=0
let frames=0,painted=0,selected=0,visibleChanges=0
const ctx=document.querySelector('canvas').getContext('2d')
function statusLine(){
  document.getElementById('frames').textContent='Frames '+frames+' Hidden '+Number(document.hidden)+' Changes '+visibleChanges+' Choice '+selected+' Paint '+painted
}
function pulse(){
  frames++
  ctx.clearRect(0,0,300,90)
  for(let i=0;i<30;i++){
    ctx.fillStyle='hsl('+((frames+10*i)%360)+' 80% 47%)'
    ctx.fillRect(10*i,24+23*Math.sin(frames*.08+i*.2),9,40)
  }
  statusLine()
  requestAnimationFrame(pulse)
}
statusLine()
requestAnimationFrame(pulse)
document.addEventListener('visibilitychange',()=>{visibleChanges++;statusLine()})
document.querySelector('select').onchange=()=>{
  selected=1
  statusLine()
  requestAnimationFrame(()=>{selected=2;statusLine()})
}
addEventListener("wheel",()=>document.querySelector("span").textContent="Wheels: "+ ++wheels)
function position(){
  document.getElementById("position").textContent=scrollY>0?"Scrolled":"Top"
  const top = document.querySelector("header").getBoundingClientRect().top
  document.getElementById("viewport").textContent="Scroll "+scrollY+" Header "+top+" Offset "+visualViewport.offsetTop+" Height "+visualViewport.height+" Scale "+visualViewport.scale
}
addEventListener("scroll",position)
visualViewport.addEventListener("resize",position)
visualViewport.addEventListener("scroll",position)
document.addEventListener("visibilitychange",position)
position()
document.querySelector("button").onclick=()=>{
  document.querySelector("p").textContent="Clicks: "+ ++clicks
  document.body.style.background="#d1f6da"
  requestAnimationFrame(()=>{painted++;statusLine()})
}
</script>`

export async function previewFrame(command) {
  const {files} = await command('screenshot')
  assert.equal(files?.length, 1)
  const png = Buffer.from(files[0].data, 'base64')
  assert.equal(png.toString('hex', 0, 8), '89504e470d0a1a0a')
  return {png, size: [png.readUInt32BE(16), png.readUInt32BE(20)]}
}

// Target the field once. Subsequent input must reach it through the current focus.
export async function focusLauncher(port) {
  // The keyboard can cover the recent tabs filter when we return.
  const key = 'launcher-server-add-input'
  assert((await request(port, 'wait', {key, timeout: 35})).matched, key)
  await request(port, 'input', {type: 'tap', key, awaitFrame: true})
  return async text => {
    await request(port, 'input', {events: [{type: 'paste', text, t: 0}], awaitFrame: true})
    return (await accessibility(port, key)).find(n => n.role === 'text-input')?.value
  }
}

export async function tapTab(port, key) {
  if ((await request(port, 'find', {key: 'project-tabs-picker-trigger'})).matched) {
    await request(port, 'input', {type: 'tap', key: 'project-tabs-picker-trigger', awaitFrame: true})
    assert((await request(port, 'wait', {key, timeout: 35})).matched, key)
  }
  await request(port, 'input', {type: 'tap', key, awaitFrame: true})
}

export async function exerciseHiddenPreview(port, browser, save, sample = () => {}) {
  const site = createServer((_, res) => res.writeHead(200, {'content-type': 'text/html'}).end(page))
  const wait = async key => assert((await request(port, 'wait', {key, timeout: 35})).matched, key)
  const tap = key => request(port, 'input', {type: 'tap', key, awaitFrame: true})
  try {
    await new Promise((ok, fail) => site.once('error', fail).listen(0, '127.0.0.1', ok))
    const url = `http://127.0.0.1:${site.address().port}/`
    const {value: tab} = await browser.send({type: 'tabs.open', url})
    assert(tab.id && !tab.loadError, tab.loadError)
    const command = (type, fields) => browser.send({type, tabID: tab.id, ...fields})
    const outline = async () => {
      const {value} = await command('snapshot')
      assert.equal(value.tab.generation, tab.generation)
      return value.content
    }
    await wait('web-preview-close')
    const mark = async stage => {
      const text = await outline()
      const state = text.match(/Frames (\d+) Hidden (\d+) Changes \d+ Choice (\d+) Paint (\d+)/)
      assert(state, `Missing page counters at ${stage}`)
      const viewport = text.match(/Scroll ([-.\d]+) Header ([-.\d]+) Offset [-.\d]+ Height [-.\d]+ Scale [-.\d]+/)
      assert(viewport, `Missing viewport at ${stage}`)
      console.log(`[mobile-preview] motion ${stage} ${Date.now()} ${state[0]} ${viewport[0]}`)
      sample(stage)
      const [, frames, hidden, choice, paint] = state.map(Number)
      const [, scroll, header] = viewport.map(Number)
      return {frames, hidden, choice, paint, scroll, header}
    }
    await delay(800)
    const visible = await mark('visible')
    await delay(3000)
    const front = await mark('visibleEnd')
    // At fractional Android densities the CSS viewport rounds differently
    // from the native view. Compare the actual PNG dimensions in both states.
    let size
    const capture = async () => {
      const {png, size: dimensions} = await previewFrame(command)
      size ??= dimensions
      assert.deepEqual(dimensions, size, 'The preview changed size behind the other tab')
      return png
    }
    await capture()
    console.log(`[mobile-preview] visible capture ${size.join('x')}`)
    const initial = await outline()
    const ref = label => {
      const match = initial.match(new RegExp(`"${label}" \\[(e\\d+)\\]`))
      assert(match, `Missing ${label}: ${initial.slice(0, 400)}`)
      return match[1]
    }
    await tap('project-tabs-new')
    await wait('launcher-browse-card')
    const paste = await focusLauncher(port)
    assert.equal(await paste('abc'), 'abc')
    await delay(900)
    const idle = await mark('hidden')
    await delay(3000)
    const read = await mark('hiddenEnd')
    await command('select', {ref: ref('Choice'), values: ['b']})
    await delay(850)
    const chosen = await mark('choice')
    assert.equal(chosen.scroll, 0, 'Selecting an option moved the fixed form')
    assert.equal(chosen.header, front.header)
    await delay(750)
    assert.deepEqual(await mark('afterChoice'), chosen, 'Selection kept the hidden page animating')
    await command('fill', {ref: ref('Note'), text: 'Field 42'})
    const filled = await mark('filled')
    assert.equal(filled.scroll, 0, 'Filling a field moved the fixed form')
    assert.equal(filled.header, front.header)
    await command('click', {ref: ref('Count')})
    await command('scroll', {deltaY: 210})
    const hidden = await outline()
    assert.match(hidden, /Field 42/)
    assert.match(hidden, /Clicks: 1\b/)
    assert.match(hidden, /Wheels: 1\b/)
    await mark('input')
    await save(await capture())
    // Let the final scroll settle before comparing two idle samples.
    await delay(900)
    const settled = await mark('afterCapture')
    await delay(3000)
    const painted = await mark('afterIdle')
    // A standalone capture wakes a parked page without starting another gesture.
    await save(await capture(), 'idle')
    await delay(450)
    const stopped = await mark('standalone')
    await delay(900)
    assert.deepEqual(await mark('rest'), stopped, 'Standalone capture left the frame clock running')
    assert.equal(stopped.hidden, 1)
    assert((await request(port, 'find', {key: 'launcher-browse-card'})).matched, 'Preview took over the screen')
    assert.equal(await paste('def'), 'abcdef')
    await tapTab(port, 't-tab-0')
    await wait('web-preview-close')
    const restored = await outline()
    assert.match(restored, /Field 42/)
    assert.match(restored, /Clicks: 1\b/)
    assert.match(restored, /Wheels: 1\b/)
    assert.match(restored, /Scrolled/)
    await delay(850)
    const returned = await mark('returned')
    assert.equal(returned.hidden, 0)
    assert(front.frames > visible.frames && returned.frames > stopped.frames, 'Visible page did not animate')
    assert.equal(idle.hidden, 1)
    assert.deepEqual(read, idle, 'Reading the hidden preview ran its animation')
    assert.equal(chosen.choice, 2, 'The selection did not draw before the next gesture')
    assert.equal(painted.paint, 1, 'The click did not draw behind the other tab')
    assert.equal(painted.hidden, 1)
    assert.deepEqual(painted, settled, 'The hidden preview kept animating after capture')
    // Send the requests close together. Record which completed first.
    for (const [stage, tab, target] of [
      ['leaving', 't-tab-1', 'launcher-browse-card'],
      ['returning', 't-tab-0', 'web-preview-close'],
    ]) {
      const start = Date.now()
      const [png] = await Promise.all([
        capture().then(png => {
          console.log(`[mobile-preview] ${stage} capture replied at ${Date.now() - start} ms`)
          return png
        }),
        delay(75).then(async () => {
          await tapTab(port, tab)
          console.log(`[mobile-preview] ${stage} tab frame at ${Date.now() - start} ms`)
        }),
      ])
      await wait(target)
      await save(png, stage)
      if (stage === 'leaving') {
        await delay(450)
        const away = await mark('left')
        assert.equal(away.hidden, 1)
        await delay(900)
        assert.deepEqual(await mark('leftIdle'), away, 'Leaving during capture kept the preview animating')
      }
      const text = await outline()
      assert.match(text, /Field 42/)
      assert.match(text, /Clicks: 1\b/)
      assert.match(text, /Wheels: 1\b/)
    }
  } finally {
    site.close()
    site.closeAllConnections()
  }
}
