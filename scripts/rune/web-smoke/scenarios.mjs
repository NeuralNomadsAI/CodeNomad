import assert from 'node:assert/strict'
import path from 'node:path'
import {now, withBudget} from '../web-budget.mjs'
import {activateControl} from '../web-chromium.mjs'
import {writePrivateFile} from '../web-workspace-policy.mjs'
import {mobileInteraction} from '../web-mobile.mjs'
import {mobileLive, revokedLauncher} from '../web-live.mjs'
import {longPaste} from '../web-paste.mjs'
import {historySearch} from '../web-history-search.mjs'
import {themeNumbers} from '../web-shell.mjs'

export async function runSyntheticScene({
  page,
  values,
  messages,
  out,
  name,
  colorScheme,
  width,
  height,
  touch,
  outputRootReal,
  forbiddenRequests,
  errors,
}) {
  // The DOM editing proxy is ready before the browser presents the GPU handover.
  // Start the synthetic interactions on the canvas that will be sampled.
  const renderer = await page.waitForFunction(() =>
    ['web.handover.done', 'web.gpu.failed', 'web.handover.failed'].find(mark => performance.getEntriesByName(mark).length),
  )
  const rendererMark = await renderer.jsonValue()
  await renderer.dispose()
  // Enter from the field boundary: the transcript has its own variable number of Tab stops.
  const group = await page.getByRole('group', {name: messages['rune.prompt'], exact: true}).boundingBox()
  const action = await page.getByRole('button', {name: messages['promptInput.overlay.send'], exact: true}).boundingBox()
  assert(group && action && action.y > group.y, 'Composer field must have a visible area above its actions')
  const x = group.x + group.width / 2
  const y = (group.y + action.y) / 2
  if (touch) await page.touchscreen.tap(x, y)
  else await page.mouse.click(x, y)
  await page.locator('textarea:focus').waitFor({state: 'attached'})
  const captureFocus = async state => {
    // The editing proxy can receive DOM focus before the canvas presents that frame.
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))
    const buf = await page.screenshot({scale: 'css'})
    await writePrivateFile(path.join(out, `${name}-${colorScheme}-${state}.png`), buf, outputRootReal)
  }
  if (values['paste-only']) await captureFocus('focus')
  await page.keyboard.press('Tab')
  await page.waitForFunction(() => document.activeElement?.tagName !== 'TEXTAREA')
  if (values['paste-only']) await captureFocus('blur')
  await page.keyboard.press('Shift+Tab')
  await page.locator('textarea:focus').waitFor({state: 'attached'})
  const text = 'Rune web\nDeuxième ligne 🦀'
  await page.locator('textarea:focus').fill(text)
  await page.waitForFunction(expected => document.activeElement?.value === expected, text)
  assert.equal(await page.locator('textarea:focus').getAttribute('aria-label'), messages['rune.prompt'])
  if (values['paste-only']) {
    const paste = await longPaste(page, messages)
    assert.deepEqual(forbiddenRequests, [])
    assert.deepEqual(errors, [])
    return {
      earlyRecord: {
        name,
        colorScheme,
        width,
        height,
        emulatedTouch: touch,
        renderer: rendererMark,
        longPaste: paste,
        pass: true,
      },
    }
  }
  const mirror = page.locator('[data-rune-a11y]')
  const conversation = mirror.getByRole('region', {
    name: messages['settings.voice.conversation.title'],
    exact: true,
  })
  const lastMessage = conversation.getByText('Synthetic message 9998')
  await conversation.waitFor()
  await lastMessage.waitFor()
  const conversationBox = await conversation.boundingBox()
  assert(
    conversationBox && conversationBox.width > 0 && conversationBox.height > 0,
    'Synthetic conversation region must expose drawn bounds',
  )
  await page.mouse.move(conversationBox.x + conversationBox.width / 2, conversationBox.y + conversationBox.height / 2)
  await page.mouse.wheel(0, -1200)
  const latest = mirror.getByRole('button', {name: messages['rune.latest'], exact: true})
  await latest.waitFor()
  await activateControl(page, latest, {touch})
  await latest.waitFor({state: 'detached'})
  await lastMessage.waitFor()
  return {earlyRecord: null}
}

export async function verifyAndMeasureScene({
  page,
  context,
  url,
  values,
  messages,
  palette,
  out,
  name,
  colorScheme,
  width,
  height,
  touch,
  control,
  android,
  outputRootReal,
  policy,
  routes,
  history,
  getEventSource,
  forbiddenRequests,
  errors,
  linkedContinuationRecovered,
  linkedAcrossSwitch,
  folderBrowse,
  tap,
  onRestart,
  attestedGet,
  attestedPatch,
  flushTouches,
  gates,
  setMeasured,
}) {
  const canvas = await page.locator('canvas').first().boundingBox()
  assert(canvas && canvas.width > 0 && canvas.height > 0, 'Rune must draw an actual canvas')
  assert(canvas.width <= width + 1 && canvas.height <= height + 1, 'Canvas must follow the supplied viewport')
  const snapshot = await page.locator('body').ariaSnapshot()
  if (values.connected) assert(snapshot.includes('Existing answer'), 'The mirror must include the last reply')
  else assert(snapshot.includes('Synthetic message 9998'), 'Synthetic transcript content must appear in the real accessibility mirror')
  await writePrivateFile(path.join(out, `${name}-${colorScheme}.aria.yml`), snapshot, outputRootReal)
  if (!values.connected) await page.waitForLoadState('networkidle', {timeout: 30_000})
  const png = await page.screenshot({scale: 'css'})
  await writePrivateFile(path.join(out, `${name}-${colorScheme}.png`), png, outputRootReal)
  const composerBox = await page.getByRole('group', {name: messages['rune.prompt'], exact: true}).boundingBox()
  const sendBox = await page.getByRole('button', {name: messages['promptInput.overlay.send'], exact: true}).boundingBox()
  assert(composerBox && sendBox, 'Composer group and action expose their drawn bounds')
  const measured = await page.evaluate(() => ({
    boot: globalThis.__codenomadRuneBoot,
    viewport: {
      width: innerWidth,
      height: innerHeight,
      touch: matchMedia('(pointer:coarse)').matches,
      dpr: devicePixelRatio,
      platform: navigator.userAgentData?.platform,
      mobile: navigator.userAgentData?.mobile,
    },
    canvases: [...document.querySelectorAll('canvas')].map(el => ({width: el.width, height: el.height})),
    resources: performance
      .getEntriesByType('resource')
      .filter(entry => /\.(wasm|ttf|js)(?:$|\?)/.test(entry.name))
      .map(entry => ({
        path: new URL(entry.name).pathname,
        durationMs: entry.duration,
        transferBytes: entry.transferSize,
        encodedBodyBytes: entry.encodedBodySize,
      })),
  }))
  setMeasured(measured)
  if (values.mobile) {
    measured.android = await mobileInteraction(
      page,
      {
        prompt: messages['rune.prompt'],
        send: messages['promptInput.overlay.send'],
        latest: messages['rune.latest'],
      },
      themeNumbers(palette, colorScheme),
    )
    measured.linkedContinuationRecovered = linkedContinuationRecovered
    measured.linkedAcrossSwitch = linkedAcrossSwitch
    measured.folderBrowse = folderBrowse
    measured.network =
      colorScheme === 'dark' ? {rttMs: 80, downloadBytesPerSecond: 2_500_000, uploadBytesPerSecond: 625_000} : 'loopback'
    assert.deepEqual(measured.viewport, {
      width,
      height,
      touch: true,
      dpr: control ? 1 : android.deviceScaleFactor,
      platform: 'Android',
      mobile: true,
    })
    const {width: backingWidth, height: backingHeight} = measured.canvases[0]
    assert(Math.abs(backingWidth - width * measured.viewport.dpr) <= 1 && Math.abs(backingHeight - height * measured.viewport.dpr) <= 1)
    assert.equal(measured.android.touchScroll.moved, true, 'Physical touch dispatch must move the portrait transcript')
    measured.live = await mobileLive({
      page,
      context,
      url,
      messages,
      revoke: control,
      eventSources: getEventSource,
      workspaces: policy.workspaces,
      policy,
      fromLink: !values['same-origin-pairing'],
      tap,
      onRestart,
      attestedGet,
    })
  }
  assert.equal(forbiddenRequests.length, 0, 'Synthetic web smoke must stay offline from API and external origins')
  assert.equal(errors.length, 0, 'Web app must initialize and handle multiline input without JS exceptions')
  if (values.connected) {
    assert(getEventSource(), 'Real browser EventSource must connect')
    const existing = history.filter(row => row.input.sessionID === 'ses_existing')
    assert(existing.length >= 1)
    for (const row of existing) {
      if ((values.mobile || values.timeline || values['touch-history']) && (row.body.status !== 'window' || !row.body.latest)) continue
      const bodies = row.body.messages.map(message => message.text ?? message.content?.[0]?.text)
      if (values.mobile || values.timeline || values['touch-history'] || values['history-search']) {
        assert(bodies.includes('Existing project history') && bodies.includes('Existing answer'))
      } else {
        assert.deepEqual(bodies, ['Existing project history', 'Existing answer'])
      }
    }
    if (!values['history-search']) {
      assert(history.some(row => row.input.sessionID === 'ses_another' && row.body.messages.length === 0))
      assert(
        routes.some(
          row =>
            row.path.endsWith('/instance/api/session') &&
            new URLSearchParams(row.query).has('cursor') &&
            !new URLSearchParams(row.query).has('directory'),
        ),
        'The main checkout must page automatically',
      )
    }
    if (values['history-search'] && (name === 'desktop' || name === 'phone')) {
      await historySearch(page, messages, touch, {
        attestedPatch: (pathname, body) => attestedPatch(pathname, body, context),
        holdNextAnchor() {
          const held = {release: Promise.withResolvers()}
          gates.setHoldAnchor(held)
          return () => {
            held.release.resolve()
            gates.setHoldAnchor(undefined)
          }
        },
        holdNextPreview() {
          const held = Promise.withResolvers()
          gates.setHoldPreview(held)
          return () => {
            held.resolve()
            gates.setHoldPreview(undefined)
          }
        },
      })
    }
    assert.deepEqual(forbiddenRequests, [])
    assert.deepEqual(errors, [])
    const inventory = async () => {
      const response = await attestedGet('/api/workspaces', context)
      assert(response.ok, `Inventory request failed with status ${response.status}`)
      const rows = await response.json()
      assert(Array.isArray(rows) && rows.length <= 128)
      return rows.map(row => row.id)
    }
    const before = await inventory()
    const owned = [...policy.workspaces]
    const retained = before.filter(id => !policy.workspaces.has(id))
    assert(owned.length > 0 && owned.every(id => before.includes(id)), 'Browser must own its admitted occurrences')
    // Closing a browser context skips pagehide; use the product's ordinary departure first.
    const departure = values.mobile ? new URL('/remote-pair', url).href : 'about:blank'
    if (values.mobile) await page.waitForFunction(() => sessionStorage.getItem('codenomad.rune.alpha.client-state.v1'))
    await flushTouches()
    await page.goto(departure)
    let after
    for (const until = Date.now() + 10000; ; ) {
      after = await inventory()
      if (owned.every(id => !after.includes(id))) break
      if (Date.now() >= until) {
        const stage = await page.evaluate(() => sessionStorage.getItem('codenomad.rune.alpha.records-released'))
        assert.fail(`Normal browser departure must release its owned occurrences (stage: ${stage})`)
      }
      await page.waitForTimeout(25)
    }
    assert(retained.every(id => after.includes(id)), 'Departure must preserve every unowned fixture record')
    if (values.mobile) assert.equal(await page.evaluate(() => sessionStorage.getItem('codenomad.rune.alpha.records-released')), '1')
    measured.departure = {owned, retained, ownedRemoved: true, unownedPreserved: true}
    if (values.mobile && control) {
      Object.assign(measured, await revokedLauncher({context, url, messages}))
      assert.equal(forbiddenRequests.length, 0, 'Launcher recovery may not submit a password')
    }
  }
  return {canvas, measured}
}

export async function captureFailureArtifacts({
  page,
  out,
  name,
  colorScheme,
  outputAuthorized,
  outputRootReal,
  flushTouches,
  error,
  errors,
  forbiddenRequests,
  routes,
  history,
  settlements,
  streamEvents,
  clientDiagnostics,
  measured,
  touches,
  lastPress,
}) {
  const bestEffort = (label, fn) => withBudget(now() + 2000, label, fn).catch(() => null)
  await bestEffort('failure flushTouches', () => flushTouches())
  await bestEffort('failure screenshot', async ms => {
    const buf = await page.screenshot({timeout: Math.max(1, ms)})
    if (outputAuthorized && outputRootReal) await writePrivateFile(path.join(out, `${name}-${colorScheme}-failure.png`), buf, outputRootReal)
  })
  const mirror = await bestEffort('failure mirror', ms => page.locator('body').ariaSnapshot({timeout: Math.max(1, ms)}))
  const marks =
    (await bestEffort('failure marks', () =>
      page.evaluate(() => performance.getEntriesByType('mark').map(({name: markName, startTime}) => ({name: markName, startTime}))),
    )) ?? []
  await writePrivateFile(
    path.join(out, `${name}-${colorScheme}-failure.json`),
    JSON.stringify(
      {
        error: error.message,
        errors,
        forbiddenRequests,
        routes,
        history,
        settlements,
        streamEvents,
        clientDiagnostics,
        measured,
        mirror,
        touches,
        lastPress,
        marks,
      },
      null,
      2,
    ),
    outputRootReal,
  ).catch(writeError => console.error(`Failed to write failure artifact: ${writeError.message}`))
}

export async function writeSmokeReport({out, values, searchOnly, records, outputRootReal}) {
  await writePrivateFile(
    path.join(out, 'smoke-report.json'),
    JSON.stringify(
      {
        platform: process.platform,
        browser: 'Chromium headless',
        scene: values.connected ? 'connected' : 'synthetic',
        sessionSearchOnly: searchOnly === true,
        pairingMode: values.mobile ? (values['same-origin-pairing'] ? 'same-origin-control' : 'cross-origin-link') : undefined,
        records,
        pending: [
          'real phone keyboard/IME/autocorrect/dictation',
          'screen reader on physical device',
          'phone power and sustained performance',
          ...(values.connected ? [] : ['Rust-server connected session flow']),
        ],
      },
      null,
      2,
    ) + '\n',
    outputRootReal,
  )
}
