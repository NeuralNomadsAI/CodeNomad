import assert from 'node:assert/strict'

export async function keyboardViewport(page, m, {kind, prefix, headerHeight, panelPad, field, workspaceId, composer, model}) {
  assert(typeof workspaceId === 'string' && workspaceId.length > 0, `${kind}: explicit workspaceId required`)
  const mirror = page.locator('[data-rune-a11y]')
  const button = key => mirror.getByRole('button', {name: m[key], exact: true})
  const original = page.viewportSize()
  const landscape = original.width > original.height
  const shrink = landscape ? 145 : Math.min(330, original.height - 420)
  const short = {...original, height: original.height - shrink}
  const controls = button('transcriptFilters.title')
  const historyRegion = mirror.getByRole('region', {name: m['settings.voice.conversation.title'], exact: true})
  const send = composer.getByRole('button', {name: m['promptInput.overlay.send'], exact: true})
  // Both the form and the composer use “Envoyer” in French.
  const dockButton = key => button(key).and(page.locator(`:not([role=group][aria-label="${m['rune.prompt']}"] *)`))
  const actionKeys = kind === 'permission'
    ? ['permissionApproval.actions.allowOnce', 'permissionApproval.actions.deny']
    : ['formRequest.submit', 'formRequest.cancel']
  const primary = dockButton(actionKeys.at(-1))
  const newTab = button('instanceTabs.new.ariaLabel')
  const interruptionLabel = kind === 'permission' ? m['permissionApproval.rejectReason.placeholder'] : 'Question field 0'
  const partialInput = kind === 'permission' ? 'Motif partiel — 日本語' : 'Réponse partielle — 🦀'
  const paint = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))
  const flushMirror = async () => {
    await page.waitForTimeout(180)
    await paint()
  }
  const resize = async size => {
    await page.setViewportSize(size)
    await page.waitForFunction(({width, height}) => {
      const canvas = document.querySelector('canvas')?.getBoundingClientRect()
      return canvas && Math.abs(canvas.width - width) < 1 && Math.abs(canvas.height - height) < 1
    }, size)
    await flushMirror()
  }
  const paneGeometry = async () => {
    const tabBtn = await newTab.boundingBox()
    assert(tabBtn)
    return {top: tabBtn.y + tabBtn.height + headerHeight}
  }
  const clippedBox = async locator => {
    await locator.waitFor({state: 'attached'})
    const {top: paneTop} = await paneGeometry()
    return locator.evaluate((el, minTop) => {
      const r = el.getBoundingClientRect()
      let left = Math.max(0, r.left)
      let top = Math.max(minTop, r.top)
      let right = Math.min(innerWidth, r.right)
      let bottom = Math.min(innerHeight, r.bottom)
      for (let p = el.parentElement; p; p = p.parentElement) {
        const s = getComputedStyle(p)
        const b = p.getBoundingClientRect()
        if (/hidden|clip|auto|scroll/.test(s.overflowX)) {
          left = Math.max(left, b.left)
          right = Math.min(right, b.right)
        }
        if (/hidden|clip|auto|scroll/.test(s.overflowY)) {
          top = Math.max(top, b.top)
          bottom = Math.min(bottom, b.bottom)
        }
      }
      const clipW = Math.max(0, right - left)
      const clipH = Math.max(0, bottom - top)
      const fits = r.width > 0 && r.height > 0 && clipW >= r.width - 1 && clipH >= r.height - 1
      return {
        rect: [r.x, r.y, r.width, r.height],
        clip: [left, top, clipW, clipH],
        center: {x: left + clipW / 2, y: top + clipH / 2},
        paneTop: minTop,
        fits,
      }
    }, paneTop)
  }
  const stackPoint = async () => {
    const {top} = await paneGeometry()
    const {height} = page.viewportSize()
    for (const candidate of [model, primary, send, controls]) {
      if (await candidate.count() === 0) continue
      const box = await candidate.boundingBox().catch(() => null)
      if (!box) continue
      const y0 = Math.max(top + 1, box.y + 1)
      const y1 = Math.min(height - 1, box.y + box.height - 1)
      if (y1 >= y0) return {x: box.x + box.width / 2, y: (y0 + y1) / 2}
    }
    const comp = await composer.boundingBox()
    const history = await historyRegion.boundingBox()
    if (comp && history) {
      // The dock gutter scrolls the outer stack even when only the interruption body is visible.
      const agentTop = history.y + history.height
      const y0 = Math.max(top + 2, agentTop + 2)
      const y1 = Math.min(height, comp.y) - 2
      if (y1 >= y0) return {x: comp.x + panelPad, y: (y0 + y1) / 2}
    }
    assert.fail(`No non-history chrome handle inside session-stack [${top}, ${height}]`)
  }
  const wheelStack = async deltaY => {
    const pt = await stackPoint()
    const before = await composer.boundingBox()
    await page.mouse.move(pt.x, pt.y)
    await page.mouse.wheel(0, deltaY)
    await flushMirror()
    // A scroll can reach the canvas before the deferred accessibility bounds.
    for (const end = Date.now() + 1000; Date.now() < end && Math.abs((await composer.boundingBox()).y - before.y) < 0.5;) {
      await page.waitForTimeout(50)
    }
  }
  const reveal = async locator => {
    const initial = await clippedBox(locator)
    if (initial.fits) return initial
    const {top} = await paneGeometry()
    const step = Math.max(24, Math.min(90, Math.floor((page.viewportSize().height - top) / 2)))
    const directions = initial.rect[1] < initial.paneTop ? [-1, 1] : [1, -1]
    for (const direction of directions) {
      let prevY = null
      for (let i = 0; i < 24; i++) {
        const box = await clippedBox(locator)
        if (box.fits) return box
        if (prevY !== null && Math.abs(box.rect[1] - prevY) < 0.5) break
        prevY = box.rect[1]
        await wheelStack(direction * step)
      }
    }
    const box = await clippedBox(locator)
    assert.fail(`The control must remain unclipped inside [paneTop, viewportHeight]: ${JSON.stringify(box)}`)
  }
  const visiblePassages = async () => {
    const {top: paneTop} = await paneGeometry()
    const historyBox = await historyRegion.boundingBox()
    assert(historyBox && historyBox.height > 0, `${kind}: missing history region bounding box`)
    const visibleTop = Math.max(paneTop, historyBox.y)
    const visibleBottom = Math.min(page.viewportSize().height, historyBox.y + historyBox.height)
    const {items, signature} = await historyRegion.evaluate((section, {prefix, historyTop, historyHeight, visibleTop, visibleBottom}) => {
      const paragraphs = [...section.querySelectorAll('p')]
        .map(el => ({text: el.textContent ?? '', rect: el.getBoundingClientRect()}))
        .filter(({rect}) => rect.height > 0)
      const signature = [`${Math.round(historyTop * 2)}:${Math.round(historyHeight * 2)}`]
        .concat(paragraphs.map(({text, rect}) => `${text}@${Math.round((rect.top - historyTop) * 2)}`))
        .join('\n')
      const items = paragraphs
        .filter(({text, rect}) => text.startsWith(prefix) && rect.bottom > visibleTop + 2 && rect.top < visibleBottom - 2)
        .map(({text, rect}) => ({
          text,
          top: rect.top - historyTop,
          bottom: rect.bottom - historyTop,
          index: Number(text.match(/\d+/)?.[0]),
        }))
      return {items, signature}
    }, {prefix, historyTop: historyBox.y, historyHeight: historyBox.height, visibleTop, visibleBottom})
    return {historyBox, paneTop, items, signature}
  }
  // Rune's web a11y mirror defers scroll updates for SCROLL_SETTLE (150ms) then IDLE_TIMEOUT (250ms),
  // capped at SCROLL_MAX_DEFER + IDLE_TIMEOUT (1000ms).
  const HISTORY_MIRROR_CHANGE_MS = 1200
  const HISTORY_MIRROR_QUIET_MS = 450
  const HISTORY_MIRROR_SETTLE_MS = 1800
  const wheelHistory = async (deltaY, beforeSig) => {
    const histBox = await historyRegion.boundingBox()
    assert(histBox && histBox.height > 4, `${kind}: missing history region box before wheel`)
    await page.mouse.move(histBox.x + histBox.width / 2, histBox.y + Math.min(28, histBox.height / 2))
    await page.mouse.wheel(0, deltaY)
    const deadline = Date.now() + HISTORY_MIRROR_CHANGE_MS
    let view = await visiblePassages()
    while (view.signature === beforeSig && Date.now() < deadline) {
      await page.waitForTimeout(50)
      await paint()
      view = await visiblePassages()
    }
    return {view, changed: view.signature !== beforeSig}
  }
  const settleHistoryMirror = async initialView => {
    const deadline = Date.now() + HISTORY_MIRROR_SETTLE_MS
    let latest = initialView
    let stableSince = Date.now()
    while (Date.now() < deadline) {
      await page.waitForTimeout(50)
      await paint()
      const next = await visiblePassages()
      if (next.signature !== latest.signature) {
        latest = next
        stableSince = Date.now()
        continue
      }
      if (Date.now() - stableSince >= HISTORY_MIRROR_QUIET_MS) {
        return {view: latest, stable: true}
      }
    }
    return {view: latest, stable: false}
  }
  const scrollHistoryToTopOfStack = async () => {
    for (let i = 0; i < 16; i++) {
      const {top: paneTop} = await paneGeometry()
      const controlsBox = await controls.count() > 0 ? await controls.boundingBox().catch(() => null) : null
      const topBox = controlsBox ?? await historyRegion.boundingBox()
      if (topBox && topBox.y >= paneTop - 1.5) break
      await wheelStack(-180)
    }
    const view = await visiblePassages()
    const controlsBox = await controls.count() > 0 ? await controls.boundingBox().catch(() => null) : null
    if (controlsBox) {
      assert(Math.abs(controlsBox.y - view.paneTop) <= 1.5,
        `${kind}: outer session-stack must return to top before reading check: controlsTop=${controlsBox.y}, paneTop=${view.paneTop}`)
      assert(Math.abs(view.historyBox.y - (controlsBox.y + controlsBox.height)) <= 1.5,
        `${kind}: history must sit immediately below transcript controls: historyTop=${view.historyBox.y}, controlsBottom=${controlsBox.y + controlsBox.height}`)
    } else {
      assert(Math.abs(view.historyBox.y - view.paneTop) <= 1.5,
        `${kind}: outer session-stack must return to top before reading check: historyTop=${view.historyBox.y}, paneTop=${view.paneTop}`)
    }
    return view
  }
  const watchFocusLoss = (expectedLabel, expectedValue, requireNonEmptySelection = false) => page.evaluate(({label, value, requireSel}) => {
    globalThis.__runeKeyboardStopWatch?.()
    globalThis.__runeKeyboardFocusLost = 0
    globalThis.__runeKeyboardSelection = null
    const el = document.activeElement
    if (!el || el.tagName !== 'TEXTAREA') {
      globalThis.__runeKeyboardFocusLost = 1
      globalThis.__runeKeyboardStopWatch = null
      return
    }
    if (requireSel && el.selectionStart >= el.selectionEnd) {
      globalThis.__runeKeyboardFocusLost = 1
    }
    globalThis.__runeKeyboardSelection = {
      start: el.selectionStart,
      end: el.selectionEnd,
      direction: el.selectionDirection,
    }
    const onBlur = () => { globalThis.__runeKeyboardFocusLost++ }
    el.addEventListener('blur', onBlur)
    const observer = new MutationObserver(() => {
      if (el.getAttribute('aria-label') !== label || el.disabled || el.readOnly) {
        globalThis.__runeKeyboardFocusLost++
      }
    })
    observer.observe(el, {attributes: true, attributeFilter: ['aria-label', 'aria-labelledby', 'disabled', 'readonly']})
    const protoDesc = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')
    if (protoDesc?.get && protoDesc?.set) {
      Object.defineProperty(el, 'value', {
        configurable: true,
        get() { return protoDesc.get.call(this) },
        set(next) {
          if (next !== value) globalThis.__runeKeyboardFocusLost++
          return protoDesc.set.call(this, next)
        },
      })
    }
    globalThis.__runeKeyboardStopWatch = () => {
      el.removeEventListener('blur', onBlur)
      observer.disconnect()
      if (Object.prototype.hasOwnProperty.call(el, 'value')) delete el.value
    }
  }, {label: expectedLabel, value: expectedValue, requireSel: requireNonEmptySelection})
  const assertComposerFocusedWithoutDrop = async (expected, requireNonEmptySelection = false) => {
    const state = await page.evaluate(({label, value, requireSel}) => {
      globalThis.__runeKeyboardStopWatch?.()
      globalThis.__runeKeyboardStopWatch = null
      const el = document.activeElement
      const expectedSel = globalThis.__runeKeyboardSelection
      globalThis.__runeKeyboardSelection = null
      return {
        tag: el?.tagName ?? null,
        label: el?.getAttribute?.('aria-label') ?? null,
        value: el?.value ?? null,
        expectedSelection: expectedSel,
        selectionStart: el?.selectionStart ?? null,
        selectionEnd: el?.selectionEnd ?? null,
        selectionDirection: el?.selectionDirection ?? null,
        lost: globalThis.__runeKeyboardFocusLost ?? 0,
        ok: el?.tagName === 'TEXTAREA'
          && el.getAttribute('aria-label') === label
          && el.value === value
          && expectedSel !== null
          && (!requireSel || (expectedSel.start < expectedSel.end && el.selectionStart < el.selectionEnd))
          && el.selectionStart === expectedSel.start
          && el.selectionEnd === expectedSel.end
          && el.selectionDirection === expectedSel.direction,
      }
    }, {label: m['rune.prompt'], value: expected, requireSel: requireNonEmptySelection})
    assert(state.ok && state.lost === 0, `${kind}: composer focus dropped across resize: ${JSON.stringify(state)}`)
  }
  const composerGeometry = async () => {
    const {height} = page.viewportSize()
    const {top: paneTop} = await paneGeometry()
    const fieldBox = await composer.boundingBox()
    const sendBox = await send.boundingBox()
    const firstFooterTop = await composer.getByRole('button').evaluateAll(els => {
      let minTop = Infinity
      for (const el of els) {
        const r = el.getBoundingClientRect()
        if (r.width > 0 && r.height > 0 && r.top < minTop) minTop = r.top
      }
      return Number.isFinite(minTop) ? minTop : null
    })
    const caretBox = await page.evaluate(() => {
      const el = document.activeElement
      if (!el || el.tagName !== 'TEXTAREA') return null
      const r = el.getBoundingClientRect()
      return {x: r.x, y: r.y, width: r.width, height: r.height}
    })
    const modelBox = await model.boundingBox()
    // The editor fills the slot between the top border and the footer divider.
    const editorTop = fieldBox ? fieldBox.y + 2 : null
    const footerTop = firstFooterTop ?? sendBox?.y ?? null
    const editorBottom = footerTop !== null ? footerTop - 2 : null
    return {paneTop, height, fieldBox, sendBox, firstFooterTop, caretBox, modelBox, editorTop, editorBottom}
  }
  const assertComposerVisibleInViewport = async before => {
    const {width} = page.viewportSize()
    // Post-resize/scroll accessibility mirror updates defer off rAF for SCROLL_SETTLE + IDLE_TIMEOUT (#1670).
    const deadline = Date.now() + 1500
    let after = null
    let editorHeight = 0
    let visibleTop = 0
    let visibleBottom = 0
    let visibleHeight = -Infinity
    while (true) {
      after = await composerGeometry()
      const boxesReady = Boolean(after.fieldBox && after.sendBox && after.firstFooterTop !== null && after.firstFooterTop > after.fieldBox.y)
      if (boxesReady) {
        editorHeight = after.editorBottom - after.editorTop
        visibleTop = Math.max(after.paneTop, after.editorTop)
        visibleBottom = Math.min(after.height, after.editorBottom)
        visibleHeight = visibleBottom - visibleTop
        const visibleOk = editorHeight > 0 && visibleHeight >= Math.min(20, editorHeight - 1)
        const caretOk = Boolean(after.caretBox && after.caretBox.height > 0
          && after.caretBox.x >= Math.max(0, after.fieldBox.x) - 1
          && after.caretBox.x + after.caretBox.width <= Math.min(width, after.fieldBox.x + after.fieldBox.width) + 1
          && after.caretBox.y >= after.paneTop - 1
          && after.caretBox.y + after.caretBox.height <= after.height + 1
          && after.caretBox.y >= after.editorTop - 1
          && after.caretBox.y + after.caretBox.height <= after.editorBottom + 1)
        if (visibleOk && caretOk) break
      }
      if (Date.now() >= deadline) break
      await page.waitForTimeout(50)
      await paint()
    }
    assert(after.fieldBox && after.sendBox && after.firstFooterTop !== null && after.firstFooterTop > after.fieldBox.y,
      `${kind}: composer box unavailable after resize: ${JSON.stringify({before, after})}`)
    assert(editorHeight > 0 && visibleHeight >= Math.min(20, editorHeight - 1),
      `${kind}: focused composer must remain visible after resize without manual scrolling: ${JSON.stringify({before, after, visibleHeight})}`)
    assert(after.caretBox && after.caretBox.height > 0
      && after.caretBox.x >= Math.max(0, after.fieldBox.x) - 1
      && after.caretBox.x + after.caretBox.width <= Math.min(width, after.fieldBox.x + after.fieldBox.width) + 1
      && after.caretBox.y >= after.paneTop - 1
      && after.caretBox.y + after.caretBox.height <= after.height + 1
      && after.caretBox.y >= after.editorTop - 1
      && after.caretBox.y + after.caretBox.height <= after.editorBottom + 1,
      `${kind}: focused composer caret must remain inside visible editor bounds: ${JSON.stringify({before, after})}`)
  }
  const focusComposer = async () => {
    const {height} = page.viewportSize()
    let lastPaneTop = null
    for (let i = 0; i < 24; i++) {
      const geom = await composerGeometry()
      const {paneTop, fieldBox, editorTop, editorBottom} = geom
      lastPaneTop = paneTop
      assert(fieldBox && editorTop !== null && editorBottom !== null && editorBottom > editorTop)
      const y0 = Math.max(paneTop + 2, editorTop + 2)
      const y1 = Math.min(height - 2, editorBottom - 2)
      if (y1 - y0 >= 8) {
        await page.mouse.click(fieldBox.x + fieldBox.width / 2, (y0 + y1) / 2)
        const input = page.locator('textarea:focus').and(page.getByRole('textbox', {name: m['rune.prompt'], exact: true}))
        await input.waitFor({state: 'attached'})
        return input
      }
      const step = Math.max(24, Math.min(90, Math.floor((height - paneTop) / 2)))
      await wheelStack(editorBottom < paneTop + 12 ? -step : step)
    }
    assert.fail(`${kind}: composer input area could not be scrolled clear of header inside [${lastPaneTop}, ${height}]`)
  }
  const sessionId = kind === 'permission' ? 'ses_existing' : 'ses_another'
  const toggleModelPicker = async () => {
    const modelOption = mirror.getByRole('option', {name: 'Fixture', exact: true})
    const modelBox = await reveal(model)
    const refreshDone = page.waitForResponse(res => res.request().method() === 'GET'
      && new URL(res.url()).pathname === `/workspaces/${workspaceId}/instance/api/session/${sessionId}/form`
      && res.ok())
    await page.mouse.click(modelBox.center.x, modelBox.center.y)
    await modelOption.waitFor({state: 'attached'})
    await refreshDone
    await flushMirror()
    const modelBoxClose = await reveal(model)
    await page.mouse.click(modelBoxClose.center.x, modelBoxClose.center.y)
    await modelOption.waitFor({state: 'detached'})
    await flushMirror()
  }

  const focusInterruptionField = async () => {
    const focused = page.locator('textarea:focus')
    if (await focused.count() && await focused.getAttribute('aria-label') === interruptionLabel) {
      return focused
    }
    await focusComposer()
    for (let i = 0; i < 32; i++) {
      await page.keyboard.press('Shift+Tab')
      await page.waitForTimeout(20)
      if (await focused.count() && await focused.getAttribute('aria-label') === interruptionLabel) {
        return focused
      }
    }
    return field(interruptionLabel)
  }

  await primary.waitFor({state: 'attached'})
  if (kind === 'permission') assert.equal(await button('permissionApproval.actions.alwaysAllow').count(), 0, 'This permission has no save rule')
  assert.equal(await button('interruption.previous').count(), 0, 'Single pending request must hide Previous navigation')
  assert.equal(await button('interruption.next').count(), 0, 'Single pending request must hide Next navigation')

  // Enter a partial interruption reason / question answer before shrinking.
  const partialField = await focusInterruptionField()
  await partialField.fill(partialInput)
  assert.equal(await partialField.inputValue(), partialInput, `${kind}: partial interruption input must accept text`)

  // Scroll the transcript up to a non-tail passage whose lower body sits inside the short reserve.
  let beforeView = await scrollHistoryToTopOfStack()
  const pickAnchor = list => list.find(item => item.index > 0 && item.index <= 26 && item.top <= 0.5 && item.bottom >= 12)
  const nudgeDeltaForCandidate = item => {
    const height = item.bottom - item.top
    if (height < 12) return null
    const margin = Math.min(8, (height - 11.5) / 2)
    const safeMinTop = 12 - height + margin
    const safeMaxTop = 0.5 - margin
    let targetTop = item.top
    if (item.top > safeMaxTop) targetTop = safeMaxTop
    else if (item.top < safeMinTop) targetTop = safeMinTop
    else return null
    const raw = item.top - targetTop
    return Math.sign(raw) * Math.min(180, Math.max(1, Math.round(Math.abs(raw))))
  }
  const candidateNudge = items => {
    let best = null
    for (const item of items) {
      if (!(item.index > 0 && item.index <= 26)) continue
      const delta = nudgeDeltaForCandidate(item)
      if (delta === null) continue
      if (best === null || Math.abs(delta) < Math.abs(best)) best = delta
    }
    return best
  }
  const nextHistoryScrollDelta = (view, {scrolledUp, direction}) => {
    if (!scrolledUp) return -180
    const nudge = candidateNudge(view.items)
    if (nudge !== null) return nudge
    if (view.items.length > 0) {
      if (view.items.every(item => item.index > 26)) return -180
      if (view.items.every(item => item.index === 0)) return 64
    }
    const smallStep = Math.min(48, Math.max(24, Math.floor(view.historyBox.height / 2)))
    return direction * smallStep
  }
  let scrolledUp = false
  let direction = -1
  let anchor = null
  for (let i = 0; i < 24; i++) {
    if (scrolledUp && pickAnchor(beforeView.items)) {
      const settled = await settleHistoryMirror(beforeView)
      beforeView = settled.view
      const stableAnchor = settled.stable ? pickAnchor(beforeView.items) : null
      if (stableAnchor) {
        anchor = stableAnchor
        break
      }
      if (pickAnchor(beforeView.items)) continue
    }
    const deltaY = nextHistoryScrollDelta(beforeView, {scrolledUp, direction})
    const step = await wheelHistory(deltaY, beforeView.signature)
    beforeView = step.view
    scrolledUp = scrolledUp || deltaY < 0
    if (!step.changed) direction = -direction
  }
  if (!anchor && scrolledUp && pickAnchor(beforeView.items)) {
    const settled = await settleHistoryMirror(beforeView)
    beforeView = settled.view
    if (settled.stable) anchor = pickAnchor(beforeView.items)
  }
  assert(scrolledUp && anchor, `${kind}: must scroll up to an intermediate passage visible in 64px reserve, got ${JSON.stringify(beforeView.items)}`)

  // Focus composer, enter a multi-line draft, select a non-empty range, and keep focus/selection across resize.
  const text = `Brouillon ${kind} — 日本語 🦀\nLigne 2\nLigne 3`
  const composerInput = await focusComposer()
  await composerInput.fill(text)
  for (let i = 0; i < 4; i++) await page.keyboard.press('Shift+ArrowLeft')
  await flushMirror()
  const beforeResizeComposer = await composerGeometry()
  await watchFocusLoss(m['rune.prompt'], text, true)
  await resize(short)
  await assertComposerFocusedWithoutDrop(text, true)
  await assertComposerVisibleInViewport(beforeResizeComposer)

  // Verify reading passage and offset remain anchored in the shortened viewport.
  const shortList = (await scrollHistoryToTopOfStack()).items
  const shortMatched = shortList.find(item => item.text === anchor.text)
  assert(shortMatched, `${kind}: reading passage ${anchor.text} must stay anchored in short viewport, got ${JSON.stringify(shortList)}`)
  assert(Math.abs(shortMatched.top - anchor.top) <= 2, `${kind}: short reading offset drifted from ${anchor.top} to ${shortMatched.top}`)

  // Verify every interruption action and Send remain unoccluded inside [paneTop, short.height]
  // and inside their parent container bounds.
  const actions = {}
  for (const key of actionKeys) {
    const box = await reveal(dockButton(key))
    const historyBox = await historyRegion.boundingBox()
    const compBox = await composer.boundingBox()
    assert(historyBox && compBox, `${kind}: missing history/composer bounds for ${key}`)
    const agentTop = Math.max(box.paneTop, historyBox.y + historyBox.height)
    const agentBottom = Math.min(short.height, compBox.y)
    actions[key] = box.center
    assert(box.fits && box.center.y >= box.paneTop && box.center.y < short.height
      && box.rect[1] >= agentTop - 1 && box.rect[1] + box.rect[3] <= agentBottom + 1,
      `${kind}: ${key} must stay unoccluded inside agent-panel [${agentTop}, ${agentBottom}] in ${JSON.stringify(short)}, got ${JSON.stringify(box)}`)
  }
  const sendBox = await reveal(send)
  const compBox = await composer.boundingBox()
  assert(compBox, `${kind}: missing composer bounds for Send`)
  const sendPoint = sendBox.center
  assert(sendBox.fits && sendPoint.y >= sendBox.paneTop && sendPoint.y < short.height
    && sendBox.rect[1] >= Math.max(sendBox.paneTop, compBox.y) - 1
    && sendBox.rect[1] + sendBox.rect[3] <= Math.min(short.height, compBox.y + compBox.height) + 1,
    `${kind}: Send must stay unoccluded inside composer [${compBox.y}, ${compBox.y + compBox.height}] in ${JSON.stringify(short)}, got ${JSON.stringify(sendBox)}`)

  // Verify real Rune scene pointer hit-testing inside short viewport (model picker toggle + composer click).
  await toggleModelPicker()

  // Refocus composer by real pointer click in short viewport, select a non-empty range, then restore without focus drop.
  await focusComposer()
  await page.keyboard.press('End')
  for (let i = 0; i < 4; i++) await page.keyboard.press('Shift+ArrowLeft')
  await flushMirror()
  const beforeRestoreComposer = await composerGeometry()
  await watchFocusLoss(m['rune.prompt'], text, true)
  await resize(original)
  await assertComposerFocusedWithoutDrop(text, true)
  await assertComposerVisibleInViewport(beforeRestoreComposer)

  // Verify the same non-tail passage and its offset remain anchored at the top of the stack.
  const afterList = (await scrollHistoryToTopOfStack()).items
  const matched = afterList.find(item => item.text === anchor.text)
  assert(matched, `${kind}: reading passage ${anchor.text} must stay anchored after keyboard close, got ${JSON.stringify(afterList)}`)
  assert(Math.abs(matched.top - anchor.top) <= 2, `${kind}: reading offset drifted from ${anchor.top} to ${matched.top}`)

  // Verify partial interruption input survived both resizes, then clear it.
  const restoredPartial = await focusInterruptionField()
  assert.equal(await restoredPartial.inputValue(), partialInput, `${kind}: partial interruption input must survive resize`)
  await restoredPartial.fill('')

  // Shrink once more and actually click the terminal interruption action (reject / cancel) in the Rune scene.
  await resize(short)
  const actionBox = await reveal(primary)
  const expectedPath = kind === 'permission'
    ? `/workspaces/${workspaceId}/instance/api/session/ses_existing/permission/permission-keyboard/reply`
    : `/workspaces/${workspaceId}/instance/api/session/ses_another/form/form-keyboard`
  const replyMatcher = res => res.request().method() === (kind === 'permission' ? 'POST' : 'DELETE')
    && new URL(res.url()).pathname === expectedPath
    && res.status() === 200
  const [replyResponse] = await Promise.all([
    page.waitForResponse(replyMatcher),
    page.mouse.click(actionBox.center.x, actionBox.center.y),
  ])
  assert.equal(replyResponse.status(), 200)
  for (const key of actionKeys) await dockButton(key).waitFor({state: 'detached'})
  const dockCopy = kind === 'permission' ? 'Approve synthetic edit' : 'Synthetic keyboard question'
  await mirror.getByText(dockCopy, {exact: false}).waitFor({state: 'detached'})
  // Prove the model button is genuinely interactive in the Rune scene after dock dismissal (DOM mirror omits disabled state).
  await toggleModelPicker()
  await resize(original)

  return {kind, original, short, anchor, shortMatched, matched, actions, sendPoint, draftAndFocusPreserved: true, partialInputPreserved: true, sceneActionActivated: true}
}
