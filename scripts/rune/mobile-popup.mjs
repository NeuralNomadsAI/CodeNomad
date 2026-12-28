import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {setTimeout as delay} from 'node:timers/promises'
import {request} from './mobile-html.mjs'

const head = '<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">'
const form = `${head}<title>Sign in</title><input aria-label="Draft"><button>Connect</button><output></output>
<script>
let child
const statusLine = document.querySelector('output')
document.querySelector('button').onclick = () => {
  child = window.open('./child', 'login', 'popup,width=400,height=500')
  statusLine.textContent = child ? 'Waiting' : 'Blocked'
}
addEventListener('message', event => {
  if (event.source === child) statusLine.textContent = event.data
})
</script>`
const popup = `${head}<title>Account</title><h1>Choose account</h1>
<script>
const report = () => opener.postMessage(document.hidden ? 'Child waiting' : 'Child visible', '*')
addEventListener('visibilitychange', report)
report()
</script>`

// Run after the preview exercise, with its launcher tab still open.
export async function exercisePopup(port, browser, capture) {
  let visits = 0
  const site = createServer((req, res) => {
    const child = req.url === '/child'
    if (child) visits++
    res.writeHead(200, {'content-type': 'text/html'}).end(child ? popup : form)
  })
  const tap = async (key, next) => {
    await request(port, 'input', {type: 'tap', key, awaitFrame: true})
    assert((await request(port, 'wait', {key: next, timeout: 35})).matched, next)
  }
  try {
    await new Promise((ok, fail) => site.once('error', fail).listen(0, '127.0.0.1', ok))
    const url = `http://127.0.0.1:${site.address().port}/`
    const {value: tab} = await browser.send({type: 'tabs.open', url})
    assert(tab.id && !tab.loadError, tab.loadError)
    const send = (type, fields) => browser.send({type, tabID: tab.id, ...fields})
    const read = async () => (await send('snapshot')).value.content
    const waitFor = async expected => {
      let text = await read()
      for (let i = 0; i < 20 && !expected.test(text); i++) {
        await delay(250)
        text = await read()
      }
      return text
    }
    const initial = await read()
    const ref = label => {
      const match = initial.match(new RegExp(`"${label}" \\[(e\\d+)\\]`))
      assert(match, `Missing ${label}`)
      return match[1]
    }
    await send('fill', {ref: ref('Draft'), text: 'Keep this draft'})
    await tap('t-tab-1', 'launcher-browse-card')
    await send('click', {ref: ref('Connect')})
    await waitFor(/Child waiting|Child visible|Blocked/)
    await capture('popup-away')
    const away = await read()
    await tap('t-tab-0', 'web-preview-close')
    await capture('popup-returned')
    const returned = await waitFor(/Child visible|Blocked/)
    const status = text => text.match(/Child waiting|Child visible|Blocked|Waiting/)?.[0]
    console.log(`[ios-e2e] sign-in: ${visits} child requests, ${status(away)} then ${status(returned)}`)
    assert.match(away, /Child waiting/)
    assert.match(returned, /Child visible/)
    assert.match(returned, /Keep this draft/)
    assert.equal(visits, 1)
  } finally {
    site.close()
    site.closeAllConnections()
  }
}
