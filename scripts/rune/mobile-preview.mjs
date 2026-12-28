import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {accessibility, request} from './mobile-html.mjs'

const page = `<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Preview exercise</title>
<style>body{height:3000px;font:20px sans-serif}header{position:fixed;top:10px}input,button{font:inherit}</style>
<header><input aria-label="Note"><button>Count</button><p>Clicks: 0</p><span></span><div id="position"></div></header>
<div style="padding-top:440px">Scroll marker</div>
<script>
let clicks=0,wheels=0
addEventListener("wheel",()=>document.querySelector("span").textContent="Wheels: "+ ++wheels)
addEventListener("scroll",()=>document.getElementById("position").textContent=scrollY>0?"Scrolled":"Top")
document.querySelector("button").onclick=()=>{
  document.querySelector("p").textContent="Clicks: "+ ++clicks
  document.body.style.background="#d1f6da"
}
</script>`

export async function exerciseHiddenPreview(port, browser, save) {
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
    const initial = await outline()
    const ref = label => {
      const match = initial.match(new RegExp(`"${label}" \\[(e\\d+)\\]`))
      assert(match, `Missing ${label}: ${initial.slice(0, 400)}`)
      return match[1]
    }
    await tap('project-tabs-new')
    await wait('launcher-browse-card')
    const field = (await request(port, 'find', {key: 'recent-filter'})).matched
      ? 'recent-filter' : 'launcher-server-add-input'
    await wait(field)
    await tap(field)
    // Send to the focused control, without targeting it again after the page acts.
    const type = async (text, expected) => {
      await request(port, 'input', {events: [{type: 'paste', text, t: 0}], awaitFrame: true})
      const nodes = await accessibility(port, field)
      assert(nodes.some(n => n.role === 'text-input' && n.value === expected), `Expected ${expected} in ${field}`)
    }
    await type('abc', 'abc')
    await command('fill', {ref: ref('Note'), text: 'Field 42'})
    await command('click', {ref: ref('Count')})
    await command('scroll', {deltaY: 210})
    const hidden = await outline()
    assert.match(hidden, /Field 42/)
    assert.match(hidden, /Clicks: 1\b/)
    assert.match(hidden, /Wheels: 1\b/)
    const {files} = await command('screenshot')
    assert.equal(files?.length, 1)
    const png = Buffer.from(files[0].data, 'base64')
    assert.equal(png.toString('hex', 0, 8), '89504e470d0a1a0a')
    await save(png)
    assert((await request(port, 'find', {key: 'launcher-browse-card'})).matched, 'Preview took over the screen')
    await type('def', 'abcdef')
    await tap('t-tab-0')
    await wait('web-preview-close')
    const restored = await outline()
    assert.match(restored, /Field 42/)
    assert.match(restored, /Clicks: 1\b/)
    assert.match(restored, /Wheels: 1\b/)
    assert.match(restored, /Scrolled/)
  } finally {
    site.close()
    site.closeAllConnections()
  }
}
