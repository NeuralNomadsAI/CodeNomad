import assert from 'node:assert/strict'
import {command} from './web-live.mjs'

const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/aN0AAAAASUVORK5CYII='
export const menuPrompt = 'Mobile menu queued prompt'

export async function mobileMoreActions(page, messages, press, project) {
  const mirror = page.locator('[data-rune-a11y]')
  const name = messages['messageItem.actions.more']
  const composer = mirror.getByRole('group', {name:messages['rune.prompt'],exact:true})
  const trigger = composer.getByRole('button', {name,exact:true})
  const menu = mirror.getByRole('menu', {name,exact:true})
  const menuItem = (label, options = {}) => menu.getByRole('menuitem', {
    name: label,
    ...(typeof label === 'string' ? {exact: true} : {}),
    ...options,
  })
  const editor = page.locator('textarea:focus')
  const draft = 'Brouillon mobile'
  const focus = async () => {
    const field = await composer.boundingBox()
    assert(field)
    await page.touchscreen.tap(field.x+field.width/2,field.y+20)
    await editor.waitFor({state:'attached'})
  }
  await focus()
  await editor.fill(draft)
  const value = text => page.waitForFunction(text => document.activeElement?.value === text,text)
  await value(draft)
  const toggle = async () => {
    const box = await trigger.boundingBox()
    assert(box)
    await page.touchscreen.tap(box.x+box.width/2,box.y+box.height/2)
    await menu.waitFor({state:'attached'})
  }
  await toggle()
  const queueName = messages['promptInput.send.queueAriaLabel']
  const disabledQueue = menuItem(queueName,{disabled:true})
  await disabledQueue.waitFor({state:'attached'})
  const a11y = {menu:await menu.count(),disabledRow:await disabledQueue.count()}
  assert.deepEqual(a11y,{menu:1,disabledRow:1},'Composer overflow menu must expose the disabled queue menuitem')
  const focusState = async (text, caret) => {
    await menu.waitFor({state:'detached'})
    await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))))
    return page.evaluate(({text,caret})=>{
      const field=[...document.querySelectorAll('textarea')].find(el=>el.value===text)
      return {focused:field!==undefined&&field===document.activeElement,
        caret:field!==undefined&&field.selectionStart===caret&&field.selectionEnd===caret}
    },{text,caret})
  }
  const pressItem = label => press(label,'menuitem',menuItem(label,{disabled:false}))
  await pressItem(messages['promptInput.history.previousAriaLabel'])
  const recallFocus=await focusState(menuPrompt,menuPrompt.length)
  await toggle()
  await pressItem(messages['promptInput.clear.title'])
  const clearFocus=await focusState('',0)
  assert.deepEqual(recallFocus,{focused:true,caret:true},'Recall must focus the real textarea and place its caret at the end')
  assert.deepEqual(clearFocus,{focused:true,caret:true},'Clear must focus the real textarea without a second touch')
  await value('')
  await page.keyboard.press('Control+z')
  await value(menuPrompt)
  await toggle()
  const chooser = page.waitForEvent('filechooser',{timeout:15000})
  void chooser.catch(()=>{})
  const attach = messages['promptInput.attachFiles.title'].replace(/[.…]+$/u,'')
  await pressItem(new RegExp(`^${RegExp.escape(attach)}[.…]*$`,'u'))
  const file = {name:'mobile-menu.txt',mimeType:'text/plain',buffer:Buffer.from('menu file')}
  await (await chooser).setFiles(file)
  await menu.waitFor({state:'detached'})
  const detail = messages['promptInput.attachFiles.deviceDetail']
    .replace('{name}',file.name).replace('{bytes}',String(file.buffer.length))
  await composer.getByText(detail,{exact:true}).waitFor({state:'attached'})
  await command('menu-live')
  await mirror.getByText('Mobile menu live reply',{exact:true}).waitFor({state:'attached'})
  await toggle()
  const sent=page.waitForResponse(res=>{
    const url=new URL(res.url())
    return res.ok()&&res.request().method()==='POST'&&url.pathname.endsWith('/session/ses_existing/prompt')&&
      url.searchParams.size===1&&url.searchParams.get('directory')===project&&res.request().postDataJSON()?.delivery==='queue'
  })
  void sent.catch(()=>{})
  await pressItem(queueName)
  await sent
  return {a11y,recallFocus,clearFocus,clearUndo:true,devicePicker:true,activeQueue:true}
}

export async function longPaste(page, messages) {
  const mirror = page.locator('[data-rune-a11y]')
  const promptLabel = messages['rune.prompt']
  const composer = mirror.getByRole('group', {name: promptLabel, exact: true})
  const conversation = mirror.getByRole('region', {
    name: messages['settings.voice.conversation.title'],
    exact: true,
  })
  const more = composer.getByRole('button', {name: messages['messageItem.actions.more'], exact: true})
  const menu = mirror.getByRole('menu', {name: messages['messageItem.actions.more'], exact: true})
  const sendButton = composer.getByRole('button', {name: messages['promptInput.overlay.send'], exact: true})
  const sendEnabled = composer.getByRole('button', {
    name: messages['promptInput.overlay.send'],
    exact: true,
    disabled: false,
  })
  const field = page.locator('textarea:focus').and(page.getByRole('textbox', {name: promptLabel, exact: true}))
  const touch = await page.evaluate(() => matchMedia('(pointer:coarse)').matches)
  const pointer = (x, y) => (touch ? page.touchscreen.tap(x, y) : page.mouse.click(x, y))
  const text = `Fixture web @./literal [pasted #8] 🦀 ${'contenu '.repeat(24)}fin`
  const initial = 'avant retirer après'
  const token = 'avant [pasted #9] après'
  const imageCaret = 6
  const draftWithImage = `${token.slice(0, imageCaret)}[Image #1]${token.slice(imageCaret)}`
  const expanded = `avant [Image #1]${text} après`
  const imageBytes = Buffer.from(png, 'base64').length
  const imageDetail = messages['promptInput.attachFiles.deviceDetail']
    .replace('{name}', 'clipboard.png')
    .replace('{bytes}', String(imageBytes))
  const chip = composer.getByText(`${messages['messagePart.pastedText.summary']} #9`, {exact: true})
  const imageChip = composer.getByText(`${imageDetail} ([Image #1])`, {exact: true})
  const anyImageMention = composer.getByText('clipboard.png')
  const refused = composer.getByRole('alert').filter({
    hasText: new RegExp(`^\\s*${RegExp.escape(messages['promptInput.send.errorTitle'])}\\s*$`, 'u'),
  })
  const sent = conversation.getByText(expanded, {exact: true})
  const sentImage = conversation.getByText('clipboard.png', {exact: true})
  const present = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))
  const expectFocusedDraft = value => page.waitForFunction(
    ({label, text}) => {
      const el = document.activeElement
      return el?.tagName === 'TEXTAREA' && el.getAttribute('aria-label') === label && el.value === text
    },
    {label: promptLabel, text: value},
  )
  const expectComposerText = expected => page.waitForFunction(
    ({label, expected}) => {
      const proxy = [...document.querySelectorAll('textarea')]
        .find(el => !el.inert && !el.closest('[data-rune-a11y]') && el.getAttribute('aria-label') === label)
      const mirrored = [...document.querySelectorAll('[data-rune-a11y] [role="textbox"], [data-rune-a11y] textarea')]
        .find(el => el.getAttribute('aria-label') === label)
      if (!proxy && !mirrored) return false
      if (proxy && proxy.value !== expected) return false
      if (mirrored && (mirrored.value ?? mirrored.textContent) !== expected) return false
      return true
    },
    {label: promptLabel, expected},
  )
  const focusComposer = async () => {
    if (await field.count()) return
    await present()
    const group = await composer.boundingBox()
    const action = await sendButton.boundingBox()
    assert(group && action && action.y > group.y, 'Composer field must have a visible area above its actions')
    await pointer(group.x + group.width / 2, (group.y + action.y) / 2)
    await field.waitFor({state: 'attached'})
  }
  const dispatchPaste = payload => field.evaluate((el, {text, png, files = []}) => {
    const clipboardData = new DataTransfer()
    if (text !== undefined) clipboardData.setData('text/plain', text)
    if (png !== undefined) {
      clipboardData.items.add(new File([Uint8Array.from(atob(png), c => c.charCodeAt(0))], 'capture.png', {type: 'image/png'}))
    }
    for (const [name, type, content] of files) clipboardData.items.add(new File([content], name, {type}))
    return !el.dispatchEvent(new ClipboardEvent('paste', {clipboardData, bubbles: true, cancelable: true}))
  }, payload)
  // A browser drop: hovered first, as Rune resolves the target from the pointer.
  const dispatchDrop = async files => {
    await present()
    const box = await composer.getByRole('textbox', {name: promptLabel, exact: true}).boundingBox()
    assert(box, 'Composer field must expose its drawn bounds')
    await page.locator('canvas').first().evaluate((canvas, {files, x, y}) => {
      const dataTransfer = new DataTransfer()
      for (const [name, type, content] of files) dataTransfer.items.add(new File([content], name, {type}))
      for (const kind of ['dragenter', 'dragover', 'drop']) {
        canvas.dispatchEvent(new DragEvent(kind, {dataTransfer, clientX: x, clientY: y, bubbles: true, cancelable: true}))
      }
    }, {files, x: box.x + box.width / 2, y: box.y + box.height / 2})
  }
  const deviceChip = (name, content) => composer.getByText(messages['promptInput.attachFiles.deviceDetail']
    .replace('{name}', name).replace('{bytes}', String(Buffer.byteLength(content))), {exact: true})
  const click = async locator => {
    await locator.waitFor({state: 'attached'})
    await present()
    const box = await locator.boundingBox()
    assert(box, 'Interactive target must expose its drawn bounds')
    await pointer(box.x + box.width / 2, box.y + box.height / 2)
  }
  const press = async name => {
    await click(more)
    await menu.waitFor({state: 'attached'})
    const item = menu.getByRole('menuitem', {
      name: messages[`promptInput.history.${name}AriaLabel`],
      exact: true,
      disabled: false,
    })
    await click(item)
    await menu.waitFor({state: 'detached'})
  }

  // Mixed rich text + preview bitmap replaces the selection with the pasted-text token and ignores the bitmap.
  await field.fill(initial)
  await expectFocusedDraft(initial)
  await field.evaluate(el => el.setSelectionRange(6, 13))
  await present()
  assert(await dispatchPaste({text, png}), 'Rune must handle a mixed text and image browser paste event')
  await expectFocusedDraft(token)
  await chip.waitFor({state: 'attached'})
  await present()
  assert.equal(await anyImageMention.count(), 0, 'Mixed text and image paste must ignore the preview bitmap')
  assert.equal(await composer.getByRole('alert').count(), 0, 'Mixed text and image paste must not raise a device notice')

  // Undo and redo restore the original text and re-apply the pasted-text token without attaching the bitmap.
  const mac = process.platform === 'darwin'
  await page.keyboard.press(mac ? 'Meta+z' : 'Control+z')
  await expectFocusedDraft(initial)
  await chip.waitFor({state: 'detached'})
  await page.keyboard.press(mac ? 'Meta+Shift+z' : 'Control+Shift+z')
  await expectFocusedDraft(token)
  await chip.waitFor({state: 'attached'})
  assert.equal(await anyImageMention.count(), 0, 'Redo must not attach an ignored bitmap')

  // A separate PNG-only paste at a known caret in the same draft attaches one clipboard.png with [Image #1].
  await field.evaluate((el, caret) => el.setSelectionRange(caret, caret), imageCaret)
  await present()
  assert.deepEqual(
    await field.evaluate(el => [el.selectionStart, el.selectionEnd]),
    [imageCaret, imageCaret],
    'Caret must stay at the known offset before pasting the PNG',
  )
  assert(await dispatchPaste({png}), 'Rune must handle a PNG-only browser paste event')
  await expectFocusedDraft(draftWithImage)
  await imageChip.waitFor({state: 'attached'})
  await chip.waitFor({state: 'attached'})
  assert.equal(await anyImageMention.count(), 1, 'PNG-only paste must attach a single clipboard.png chip')
  assert.equal(await composer.getByRole('alert').count(), 0, 'PNG-only paste must not raise a device notice')

  // Optimistic send expands the pasted token and attaches clipboard.png; entering a new draft precedes refusal.
  await page.keyboard.press('Enter')
  await sent.waitFor({state: 'attached'})
  await sentImage.waitFor({state: 'attached'})
  await chip.waitFor({state: 'detached'})
  await imageChip.waitFor({state: 'detached'})
  await expectComposerText('')
  await focusComposer()
  await field.fill('nouveau brouillon')
  await expectFocusedDraft('nouveau brouillon')
  assert.equal(await refused.count(), 0, 'The new draft must be entered before the first receipt')
  await refused.waitFor({state: 'attached'})
  await sent.waitFor({state: 'detached'})
  await sentImage.waitFor({state: 'detached'})
  await expectComposerText('nouveau brouillon')

  // Recall via the real history menu restores the pasted token and PNG chip, and Next restores the new draft.
  await press('previous')
  await expectComposerText(draftWithImage)
  await chip.waitFor({state: 'attached'})
  await imageChip.waitFor({state: 'attached'})
  assert.equal(await anyImageMention.count(), 1, 'Recalled draft must retain a single clipboard.png chip')
  await press('next')
  await expectComposerText('nouveau brouillon')
  await chip.waitFor({state: 'detached'})
  await imageChip.waitFor({state: 'detached'})
  await press('previous')
  await expectComposerText(draftWithImage)
  await chip.waitFor({state: 'attached'})
  await imageChip.waitFor({state: 'attached'})
  assert.equal(await sent.count(), 0, 'Browsing history must not send a prompt')
  assert.equal(await sentImage.count(), 0, 'Browsing history must not send an attachment')

  // Resending expands tokens once, delivers clipboard.png, clears the error, and restores the new draft.
  await click(sendEnabled)
  await sent.waitFor({state: 'attached'})
  await sentImage.waitFor({state: 'attached'})
  assert.equal(await sent.count(), 1, 'Resent prompt must appear once with expanded tokens')
  assert.equal(await sentImage.count(), 1, 'Resent prompt must carry a single clipboard.png attachment')
  await chip.waitFor({state: 'detached'})
  await imageChip.waitFor({state: 'detached'})
  await refused.waitFor({state: 'detached'})
  await expectComposerText('nouveau brouillon')
  await focusComposer()
  await expectFocusedDraft('nouveau brouillon')

  // Pasted and dropped files become chips; the draft text stays, nothing is inserted or sent.
  const pasted = ['colle.pdf', 'application/pdf', '%PDF-1.4 fixture']
  assert(await dispatchPaste({files: [pasted]}), 'Rune must handle a file-only browser paste event')
  await deviceChip(pasted[0], pasted[2]).waitFor({state: 'attached'})
  const dropped = ['depose.txt', 'text/plain', 'contenu depose']
  // Without a focused field Rune has no paste to fall back to: only the composer's target attaches.
  await page.keyboard.press('Tab')
  await page.waitForFunction(() => document.activeElement?.tagName !== 'TEXTAREA')
  await dispatchDrop([dropped])
  await deviceChip(dropped[0], dropped[2]).waitFor({state: 'attached'})
  await present()
  await expectComposerText('nouveau brouillon')
  assert.equal(await deviceChip(dropped[0], dropped[2]).count(), 1, 'A drop must attach its file once')
  assert.equal(await composer.getByRole('alert').count(), 0, 'File transfers must not raise a device notice')
  return {
    browserFiles: true,
    insertedAtSelection: true,
    ignoredMixedBitmap: true,
    undo: true,
    imageMarkerAtCaret: true,
    retainedPng: true,
    recalledAfterRefusal: true,
    nextDraftIntact: true,
    expandedExactlyOnce: true,
  }
}
