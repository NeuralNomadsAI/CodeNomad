import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {directory,fixtureEnvSecret,project,releasePage} from './context.mjs'

export async function checkConfigFiles(page, ui, ctx) {
  const {controls,click,pick,section,visible,mirrorTextbox,focusField,fillField} = ui
  const chooseOtherFile = () => pick('File','OpenCode Global Config — ~/.config/opencode/opencode.json')
  await click('Settings')
  await section('Config Files')
  const draft = '{ "my draft": true }\n'
  await fillField('Config Files',draft)
  ctx.configVersion = 'c'.repeat(64)
  ctx.configContent = '{\r\n  "external": true\r\n}\r\n'
  await controls.getByRole('button',{name:'Save',exact:true}).press('Enter')
  await visible('The file changed on disk. Your draft was kept.')
  const editor = await focusField('Config Files')
  await page.keyboard.press('Control+a')
  assert.equal(await editor.evaluate(el=>el.value.slice(el.selectionStart,el.selectionEnd)),draft)
  assert.equal(ctx.configWrites,0)
  assert.equal(ctx.configContent,'{\r\n  "external": true\r\n}\r\n')
  await controls.getByRole('button',{name:'Reload',exact:true}).press('Enter')
  await visible('Discard unsaved changes before continuing?')
  await controls.getByRole('button',{name:'Discard changes',exact:true}).press('Enter')

  await fillField('Config Files','{\n  // edited\n  "key": invalid\n}\n')
  await visible('Unsaved changes')
  await visible('Syntax error on line 3')
  await chooseOtherFile()
  await visible('Discard unsaved changes before continuing?')
  await controls.getByRole('button',{name:'Keep editing',exact:true}).press('Enter')
  await visible('Unsaved changes')
  const beforeReads = ctx.configReads
  await controls.getByRole('button',{name:'Save',exact:true}).press('Enter')
  await visible('Config file saved.')
  assert.equal(ctx.configWrites,1)
  assert.equal(ctx.configReads,beforeReads+1,'A lost save receipt must be confirmed by one GET')
  assert.equal(ctx.configContent,'{\r\n  // edited\r\n  "key": invalid\r\n}\r\n')
  await section('Advanced')
  const whitespace = controls.getByRole('checkbox',{name:'Hide whitespace-only changes',exact:true})
  assert.equal(await whitespace.getAttribute('aria-checked'),'true')
  await whitespace.press('Enter')
  await controls.getByRole('checkbox',{name:'Hide whitespace-only changes',checked:false,exact:true}).waitFor({state:'attached'})
  assert.deepEqual(ctx.writes,[{settings:{hideDiffWhitespaceChanges:false}}])
  assert.equal(await controls.getByRole('button',{name:'Focus existing window on second launch',exact:true}).count(),0)
  assert.deepEqual(await controls.getByRole('checkbox').evaluateAll(els => els.map(el => el.getAttribute('aria-label') || el.textContent)),[
    'Auto-cleanup blank sessions',
    'Keep subagent idle markers',
    'Provider credit balance',
    'Hide whitespace-only changes','Respect .gitignore files',
    'Hold long assistant replies',
  ])
  for (const setting of await controls.getByRole('checkbox').all()) {
    assert.equal(await setting.getAttribute('aria-disabled'),null)
  }
  const info = controls.getByRole('button',{name:'Hold long assistant replies',exact:true})
  assert.equal(await info.getAttribute('aria-description'),'Stop following automatically when a streaming reply grows beyond the viewport.')
  await info.press('Enter')
  assert.deepEqual(ctx.writes,[{settings:{hideDiffWhitespaceChanges:false}}])
  await controls.getByRole('button',{name:'Environment Variables (0 variables)',exact:true}).press('Enter')
  await controls.getByRole('button',{name:'Show value',exact:true,disabled:false}).press('Enter')
  await fillField('Variable name','CN_FIXTURE')
  // Move directly from the name to the value on Rune's input bridge.
  await page.keyboard.press('Tab')
  // Blurring Variable name restores its unfocused mirror in [data-rune-a11y].
  await mirrorTextbox('Variable name').waitFor({state:'attached',timeout:15000})
  // Rune uses one private password input for secure editors, also when revealed.
  await page.locator('input[type=password]:focus').waitFor({state:'attached'})
  const valueMirror = mirrorTextbox('Variable value')
  await valueMirror.waitFor({state:'detached',timeout:15000})
  await page.keyboard.insertText(fixtureEnvSecret)
  await page.keyboard.press('Tab')
  await valueMirror.waitFor({state:'attached',timeout:15000})
  assert.equal(await valueMirror.evaluate((el, secret) => el.textContent?.includes(secret) || [...el.attributes].some(attr => attr.value.includes(secret)), fixtureEnvSecret),false,'Blurred password mirror must not expose secret value')
  assert(!(await controls.innerText()).includes(fixtureEnvSecret),'Mirror must never expose secret value')
  await controls.getByRole('button',{name:'Add variable',exact:true}).press('Enter')
  await controls.getByRole('button',{name:'CN_FIXTURE',exact:true}).waitFor({state:'attached'})
  assert.deepEqual(ctx.secureEnvVars,['CN_FIXTURE'])
  assert.deepEqual(ctx.writes,[{settings:{hideDiffWhitespaceChanges:false}}])
  console.log(JSON.stringify({fixture:'config-files',configWrites:ctx.configWrites,hideWhitespace:ctx.hideWhitespace,environmentStored:true}))
}

export async function checkInfo(page, ui, ctx) {
  const {click,pick,section,visible} = ui
  await click('Settings')
  await section('Info')
  await visible('9.0.1')
  await visible('9.0.2')
  await visible('Web browser')
  await visible('Firewall, router or certificate settings may prevent connections.')
  assert.equal(await page.getByText('https://192.0.2.10:3457',{exact:true}).count(),2)
  assert.equal(await page.getByText('https://192.0.2.11:3457',{exact:true}).count(),0)
  await visible('Specific network interface')
  const downloadRelease = page.getByRole('button',{name:'Download update',exact:true})
  assert.equal(await downloadRelease.count(),0)
  const feed = page.getByRole('combobox',{name:'Update feed',exact:true})
  await feed.filter({hasText:/^Stable releases$/}).waitFor({state:'attached'})
  const before = ctx.infoReads
  const preview = feed.filter({hasText:/^Previews and stable releases$/})
  await pick('Update feed','Previews and stable releases')
  await preview.waitFor({state:'attached'})
  await visible('9.1.0-dev')
  assert.deepEqual(ctx.feedWrites,[{updateFeed:'preview'}])
  assert.equal(ctx.infoReads,before+1)
  await downloadRelease.press('Enter')
  await page.waitForFunction(url=>window.openedInfoLinks.includes(url),releasePage)
  ctx.failFeed = true
  const reread = page.waitForResponse(response=>new URL(response.url()).pathname==='/api/meta')
  await pick('Update feed','Stable releases')
  await reread
  const alert = page.locator('[aria-atomic="true"][aria-live="assertive"]')
  await alert.filter({hasText:'Could not save the update feed.'}).waitFor({state:'attached'})
  assert.deepEqual(ctx.feedWrites,[{updateFeed:'preview'},{updateFeed:'stable'}])
  assert.equal(ctx.infoReads,before+2)
  await preview.waitFor({state:'attached'})
  const copy = page.getByRole('button',{name:'Copy to clipboard',exact:true})
  await copy.press('Enter')
  await alert.filter({hasText:'Could not copy diagnostics.'}).waitFor({state:'attached'})
  assert.equal(await page.evaluate(()=>window.diagnosticClipboard),null)
  await page.evaluate(()=>{window.rejectDiagnosticClipboard=false})
  await copy.press('Enter')
  await page.locator('[aria-atomic="true"][aria-live="polite"]').filter({hasText:'Diagnostics copied.'}).waitFor({state:'attached'})
  const report = await page.evaluate(()=>window.diagnosticClipboard)
  assert(report.includes(directory) && report.includes('2.3.2') && report.includes('2.3.1'))
  assert(!report.includes('192.0.2.11'))
  const file = page.waitForEvent('download')
  await page.getByRole('button',{name:'Download .txt',exact:true}).press('Enter')
  const exported = await file
  assert.match(exported.suggestedFilename(),/^codenomad-diagnostics.*\.txt$/)
  const exportedText = await readFile(await exported.path(),'utf8')
  assert(exportedText.includes(directory) && !exportedText.includes('192.0.2.11'))
  await page.getByRole('button',{name:'Report a bug',exact:true}).press('Enter')
  await page.waitForFunction(()=>window.openedInfoLinks.some(url=>url.includes('/issues/new?')))
  const bug = new URL(await page.evaluate(()=>window.openedInfoLinks.find(url=>url.includes('/issues/new?'))))
  assert.equal(bug.searchParams.get('template'),'bug_report.yml')
  assert.equal(bug.searchParams.get('codenomad-version'),'9.0.1 (UI 9.0.2)')
  assert.equal(bug.searchParams.get('opencode-version'),'2.3.2 (running daemon 2.3.1)')
  assert.equal(bug.searchParams.get('os-version'),'Windows 11 x64')
  const context = bug.searchParams.get('extra')
  assert(context.includes('Web browser (desktop, remote window)') && context.includes('Server OS: Windows x64'))
  assert(context.includes(`- Browser: ${await page.evaluate(()=>navigator.userAgent)}`))
  assert(!decodeURIComponent(bug.href).includes(directory) && !bug.href.includes('192.0.2.10'))
  ctx.invalidOffer = true
  await page.getByRole('button',{name:'Refresh',exact:true}).press('Enter')
  await visible('9.2.0-dev')
  assert.equal(await downloadRelease.count(),0)
  console.log(JSON.stringify({fixture:'info-preferences',feedWrites:ctx.feedWrites,confirmedRead:true,release:true,diagnostics:true}))
}

export async function checkShortcuts(page, ui, ctx) {
  const {click,afterPaint,section,mirrorTextbox} = ui
  await page.evaluate(() => {
    window.shortcutAnnouncements = []
    new MutationObserver(records => {
      for (const record of records) {
        if (record.target.getAttribute?.('aria-live') !== 'polite') continue
        for (const node of record.addedNodes) {
          const spoken = node.textContent.replaceAll('\u200b','')
          if (spoken) window.shortcutAnnouncements.push(spoken)
        }
      }
    }).observe(document.body,{childList:true,subtree:true})
  })
  await click('Settings')
  await section('Keyboard shortcuts')
  const save = page.getByRole('group',{name:'Save file',exact:true})
  const editName = 'Shortcut for Save file'
  const edit = save.getByRole('button',{name:editName,exact:true})
  const idle = save.getByRole('button',{name:editName,exact:true,pressed:false})
  const capture = save.getByRole('button',{name:editName,exact:true,pressed:true})
  await idle.waitFor({state:'attached'})
  assert.equal(await edit.textContent(),'Edit')
  assert.equal(await edit.getAttribute('aria-invalid'),null)
  assert.match(await save.getAttribute('aria-description'),/is also assigned to: New tab/)
  const inactive = page.getByRole('group',{name:'Browse for a folder',exact:true})
  assert.equal(await inactive.getAttribute('aria-description'),'This action has no configurable shortcut in Rune yet.')
  assert.equal(await inactive.getByRole('button',{name:'Shortcut for Browse for a folder',exact:true}).count(),0)
  const search = page.getByRole('searchbox',{name:'Filter shortcuts',exact:true})
  const filter = page.locator('input:focus').and(search)
  const filterMirror = mirrorTextbox('Filter shortcuts')
  const filterFocused = () => page.evaluate(() =>
    document.activeElement?.getAttribute('aria-label')==='Filter shortcuts')
  const activeDescendant = () => page.evaluate(() => {
    const id = document.activeElement?.getAttribute('aria-activedescendant')
    const el = id ? document.getElementById(id) : null
    return el ? {
      label: el.getAttribute('aria-label'),
      pressed: el.getAttribute('aria-pressed'),
      invalid: el.getAttribute('aria-invalid'),
      description: el.getAttribute('aria-description'),
      value: el.textContent,
    } : null
  })
  await filterMirror.waitFor({state:'attached',timeout:15000})
  for (let i=0;i<24 && !await filterFocused();i++) await page.keyboard.press('Tab')
  assert(await filterFocused())
  await filter.waitFor({state:'attached',timeout:15000})
  await filterMirror.waitFor({state:'detached',timeout:15000})
  assert.equal(await search.count(),1,'Focused Filter shortcuts must not duplicate its mirror')
  const focusFilter = async () => {
    if (!await filter.count()) {
      await filterMirror.waitFor({state:'attached',timeout:15000})
      await filterMirror.evaluate(el => el.click())
    }
    await filter.waitFor({state:'attached',timeout:15000})
    await filterMirror.waitFor({state:'detached',timeout:15000})
    assert.equal(await search.count(),1,'Focused Filter shortcuts must not duplicate its mirror')
  }
  const beginEdit = async (key, expectedBinding) => {
    for (let i=0;i<12 && (await activeDescendant())?.label !== editName;i++) {
      await page.keyboard.press('Tab')
      await afterPaint()
    }
    const before = await activeDescendant()
    assert.equal(before?.label,editName,'Tab must reach Shortcut for Save file')
    assert.equal(before?.pressed,'false')
    if (expectedBinding !== undefined) assert.equal(before?.value,expectedBinding)
    await page.keyboard.press(key)
    await capture.waitFor({state:'attached',timeout:5000})
    assert.equal(await edit.textContent(),'Press a key combination')
    const during = await activeDescendant()
    assert.equal(during?.label,editName)
    assert.equal(during?.pressed,'true')
    assert.equal(during?.value,'Press a key combination')
  }
  await filter.fill('Save')
  await inactive.waitFor({state:'detached'})
  await beginEdit('Enter','Ctrl+N')
  await focusFilter()
  await idle.waitFor({state:'attached'})
  assert.equal(await edit.textContent(),'Edit')
  assert.deepEqual(ctx.writes,[])
  await beginEdit('Enter','Ctrl+N')
  await focusFilter()
  await filter.fill('Save file')
  await idle.waitFor({state:'attached'})
  assert.equal(await edit.textContent(),'Edit')
  assert.equal(await filter.inputValue(),'Save file')
  assert.deepEqual(ctx.writes,[])
  const confirm = expect => page.waitForResponse(response=>response.request().method()==='PATCH'
    && expect(response.request().postDataJSON()?.settings?.hotkeyOverrides))
  const reserved = 'The editor reserves this shortcut. Choose another combination.'
  await beginEdit('Space','Ctrl+N')
  await page.keyboard.press('F6')
  await page.locator('[aria-atomic="true"][aria-live="assertive"]').filter({hasText:reserved}).waitFor({state:'attached'})
  await save.getByRole('alert').filter({hasText:reserved}).waitFor({state:'attached'})
  await capture.waitFor({state:'attached'})
  assert.equal(await edit.getAttribute('aria-invalid'),'true')
  assert.equal(await edit.getAttribute('aria-description'),reserved)
  assert.equal(await edit.textContent(),'Press a key combination')
  const refusedFocus = await activeDescendant()
  assert.equal(refusedFocus?.label,editName)
  assert.equal(refusedFocus?.pressed,'true')
  assert.equal(refusedFocus?.invalid,'true')
  assert.equal(refusedFocus?.description,reserved)
  assert.equal(refusedFocus?.value,'Press a key combination')
  assert.deepEqual(ctx.writes,[])
  await page.keyboard.press('Escape')
  await idle.waitFor({state:'attached',timeout:5000})
  await save.getByRole('alert').filter({hasText:reserved}).waitFor({state:'detached',timeout:5000})
  assert.equal(await edit.textContent(),'Edit')
  assert.equal(await edit.getAttribute('aria-invalid'),null)
  assert.equal(await edit.getAttribute('aria-description'),null)
  const cancelledFocus = await activeDescendant()
  assert.equal(cancelledFocus?.label,editName)
  assert.equal(cancelledFocus?.pressed,'false')
  assert.equal(cancelledFocus?.invalid,null)
  assert.equal(cancelledFocus?.description,null)
  assert.equal(cancelledFocus?.value,'Ctrl+N')
  assert.deepEqual(ctx.writes,[])
  await page.keyboard.press('Space')
  await capture.waitFor({state:'attached',timeout:5000})
  await page.keyboard.press('Tab')
  await idle.waitFor({state:'attached',timeout:5000})
  assert.equal(await edit.textContent(),'Edit')
  assert.notEqual((await activeDescendant())?.label,editName,'Tab must exit capture and move focus')
  assert.deepEqual(ctx.writes,[])
  await focusFilter()
  await beginEdit('Space','Ctrl+N')
  await Promise.all([
    confirm(overrides=>overrides?.['file-save']?.[0]?.key==='f8'),
    page.keyboard.press('Control+F8'),
  ])
  await save.getByText('Ctrl+F8',{exact:true}).waitFor({state:'attached'})
  await idle.waitFor({state:'attached',timeout:5000})
  assert.equal(await edit.textContent(),'Edit')
  assert.equal(await edit.getAttribute('aria-invalid'),null)
  assert.equal(await edit.getAttribute('aria-description'),null)
  assert.equal(await save.getAttribute('aria-description'),null)
  // An unrelated failed write must neither announce a conflict nor suppress the next one.
  await focusFilter()
  await filter.press('Control+a')
  await filter.press('Backspace')
  const close = page.getByRole('group',{name:'Close app tab',exact:true})
  const clear = close.getByRole('button',{name:'Clear shortcut',exact:true})
  const failed = close.getByText('Could not save keyboard shortcuts. Try again.',{exact:true})
  await clear.press('Enter')
  await failed.waitFor({state:'attached'})
  assert.deepEqual(await page.evaluate(()=>window.shortcutAnnouncements),[])
  await focusFilter()
  await filter.fill('Save file')
  await inactive.waitFor({state:'detached'})
  await beginEdit('Enter','Ctrl+F8')
  await Promise.all([
    confirm(overrides=>overrides?.['file-save']?.[0]?.key==='n'),
    page.keyboard.press('Control+n'),
  ])
  await page.locator('[aria-atomic="true"][aria-live="polite"]').filter({hasText:'Ctrl+N is also assigned to: New tab'}).waitFor({state:'attached'})
  await save.getByText('Ctrl+N',{exact:true}).waitFor({state:'attached'})
  await idle.waitFor({state:'attached',timeout:5000})
  assert.equal(await edit.textContent(),'Edit')
  assert.match(await save.getAttribute('aria-description'),/Ctrl\+N is also assigned to: New tab/)
  await focusFilter()
  await filter.fill('')
  await failed.waitFor({state:'attached'})
  assert.equal(await failed.count(),1)
  const reset = confirm(overrides=>overrides===null)
  await page.getByRole('button',{name:'Reset all',exact:true}).press('Enter')
  await reset
  assert.deepEqual(ctx.hotkeyOverrides,{})
  await failed.waitFor({state:'detached'})
  assert.deepEqual(await page.evaluate(()=>window.shortcutAnnouncements),['Ctrl+N is also assigned to: New tab'])
  console.log(JSON.stringify({fixture:'shortcuts-preferences',catalogue:true,conflict:true,recorded:true,reset:true}))
}

export async function checkNotifications(page, ui, ctx) {
  const {controls,click,clickMenuItem,section} = ui
  assert.equal(ctx.streams.size,1,'Notifications shares the single multiplexed EventSource')
  const stream = Array.from(ctx.streams.values())[0]
  assert(stream,'Project catalogue stream must be attached')
  const favicon = page.locator('#rune-favicon')
  const originalIcon = await favicon.getAttribute('href')
  assert.equal(originalIcon,'./favicon.png')
  const unreadIcon = await favicon.getAttribute('data-unread-href')
  assert.equal(unreadIcon,'./favicon-unread.png')
  const message = 'Short announcement from the fixture'
  const envelope = {type:'instance.event',instanceId:project.id,event:{
    id:'toast-fixture',type:'tui.toast.show',data:{title:'Fixture toast',message,variant:'info',duration:2000},
  }}
  stream.write(`data: ${JSON.stringify(envelope)}\n\n`)
  const live = page.locator('[role="status"][aria-live="polite"][aria-atomic="true"]').filter({hasText:message})
  await live.waitFor({state:'attached'})
  assert.equal(await live.textContent(),`Fixture toast\n${message}`)
  const toast = controls.getByRole('status',{name:'Fixture toast',exact:true})
  await toast.waitFor({state:'attached'})
  assert.equal(await toast.getAttribute('aria-description'),message)
  assert.equal(await toast.getAttribute('aria-live'),'off')
  assert.equal(await page.locator('[aria-live="polite"]').filter({hasText:message}).count(),1)
  assert.equal(await page.locator('[aria-live="assertive"]').filter({hasText:message}).count(),0)
  const bubble = toast.getByText(message,{exact:true})
  await bubble.waitFor({state:'attached'})
  const unreadBell = 'More actions · 1 unread'
  const bell = controls.getByRole('button',{name:unreadBell,exact:true})
  await bell.waitFor({state:'attached'})
  assert.equal(await favicon.getAttribute('href'),unreadIcon)
  await page.evaluate(async src => {
    const image = new Image()
    image.src = src
    await image.decode()
  },unreadIcon)
  await toast.waitFor({state:'detached',timeout:4000})
  assert.equal(await bubble.count(),0)
  assert.equal(await bell.count(),1,'Expiration leaves the history entry unread')
  assert.equal(await favicon.getAttribute('href'),unreadIcon)

  const errorMessage = 'Urgent failure from the fixture'
  const errorEnvelope = {type:'instance.event',instanceId:project.id,event:{
    id:'toast-error-fixture',type:'tui.toast.show',data:{title:'Fixture error',message:errorMessage,variant:'error',duration:2000},
  }}
  stream.write(`data: ${JSON.stringify(errorEnvelope)}\n\n`)
  const alertLive = page.locator('[role="alert"][aria-live="assertive"][aria-atomic="true"]').filter({hasText:errorMessage})
  await alertLive.waitFor({state:'attached'})
  assert.equal(await alertLive.textContent(),`Fixture error\n${errorMessage}`)
  const errorToast = controls.getByRole('alert',{name:'Fixture error',exact:true})
  await errorToast.waitFor({state:'attached'})
  assert.equal(await errorToast.getAttribute('aria-description'),errorMessage)
  assert.equal(await errorToast.getAttribute('aria-live'),'off')
  assert.equal(await page.locator('[aria-live="polite"]').filter({hasText:errorMessage}).count(),0)
  assert.equal(await page.locator('[aria-live="assertive"]').filter({hasText:errorMessage}).count(),1)
  const twoUnreadBell = 'More actions · 2 unread'
  await controls.getByRole('button',{name:twoUnreadBell,exact:true}).waitFor({state:'attached'})
  await errorToast.waitFor({state:'detached',timeout:4000})

  await click('Settings')
  await section('Notifications')
  const switcher = controls.getByRole('checkbox',{name:'Notify when the app is focused',exact:true})
  const table = controls.getByRole('table',{name:'Where each notification appears',exact:true})
  await table.waitFor({state:'attached'})
  for (const heading of ['Notification','On screen','History','System']) {
    assert.equal(await table.getByRole('columnheader',{name:heading,exact:true}).count(),1)
  }
  const rows = table.getByRole('row').filter({has:page.getByRole('rowheader')})
  assert.equal(await rows.count(),9)
  for (const row of await rows.all()) {
    const cells = row.getByRole('cell')
    assert.equal(await cells.count(),3)
    for (const cell of await cells.all()) assert.equal(await cell.getByRole('checkbox').count(),1)
  }
  const focusedName = () => page.evaluate(() => {
    const root = document.activeElement
    const id = root?.getAttribute('aria-activedescendant')
    return (id ? document.getElementById(id) : root)?.getAttribute('aria-label')
  })
  const first = 'A session needs your answer · On screen'
  for (let i=0;i<45 && await focusedName()!==first;i++) await page.keyboard.press('Tab')
  assert.equal(await focusedName(),first)
  for (const name of ['A session needs your answer · History','A session needs your answer · System','A session finished · On screen']) {
    await page.keyboard.press('Tab')
    assert.equal(await focusedName(),name)
  }
  assert.deepEqual(await page.evaluate(()=>window.permissionGestures),[])
  const history = table.getByRole('checkbox',{name:'Copy confirmations · History',exact:true})
  const historySaved = page.waitForResponse(response=>response.request().method()==='PATCH'
    && response.request().postDataJSON()?.settings?.notificationRouting?.copy?.history===true)
  await history.press('Enter')
  await historySaved
  await table.getByRole('checkbox',{name:'Copy confirmations · History',exact:true,checked:true}).waitFor({state:'attached'})
  assert.deepEqual(await page.evaluate(()=>window.permissionGestures),[])
  await table.getByRole('checkbox',{name:'Copy confirmations · System',exact:true}).press('Enter')
  await controls.getByRole('button',{name:'Request permission',exact:true}).waitFor({state:'detached'})
  assert.deepEqual(await page.evaluate(()=>window.permissionGestures),[true])
  const patch = page.waitForResponse(response=>response.request().method()==='PATCH'
    && response.request().postDataJSON()?.settings?.osNotificationsAllowWhenVisible===true)
  await switcher.press('Enter')
  await patch
  assert.equal(ctx.notificationRouting.copy.history,true)
  assert.equal(ctx.notificationRouting.copy.system,true)
  assert.equal(ctx.notifyFocused,true)
  assert.equal(ctx.streams.size,1,'Notifications keeps the single multiplexed EventSource')
  await click('Close settings')
  await click(twoUnreadBell)
  await clickMenuItem('Notification History · 2 unread')
  await click('Mark all read')
  assert.equal(await favicon.getAttribute('href'),originalIcon)
  console.log(JSON.stringify({fixture:'notifications-preferences',cells:27,permissionGesture:true,foregroundSaved:true,bubbleAnnounced:true,bubbleExpired:true,accessibleUnread:true,faviconRestored:true}))
}
