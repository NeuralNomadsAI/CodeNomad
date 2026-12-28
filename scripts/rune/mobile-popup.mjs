import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {setTimeout as delay} from 'node:timers/promises'
import {accessibility, request} from './mobile-html.mjs'

const head = '<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">'
const form = `${head}<title>Sign in</title><input aria-label="Draft">
<button id="finish">Finish</button><button id="child">Connect</button><output></output>
<div id="layout"></div>
<script>
let login
const statusLine = document.querySelector('output')
function measure() {
  const box = document.getElementById('finish').getBoundingClientRect()
  document.getElementById('layout').textContent = 'Viewport ' + innerWidth + 'x' + innerHeight +
    ' Scale ' + visualViewport.scale + ' Button ' + Math.round(box.x) + ',' + Math.round(box.y)
}
visualViewport.addEventListener('resize', measure)
visualViewport.addEventListener('scroll', measure)
document.addEventListener('visibilitychange', measure)
measure()
for (const button of document.querySelectorAll('button')) button.onclick = () => {
  login = window.open('./' + button.id, '_blank', 'popup,width=400,height=500')
  statusLine.textContent = login ? 'Waiting' : 'Blocked'
  document.body.style.background = 'white'
}
addEventListener('message', event => {
  if (event.source !== login) return
  statusLine.textContent = event.data
  if (event.data === 'Finished') {
    const child = login
    child.postMessage('Close', '*')
    const check = setInterval(() => {
      if (!child.closed) return
      clearInterval(check)
      statusLine.textContent = 'Closed away'
      document.body.style.background = '#d1f6da'
    }, 100)
  }
})
</script>`
const finish = `${head}<title>Done</title><h1>Finished</h1>
<script>
addEventListener('message', event => {
  if (event.source === opener && event.data === 'Close') window.close()
})
opener.postMessage(document.hidden ? 'Finished' : 'Shown too soon', '*')
</script>`
const popup = `${head}<title>Account</title><body style="background:#d1f6da"><h1>Choose account</h1>
<script>
const report = () => opener.postMessage(document.hidden ? 'Child waiting' : 'Child visible', '*')
addEventListener('visibilitychange', report)
report()
</script>`

// Run after the preview exercise, with its launcher tab still open.
export async function exercisePopup(port, browser, capture) {
  const visits = []
  const site = createServer((req, res) => {
    if (req.url === '/child' || req.url === '/finish') visits.push(req.url)
    res.writeHead(200, {'content-type': 'text/html'}).end(
      req.url === '/child' ? popup : req.url === '/finish' ? finish : form,
    )
  })
  const tap = async (key, next) => {
    await request(port, 'input', {type: 'tap', key, awaitFrame: true})
    assert((await request(port, 'wait', {key: next, timeout: 35})).matched, next)
  }
  try {
    await new Promise((ok, fail) => site.once('error', fail).listen(0, '127.0.0.1', ok))
    const url = `http://127.0.0.1:${site.address().port}/`
    // Close the measured view. The new one must handle the first edit and
    // click in the background, before the tab has ever laid it out.
    await tap('web-preview-close', 'session-composer')
    await tap('t-tab-1', 'launcher-browse-card')
    const {value: tab} = await browser.send({type: 'tabs.open', url})
    assert(tab.id && !tab.loadError, tab.loadError)
    const send = (type, fields) => browser.send({type, tabID: tab.id, ...fields})
    const read = async () => {
      const {value} = await send('snapshot')
      assert.equal(value.tab.generation, tab.generation)
      return value.content
    }
    const waitFor = async expected => {
      let text = await read()
      for (let i = 0; i < 20 && !expected.test(text) && !/Blocked|Shown too soon/.test(text); i++) {
        await delay(250)
        text = await read()
      }
      assert.match(text, expected)
      return text
    }
    const initial = await read()
    const ref = label => {
      const match = initial.match(new RegExp(`"${label}" \\[(e\\d+)\\]`))
      assert(match, `Missing ${label}`)
      return match[1]
    }
    await send('fill', {ref: ref('Draft'), text: 'Keep this draft'})
    const state = await read()
    assert.match(state, /Keep this draft/)
    console.log('[ios-e2e] sign-in before first display:', state.match(/Viewport [\dx]+ Scale [.\d]+ Button [-\d,]+/)?.[0])
    await send('click', {ref: ref('Finish')})
    await waitFor(/Closed away/)
    const {files} = await send('screenshot')
    const png = Buffer.from(files[0].data, 'base64')
    await capture('popup-hidden', png)
    console.log('[ios-e2e] sign-in hidden PNG:', png.readUInt32BE(16), png.readUInt32BE(20))
    assert((await request(port, 'find', {key: 'launcher-browse-card'})).matched, 'First edit revealed the page')
    await tap('t-tab-0', 'web-preview-close')
    await capture('popup-closed')
    assert.match(await read(), /Keep this draft/)

    await tap('t-tab-1', 'launcher-browse-card')
    const field = (await request(port, 'find', {key: 'recent-filter'})).matched
      ? 'recent-filter' : 'launcher-server-add-input'
    await request(port, 'input', {type: 'tap', key: field, awaitFrame: true})
    const paste = async text => {
      await request(port, 'input', {events: [{type: 'paste', text, t: 0}], awaitFrame: true})
      return (await accessibility(port, field)).find(n => n.role === 'text-input')?.value
    }
    assert.match(await paste('xy'), /xy/)
    await send('click', {ref: ref('Connect')})
    await waitFor(/Child waiting/)
    assert.match(await paste('z'), /xyz/)
    await capture('popup-away')
    assert.match(await read(), /Child waiting/)
    await tap('t-tab-0', 'web-preview-close')
    const returned = await waitFor(/Child visible/)
    assert.match(returned, /Keep this draft/)
    await capture('popup-returned')
    assert.deepEqual(visits, ['/finish', '/child'])
    console.log('[ios-e2e] sign-in: closed away, then child waiting and visible, two requests, both drafts kept')
  } finally {
    site.close()
    site.closeAllConnections()
  }
}
