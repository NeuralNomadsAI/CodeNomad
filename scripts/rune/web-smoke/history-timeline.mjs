import assert from 'node:assert/strict'
import {markerFilters} from '../web-marker-filters.mjs'

// Rune's web a11y mirror defers scroll-only geometry updates up to 750 ms + 250 ms idle (schedule.rs).
const SCROLL_DEFER_SETTLE_MS = 1200

// Read two passages and the conversation viewport atomically from [data-rune-a11y], rejecting on timeout.
async function waitOrderedPassages(page, regionName, firstText, secondText, requireOverflow = false) {
  const handle = await page.waitForFunction(
    ({regionName, firstText, secondText, requireOverflow}) => {
      const root = document.querySelector('[data-rune-a11y]')
      const regions = root
        ? [...root.querySelectorAll('[role="region"],section[aria-label],aside[aria-label]')].filter(
            el => (el.getAttribute('aria-label') ?? '').trim() === regionName,
          )
        : []
      if (regions.length !== 1) return null
      const rectOf = el => {
        if (!el) return null
        const r = el.getBoundingClientRect()
        return r.width > 0 && r.height > 0 ? {x: r.x, y: r.y, width: r.width, height: r.height} : null
      }
      const find = text => {
        const matches = [...regions[0].querySelectorAll('p,[role="paragraph"]')].filter(
          el => (el.textContent ?? '').trim() === text,
        )
        return matches.length === 1 ? rectOf(matches[0]) : null
      }
      const bounds = rectOf(regions[0])
      const first = find(firstText)
      const second = find(secondText)
      if (!bounds || !first || !second || !(first.y + first.height <= second.y + 1)) return null
      if (
        requireOverflow &&
        (!(first.y + first.height < bounds.y) ||
          !(second.y >= bounds.y && second.y + second.height <= bounds.y + bounds.height) ||
          !(first.y + first.height < second.y))
      ) {
        return null
      }
      return {bounds, first, second}
    },
    {regionName, firstText, secondText, requireOverflow},
    {timeout: 15000},
  )
  try {
    return await handle.jsonValue()
  } finally {
    await handle.dispose()
  }
}

export async function runTouchHistory({page, context, messages, history, controls, gates}) {
  const {waitStableBox, press, reading} = controls
  const cdp = await context.newCDPSession(page)
  const release = Promise.withResolvers()
  const isBefore = res => res.url().endsWith('/session-history/window') && res.postDataJSON()?.target?.kind === 'before'
  const requestedBody = history.findLast(r => r.input.sessionID === 'ses_existing' && r.input.target.kind === 'latest').body
  assert.equal(requestedBody.messages.length, 12)
  assert.deepEqual(requestedBody.older, {kind: 'before', messageID: requestedBody.messages[0].id})
  const mirror = page.locator('[data-rune-a11y]')
  const regionName = messages['settings.voice.conversation.title']
  const viewport = mirror.getByRole('region', {name: regionName, exact: true})
  const anchor = viewport.getByText('Fixture passage 210', {exact: true})
  // Wait for one atomic mirror reading with passage 210 above the viewport, Existing answer visible, and chronological order.
  const {bounds, first: initial} = await waitOrderedPassages(
    page,
    regionName,
    'Fixture passage 210',
    'Existing answer',
    true,
  )
  const before = []
  const record = req => {
    if (isBefore(req)) before.push(req.postDataJSON())
  }
  page.on('request', record)
  const requested = page.waitForRequest(isBefore)
  const received = page.waitForResponse(res => res.ok() && isBefore(res.request()))
  void requested.catch(() => {})
  void received.catch(() => {})
  const loading = mirror.getByText(messages['history.navigation.loading'], {exact: true}).first()
  gates.setHoldOlder(release.promise)
  const touchAt = (type, y) => cdp.send('Input.dispatchTouchEvent', {type, touchPoints: y ? [{x: 180, y}] : []})
  let held
  let touching = false
  try {
    await touchAt('touchStart', 132)
    touching = true
    for (let y = 156; y <= 588; y += 24) {
      await touchAt('touchMove', y)
      await page.evaluate(() => new Promise(requestAnimationFrame))
    }
    assert.deepEqual((await requested).postDataJSON().target, requestedBody.older)
    await loading.waitFor()
    await touchAt('touchEnd')
    touching = false
    // Wait for touch momentum and deferred scroll-mirror updates to settle while Before is held.
    held = await waitStableBox(anchor, 'Fixture passage 210', {bounds, settleMs: SCROLL_DEFER_SETTLE_MS, tolerance: 0})
    await loading.waitFor()
    assert(
      held && held.y >= bounds.y && held.y + held.height <= bounds.y + bounds.height && held.y > initial.y,
      'The swipe must reveal the first passage while Before is pending',
    )
  } finally {
    if (touching) await touchAt('touchEnd').catch(() => {})
    release.resolve()
  }
  const older = await (await received).json()
  assert.equal(older.status, 'window')
  assert.equal(older.messages.length, 196)
  assert.deepEqual(
    older.messages.slice(-12).map(row => row.id),
    requestedBody.messages.map(row => row.id),
  )
  await loading.waitFor({state: 'detached'})
  await viewport.getByText('Fixture passage 209', {exact: true}).waitFor({state: 'attached'})
  await waitOrderedPassages(page, regionName, 'Fixture passage 209', 'Fixture passage 210')
  const after = await waitStableBox(anchor, 'Fixture passage 210', {bounds, settleMs: SCROLL_DEFER_SETTLE_MS, tolerance: 0})
  assert(after && Math.abs(after.y - held.y) <= 2, `Before moved passage 210 from ${held.y} to ${after?.y}`)
  assert.equal(history.filter(item => item.input.target.kind === 'before').length, 1)
  await press(messages['rune.latest'])
  await reading()
  await mirror.getByRole('button', {name: messages['rune.latest'], exact: true}).waitFor({state: 'detached'})
  page.off('request', record)
  assert.deepEqual(before, [{sessionID: 'ses_existing', target: requestedBody.older}])
}

export async function runDesktopTimeline({
  page,
  context,
  url,
  values,
  messages,
  width,
  height,
  routes,
  history,
  controls,
  gates,
  attestedPatch,
}) {
  const {present, waitStableBox, press, reading} = controls
  const mirror = page.locator('[data-rune-a11y]')
  const regionName = messages['settings.voice.conversation.title']
  const viewport = mirror.getByRole('region', {name: regionName, exact: true})
  const rail = mirror.getByRole('navigation', {name: messages['messageTimeline.ariaLabel']})
  const box = await rail.boundingBox()
  assert(box, 'The conversation must mount the timeline')
  const outline = page.waitForResponse(res => res.url().endsWith('/session-history/outline') && res.ok())
  const tool = rail.getByRole('button', {name: 'read', exact: true})
  await page.mouse.move(box.x + 10, box.y + 10)
  await page.mouse.wheel(0, -100000)
  // The index can arrive before or after the normal latest-window response.
  await Promise.race([outline, tool.waitFor({state: 'attached'})])
  await page.mouse.wheel(0, -100000)
  await tool.waitFor()
  const toolBox = await tool.boundingBox()
  assert(toolBox)
  const pages = () => routes.filter(route => route.path.endsWith('/session-history/window')).length
  const noPage = pages()
  const tip = mirror.locator('p').and(mirror.getByText('Indexed tool excerpt message-00000', {exact: true}))
  await page.mouse.move(box.x - 420, box.y + 190)
  const cdp = await context.newCDPSession(page)
  const touchPoint = {x: toolBox.x + toolBox.width / 2, y: toolBox.y + toolBox.height / 2}
  await cdp.send('Input.dispatchTouchEvent', {type: 'touchStart', touchPoints: [touchPoint]})
  try {
    await page.waitForTimeout(280)
    assert.equal(await tip.count(), 0, 'Holding a touch must not open a preview')
  } finally {
    await cdp.send('Input.dispatchTouchEvent', {type: 'touchCancel', touchPoints: []})
    await cdp.detach()
  }
  await page.mouse.move(touchPoint.x, touchPoint.y)
  await tip.waitFor()
  const described = tool.and(rail.locator('[aria-description$="Final token"]'))
  await described.waitFor()
  assert.equal(
    await described.getAttribute('aria-description'),
    'Indexed tool excerpt message-00000 ' + 'Additional visible text. '.repeat(25) + 'Final token',
  )
  assert.equal(pages(), noPage, 'Preview must not page the transcript')
  const tipBox = await tip.boundingBox()
  assert(tipBox && tipBox.x >= 0 && tipBox.y >= 0 && tipBox.x + tipBox.width <= width + 1 && tipBox.y + tipBox.height <= height + 1)
  await page.mouse.move(tipBox.x + tipBox.width / 2, tipBox.y + tipBox.height / 2)
  await page.waitForTimeout(200) // More than the close grace period after leaving the marker.
  await tip.waitFor()
  await page.keyboard.press('Escape')
  await tip.waitFor({state: 'detached'})
  await page.mouse.move(box.x - 420, box.y + 190)
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))
  const revisited = await tool.boundingBox()
  assert(revisited)
  await page.mouse.move(revisited.x + revisited.width / 2, revisited.y + revisited.height / 2, {steps: 8})
  await tip.waitFor()
  await page.mouse.wheel(0, 96)
  await tip.waitFor({state: 'detached'})
  await page.mouse.wheel(0, -100000)
  await tool.waitFor()
  await page.mouse.move(box.x - 40, box.y + 25)
  const run = tool.locator('xpath=following-sibling::button[1]')
  // A scrolled-out marker can still have a visible box in the accessibility mirror.
  const waitForRun = () => waitStableBox(run, 'Timeline text marker', {bounds: box})
  await waitForRun()
  const before = history.filter(r => r.input.target.kind === 'around').length
  const result = page.waitForResponse(
    res => res.url().endsWith('/session-history/window') && res.ok() && res.request().postDataJSON()?.target?.kind === 'around',
  )
  await run.click({force: true})
  assert.equal((await result).request().postDataJSON().target.messageID, 'message-00000')
  const exact = mirror.getByRole('paragraph').filter({hasText: 'Exact position in the old message'})
  await exact.waitFor()
  assert(Math.abs((await exact.boundingBox()).y - box.y) < 8, 'The text block, not its message header, must land at the reading line')
  assert.equal(history.filter(r => r.input.target.kind === 'around').length, before + 1)
  const reasoning = run.locator('xpath=following-sibling::button[1]')
  await reasoning.and(rail.getByRole('button', {name: '**Second fixture reasoning**', exact: true})).waitFor()
  const reasoningBox = await reasoning.boundingBox()
  assert(reasoningBox)
  await page.mouse.click(reasoningBox.x + reasoningBox.width / 2, reasoningBox.y + reasoningBox.height / 2)
  const group = mirror.getByRole('button', {
    name: messages['messageBlock.reasoning.thinkingLabel'] + ' Second fixture reasoning',
    exact: true,
  })
  await group.waitFor()
  await reasoning.and(rail.locator(`[aria-description^="${messages['messageTimeline.current']}"]`)).waitFor()
  assert(Math.abs((await group.boundingBox()).y - box.y) < 16, 'The second reasoning run must land on its own group')
  assert.equal(history.filter(r => r.input.target.kind === 'around').length, before + 1, 'A resident jump uses no window')
  await page.mouse.move(box.x - 40, box.y + 25)
  await reasoning.and(rail.locator(`[aria-description="${messages['messageTimeline.current']}"]`)).waitFor()
  const runTarget = 'Exact position in the old message'
  await run.and(rail.getByRole('button', {name: runTarget, exact: true})).waitFor()
  const runLabel = (await run.getAttribute('aria-label'))?.trim() ?? ''
  assert.equal(runLabel, runTarget, 'Timeline text marker must expose its target label in aria-label')
  await page.keyboard.press('Shift+Tab')
  // The mirror buttons are not DOM tab stops; Rune keeps focus on its active application canvas.
  await page.waitForFunction(label => {
    const active = document.activeElement
    if (!active?.matches?.('canvas[data-rune-canvas]')) return false
    const id = active.getAttribute('aria-activedescendant')
    const desc = id ? document.getElementById(id) : null
    const role = desc?.getAttribute('role') ?? (desc?.localName === 'button' ? 'button' : null)
    const name = (desc?.getAttribute('aria-label') ?? desc?.textContent ?? '').trim()
    return role === 'button' && name === label
  }, runLabel)
  const focusedPreview = run.and(rail.locator('[aria-description*="Exact position in the old message"]'))
  await focusedPreview.waitFor()
  await page.setViewportSize({width: width - 40, height})
  await focusedPreview.waitFor({state: 'detached'})
  await page.setViewportSize({width, height})
  await page.waitForFunction(
    ({w, h, right}) => {
      const c = document.querySelector('canvas[data-rune-canvas]')?.getBoundingClientRect()
      const nav = document.querySelector('[data-rune-a11y] nav')?.getBoundingClientRect()
      return c && nav && Math.abs(c.width - w) <= 1 && Math.abs(c.height - h) <= 1 && Math.abs(nav.right - right) <= 2
    },
    {w: width, h: height, right: box.x + box.width},
  )
  assert.equal(history.filter(r => r.input.target.kind === 'around').length, before + 1, 'Keyboard preview and resize stay local')
  for (const passage of ['Native compacted passage', 'Native conversation context']) {
    const marker = rail.getByRole('button', {name: passage, exact: true})
    await marker.click({force: true})
    await marker.and(rail.locator(`[aria-description^="${messages['messageTimeline.current']}"]`)).waitFor()
    const content = mirror.getByRole('paragraph').filter({hasText: passage})
    await content.waitFor()
    await page.evaluate(
      ({text, top}) =>
        new Promise((resolve, reject) => {
          const until = performance.now() + 5000
          let prev = null
          let frames = 0
          const step = timestamp => {
            const el = [...document.querySelectorAll('[data-rune-a11y] p,[data-rune-a11y] [role="paragraph"]')].find(node =>
              node.textContent?.includes(text),
            )
            const y = el ? el.getBoundingClientRect().top : null
            if (y !== null && Math.abs(y - top) < 65 && prev !== null && Math.abs(y - prev) < 0.5) {
              if (++frames >= 2) return resolve()
            } else {
              frames = 0
            }
            prev = y
            if (timestamp >= until) return reject(Error(`Native context did not settle: ${text}`))
            requestAnimationFrame(step)
          }
          requestAnimationFrame(step)
        }),
      {text: passage, top: box.y},
    )
    assert(Math.abs((await content.boundingBox()).y - box.y) < 65, 'Native context must land at its dedicated block')
  }
  const readEdge = kind =>
    page.waitForResponse(
      res => res.ok() && res.url().endsWith('/session-history/window') && res.request().postDataJSON()?.target?.kind === kind,
    )
  const latest = mirror.getByRole('button', {name: messages['rune.latest'], exact: true})
  const beforeLatest = pages()
  const [tail] = await Promise.all([readEdge('latest'), press(messages['rune.latest'])])
  assert.equal((await tail.json()).messages.at(-1).id, 'message-00224')
  await reading()
  await latest.waitFor({state: 'detached'})
  const answer = await mirror.getByRole('paragraph').filter({hasText: 'Existing answer'}).boundingBox()
  assert(answer && answer.y >= box.y && answer.y + answer.height <= box.y + box.height, 'One Latest click must show the final answer')
  assert.equal(pages(), beforeLatest + 1, 'Latest must make exactly one window request')
  const older = async () => {
    const started = page.waitForRequest(
      req => req.url().endsWith('/session-history/window') && req.postDataJSON()?.target?.kind === 'before',
    )
    await page.mouse.move(box.x - 130, box.y + 55)
    await page.mouse.wheel(0, -100000)
    // Measuring previously unmounted rows can move the edge again.
    for (let i = 0; i < 8; i++) {
      if (await Promise.race([started, present().then(() => false)])) break
      await page.mouse.wheel(0, -150)
    }
    return (await started).postDataJSON().target
  }
  const resident = rail.getByRole('button', {name: 'Existing answer', exact: true})
  await page.mouse.move(box.x + 10, box.y + 10)
  await page.mouse.wheel(0, 100000)
  await resident.waitFor()
  const release = Promise.withResolvers()
  gates.setHoldOlder(release.promise)
  try {
    assert.deepEqual(await older(), (await tail.json()).older)
    await page.mouse.move(box.x + 10, box.y + 10)
    await page.mouse.wheel(0, 100000)
    await resident.waitFor()
    await resident.click({force: true})
    await resident.and(rail.locator(`[aria-description^="${messages['messageTimeline.current']}"]`)).waitFor()
  } finally {
    release.resolve()
  }
  await reading()
  const visible = history.findLast(r => r.input.target.kind === 'latest')
  assert(visible?.body?.older?.messageID, 'Latest window must expose an older cursor')
  await page.mouse.wheel(0, -100000)
  await waitForRun()
  const held = {release: Promise.withResolvers()}
  gates.setHoldAnchor(held)
  try {
    const anchor = page.waitForRequest(
      req => req.url().endsWith('/session-history/window') && req.postDataJSON()?.target?.kind === 'around',
    )
    await run.click({force: true})
    await anchor
    const olderWindow = page.waitForResponse(
      res => res.url().endsWith('/session-history/window') && res.ok() && res.request().postDataJSON()?.target?.kind === 'before',
    )
    assert.deepEqual(await older(), visible.body.older)
    await olderWindow
  } finally {
    held.release.resolve()
    gates.setHoldAnchor(undefined)
  }
  await waitOrderedPassages(page, regionName, 'Fixture passage 21', 'Fixture passage 22')
  await waitStableBox(latest, messages['rune.latest'], {settleMs: SCROLL_DEFER_SETTLE_MS})
  await press(messages['rune.latest'])
  await reading()
  const oldestRead = readEdge('oldest')
  await press(messages['messageSection.scroll.toFirstAriaLabel'])
  const firstWindow = await (await oldestRead).json()
  assert.equal(firstWindow.older, null)
  assert.equal(firstWindow.messages[0].id, 'message-00000')
  await mirror.getByRole('paragraph').filter({hasText: 'Lead before the anchor'}).waitFor()
  const firstBlock = await mirror.getByRole('paragraph').filter({hasText: 'Lead before the anchor'}).boundingBox()
  assert(firstBlock)
  await page.mouse.move(firstBlock.x + 10, firstBlock.y + 10)
  const forward = readEdge('after')
  await page.mouse.wheel(0, 100000)
  await mirror.getByRole('paragraph').filter({hasText: 'Fixture passage 196'}).waitFor()
  await page.mouse.wheel(0, 150)
  const forwardResponse = await forward
  assert.deepEqual(forwardResponse.request().postDataJSON().target, firstWindow.newer)
  const forwardWindow = await forwardResponse.json()
  await waitOrderedPassages(page, regionName, 'Fixture passage 196', 'Fixture passage 197')
  await waitStableBox(latest, messages['rune.latest'], {settleMs: SCROLL_DEFER_SETTLE_MS})
  const beforeReturn = pages()
  let beforeRequest = null
  const returnStarted = page.waitForRequest(
    req => req.url().endsWith('/session-history/window') && req.postDataJSON()?.target?.kind === 'before',
  )
  returnStarted.then(req => {
    beforeRequest = req
  }, () => {})
  const backward = readEdge('before')
  void backward.catch(() => {})
  const viewportBounds = await viewport.boundingBox()
  assert(viewportBounds, 'Conversation viewport must expose bounds before returning to the previous page')
  await page.mouse.move(box.x - 130, box.y + 55)
  await page.mouse.wheel(0, -100000)
  const firstEdge = viewport.getByText('Fixture passage 181', {exact: true})
  const edgeDeadline = Date.now() + 15000
  let prevEdge = null
  let edgeStableSince = 0
  while (!beforeRequest) {
    const stepTimeout = Math.max(1, Math.min(250, edgeDeadline - Date.now()))
    const edgeBox = await Promise.race([
      returnStarted.then(() => null, () => null),
      firstEdge.boundingBox({timeout: stepTimeout}).catch(err => {
        if (err?.name === 'TimeoutError') return null
        throw err
      }),
    ])
    if (beforeRequest) break
    const visibleEdge =
      edgeBox &&
      edgeBox.width > 0 &&
      edgeBox.height > 0 &&
      edgeBox.x >= viewportBounds.x &&
      edgeBox.y >= viewportBounds.y &&
      edgeBox.x + edgeBox.width <= viewportBounds.x + viewportBounds.width &&
      edgeBox.y + edgeBox.height <= viewportBounds.y + viewportBounds.height
    if (visibleEdge) {
      const same =
        prevEdge &&
        Math.abs(edgeBox.x - prevEdge.x) < 0.5 &&
        Math.abs(edgeBox.y - prevEdge.y) < 0.5 &&
        Math.abs(edgeBox.width - prevEdge.width) < 0.5 &&
        Math.abs(edgeBox.height - prevEdge.height) < 0.5
      if (same) {
        if (Date.now() - edgeStableSince >= SCROLL_DEFER_SETTLE_MS) break
      } else {
        prevEdge = edgeBox
        edgeStableSince = Date.now()
      }
    } else {
      prevEdge = null
      edgeStableSince = 0
    }
    assert(Date.now() < edgeDeadline, 'Returning to the previous page did not reach Fixture passage 181')
    await Promise.race([returnStarted.then(() => true, () => false), present().then(() => false)])
  }
  if (!beforeRequest) await page.mouse.wheel(0, -150)
  const [backwardResponse, startedRequest] = await Promise.all([backward, returnStarted])
  assert.equal(pages(), beforeReturn + 1, 'Returning to the previous page must make exactly one window request')
  assert.deepEqual(startedRequest.postDataJSON().target, forwardWindow.older)
  assert.deepEqual(backwardResponse.request().postDataJSON().target, forwardWindow.older)
  await waitOrderedPassages(page, regionName, 'Fixture passage 180', 'Fixture passage 181')
  await waitStableBox(latest, messages['rune.latest'], {settleMs: SCROLL_DEFER_SETTLE_MS})
  await press(messages['rune.latest'])
  await reading()
  await markerFilters(page, messages, url, values.project, {
    touch: false,
    pages,
    attestedPatch: (pathname, body) => attestedPatch(pathname, body, context),
  })
  // The text mirror updates before the newly mounted glyphs finish fading in.
  await page.waitForTimeout(250)
}

export async function runTabletTimeline({page, context, url, values, messages, routes, attestedPatch}) {
  const pages = () => routes.filter(route => route.path.endsWith('/session-history/window')).length
  await markerFilters(page, messages, url, values.project, {
    touch: true,
    pages,
    attestedPatch: (pathname, body) => attestedPatch(pathname, body, context),
  })
}
