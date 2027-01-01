import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {setTimeout as delay} from 'node:timers/promises'
import {request} from './mobile-html.mjs'
import {focusLauncher, previewFrame, tapTab} from './mobile-preview.mjs'

const head = '<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">'
const form = `${head}<title>Sign in</title><input aria-label="Draft">
<button id="finish">Finish</button><button id="child">Connect</button><output></output>
<div id="layout"></div>
<footer style="position:fixed;left:8px;bottom:8px"><input aria-label="Bottom"><button>Apply</button></footer>
<script>
let login
let applications = 0
document.querySelector('footer button').onclick = function () { this.textContent = 'Applied ' + ++applications }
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
for (const button of document.querySelectorAll('#finish, #child')) button.onclick = () => {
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
    if (req.url === '/child' || req.url === '/finish') {
      visits.push(req.url)
      console.log('[ios-e2e] sign-in request:', req.method, req.url)
    }
    res.writeHead(200, {'content-type': 'text/html'}).end(
      req.url === '/child' ? popup : req.url === '/finish' ? finish : form,
    )
  })
  const tap = async (key, next) => {
    if (key.startsWith('t-tab-')) {
      await tapTab(port, key)
    } else {
      await request(port, 'input', {type: 'tap', key, awaitFrame: true})
    }
    assert((await request(port, 'wait', {key: next, timeout: 35})).matched, next)
  }
  try {
    await new Promise((ok, fail) => site.once('error', fail).listen(0, '127.0.0.1', ok))
    const url = `http://127.0.0.1:${site.address().port}/`
    // Close the measured view. The new one must handle the first edit and
    // click in the background, before the tab has ever laid it out.
    await tap('web-preview-close', 'session-composer')
    await tap('t-tab-1', 'launcher-browse-card')
    const paste = await focusLauncher(port)
    assert.equal(await paste('x'), 'abcdefx')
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
    await send('fill', {ref: ref('Bottom'), text: 'Bottom draft'})
    await send('click', {ref: ref('Apply')})
    const applied = await read()
    assert.match(applied, /Bottom draft/)
    assert.match(applied, /Applied 1\b/)
    const {png, size} = await previewFrame(send)
    await capture('popup-hidden', png)
    console.log('[ios-e2e] sign-in hidden PNG:', size.join('x'))
    assert((await request(port, 'find', {key: 'launcher-browse-card'})).matched, 'First edit revealed the page')
    assert.equal(await paste('y'), 'abcdefxy')
    await tap('t-tab-0', 'web-preview-close')
    await capture('popup-closed')
    const shown = await read()
    assert.match(shown, /Keep this draft/)
    assert.match(shown, /Bottom draft/)
    assert.match(shown, /Applied 1\b/)

    await tap('t-tab-1', 'launcher-browse-card')
    const resume = await focusLauncher(port)
    await send('click', {ref: ref('Connect')})
    await waitFor(/Child waiting/)
    assert.equal(await resume('z'), 'abcdefxyz')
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
