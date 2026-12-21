import assert from 'node:assert/strict'
import {isExpectedWaitError, now, withBudget} from '../web-budget.mjs'
import {activateControl} from '../web-chromium.mjs'

export function createConnectedControls({page, messages, width, height, touch, mobile, tap, onPress}) {
  const present = () =>
    page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))

  const waitStableBox = async (
    locator,
    label,
    {settleMs = mobile ? 180 : 0, timeoutMs = 15000, bounds = {x: 0, y: 0, width, height}} = {},
  ) => {
    const deadline = now() + timeoutMs
    await withBudget(deadline, `${label} waitFor`, ms => locator.waitFor({state: 'attached', timeout: Math.max(1, ms)}))
    const scrollDeadline = Math.min(deadline, now() + 1000)
    if (scrollDeadline > now()) {
      await withBudget(scrollDeadline, `${label} scrollIntoView`, ms =>
        locator.scrollIntoViewIfNeeded({timeout: Math.max(1, ms)}),
      ).catch(err => {
        if (!isExpectedWaitError(err)) throw err
      })
    }
    let prev = null
    let stableSince = 0
    while (true) {
      const remaining = deadline - now()
      const stepDeadline = Math.min(deadline, now() + 250)
      const box =
        remaining > 0
          ? await withBudget(stepDeadline, `${label} boundingBox`, ms =>
              locator.boundingBox({timeout: Math.max(1, ms)}),
            ).catch(err => {
              if (isExpectedWaitError(err)) return null
              throw err
            })
          : null
      const usable =
        box &&
        box.width > 0 &&
        box.height > 0 &&
        box.x >= bounds.x - 1 &&
        box.y >= bounds.y - 1 &&
        box.x + box.width <= bounds.x + bounds.width + 1 &&
        box.y + box.height <= bounds.y + bounds.height + 1
      if (usable) {
        const same =
          prev &&
          Math.abs(box.x - prev.x) < 0.5 &&
          Math.abs(box.y - prev.y) < 0.5 &&
          Math.abs(box.width - prev.width) < 0.5 &&
          Math.abs(box.height - prev.height) < 0.5
        if (same || settleMs === 0) {
          if ((settleMs === 0 || now() - stableSince >= settleMs) && now() < deadline) return box
        } else {
          prev = box
          stableSince = now()
        }
      } else {
        prev = null
        stableSince = 0
      }
      assert(now() < deadline, `Connected control outside viewport or unstable: ${label} (${JSON.stringify(box)})`)
      await page.waitForTimeout(Math.min(30, Math.max(1, deadline - now())))
    }
  }

  const dispatchPress = async (locator, label, role, box) => {
    const x = box.x + box.width / 2
    const y = box.y + box.height / 2
    if (mobile) {
      await tap(x, y, {label, role, rect: box})
    } else {
      onPress({label, role, rect: box, x, y, requestedAt: Date.now()})
      await activateControl(page, locator, {touch: false, rect: box})
    }
  }

  const mirror = page.locator('[data-rune-a11y]')

  const press = async (label, role = 'button', button = mirror.getByRole(role, {name: label, exact: true, disabled: false})) => {
    const box = await waitStableBox(button, label)
    await dispatchPress(button, label, role, box)
  }

  const left = messages['window.menu.leftPanel']
  const sessions = mirror.getByRole('region', {name: left, exact: true})

  const waitDrawerSync = async expected => {
    const deadline = now() + 4000
    while (true) {
      const remaining = deadline - now()
      let state = null
      if (remaining > 0) {
        const stepDeadline = Math.min(deadline, now() + 250)
        state = await withBudget(stepDeadline, 'drawer sync', () =>
          page.evaluate(name => {
            const root = document.querySelector('[data-rune-a11y]')
            if (!root) return null
            const matchName = el => (el.getAttribute('aria-label') ?? el.textContent ?? '').trim() === name
            const toggles = [...root.querySelectorAll('button,[role="button"]')].filter(matchName)
            if (toggles.length > 1) throw new Error(`Ambiguous drawer toggle (${toggles.length}): ${name}`)
            if (toggles.length === 0) return null
            const raw = toggles[0].getAttribute('aria-expanded')
            const regions = [...root.querySelectorAll('[role="region"],section[aria-label],aside[aria-label]')].filter(matchName)
            if (regions.length > 1) throw new Error(`Ambiguous drawer region (${regions.length}): ${name}`)
            const region = regions[0] ?? null
            const rect = region ? region.getBoundingClientRect() : null
            const style = region ? getComputedStyle(region) : null
            const visible = !!(region && rect.width > 0 && rect.height > 0 && style.display !== 'none' && style.visibility !== 'hidden')
            return {raw, visible}
          }, left),
        ).catch(err => {
          if (isExpectedWaitError(err)) return null
          throw err
        })
      }
      const expanded = state?.raw === 'true' ? true : state?.raw === 'false' ? false : null
      if (expanded !== null && typeof state?.visible === 'boolean' && now() < deadline) {
        if (expected === undefined ? expanded === state.visible : expanded === expected && state.visible === expected) {
          return expanded
        }
      }
      assert(now() < deadline, `Left drawer mirror state did not settle (expected=${expected}, state=${JSON.stringify(state)})`)
      await page.waitForTimeout(Math.min(30, Math.max(1, deadline - now())))
    }
  }

  const openSessions = async () => {
    const toggle = mirror.getByRole('button', {name: left, exact: true})
    await toggle.waitFor()
    const expanded = await waitDrawerSync()
    if (!expanded) {
      await press(left)
      await waitDrawerSync(true)
    }
    await sessions.waitFor()
  }

  const row = name => sessions.getByRole('treeitem', {name, exact: true})

  const select = async (name, id) => {
    await openSessions()
    try {
      const target = row(name)
      const box = await waitStableBox(target, name, {settleMs: 180})
      const window = page.waitForResponse(
        res => res.url().endsWith('/session-history/window') && res.ok() && res.request().postDataJSON()?.sessionID === id,
      )
      void window.catch(() => {})
      await dispatchPress(target, name, 'treeitem', box)
      assert.equal((await (await window).json()).status, 'window')
      if (!touch && (await waitDrawerSync())) {
        await press(left)
        await waitDrawerSync(false)
      }
      await mirror.getByRole('heading', {name, exact: true}).waitFor()
    } catch (error) {
      throw new Error(`Selecting ${name}: ${error.message}`, {cause: error})
    }
  }

  const reading = async () =>
    await page.waitForFunction(
      () =>
        document.querySelector('[data-rune-a11y]')?.textContent.includes('Existing project history') &&
        document.querySelector('[data-rune-a11y]')?.textContent.includes('Existing answer'),
      undefined,
      {timeout: 30000},
    )

  return {
    present,
    waitStableBox,
    dispatchPress,
    press,
    sessions,
    waitDrawerSync,
    openSessions,
    row,
    select,
    reading,
  }
}
