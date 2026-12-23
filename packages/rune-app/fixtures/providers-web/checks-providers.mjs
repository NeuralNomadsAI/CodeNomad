import assert from 'node:assert/strict'
import {base,fixtureSearchKey,searchConnect} from './context.mjs'

export async function checkVisibilityClose(page, ui, ctx) {
  const {click} = ui
  const config = '/api/storage/config/ui'
  const release = Promise.withResolvers()
  await page.route(url => url.pathname === config, async route => {
    if (route.request().method() !== 'PATCH') return route.continue()
    const patch = route.request().postDataJSON()
    ctx.writes.push(patch.settings.modelVisibility.example.hiddenModelIds)
    if (ctx.writes.length === 1) return route.fulfill({status:403,json:{error:'refused'}})
    await release.promise
    await route.fulfill({json:patch})
  })
  await click('Settings')
  await page.getByRole('combobox',{name:'Settings sections'}).press('Enter')
  await page.getByRole('option',{name:'Providers',exact:true}).press('Enter')
  await click('Manage models')
  const enabled = page.locator(':not([disabled],[aria-disabled="true"])')
  const button = name => page.getByRole('button',{name,exact:true}).and(enabled)
  await button('Hide all').press('Enter')
  await page.getByText('Failed to save model visibility.',{exact:true}).first().waitFor({state:'attached'})
  // Close after dispatch, before the server confirms the opposite choice.
  const sent = page.waitForRequest(req => new URL(req.url()).pathname === config && req.method() === 'PATCH')
  await button('Show all').press('Enter')
  await sent
  await click('Close settings')
  await button('Cancel').waitFor({state:'attached'})
  release.resolve()
  const settings = page.getByRole('dialog',{name:'Settings',exact:true}).first()
  await Promise.race([settings.waitFor({state:'detached'}),button('Retry').waitFor({state:'attached'})])
  assert.deepEqual(ctx.writes,[['model'],[]])
  assert.equal(await settings.count(),0,'Show all succeeded; closing must not offer to retry Hide all')
}

export async function checkWebsearchKey(page, ui, ctx) {
  const {click,afterPaint,section,visible,mirrorTextbox} = ui
  const search = page.getByRole('button',{name:'Web search',exact:true})
  const connect = page.getByRole('button',{name:'Connect',exact:true})
  const enabled = page.locator(':not([disabled],[aria-disabled="true"])')
  const password = page.locator('input[type=password]:focus')
  const open = async () => {
    await connect.first().and(enabled).press('Enter')
    await visible('Connect Tavily')
    assert.equal(await connect.last().getAttribute('aria-disabled'),'true','A reopened form must start empty')
    if (!await password.count()) await mirrorTextbox('API key').evaluate(el=>el.click())
    await password.waitFor({state:'attached'})
    assert.equal(await password.inputValue(),'')
    assert.equal(await password.getAttribute('autocomplete'),'off')
  }
  const typeKey = async key => {
    await page.keyboard.insertText(key)
    await connect.last().and(enabled).waitFor({state:'attached'})
  }
  await click('Settings')
  await section('Providers')
  // Close Models so the Web search action is the only Connect button.
  await click('Models')
  await search.press('Enter')
  await page.getByRole('combobox',{name:'Web search provider',exact:true}).filter({hasText:'Tavily'}).waitFor({state:'attached'})
  if (!ctx.secretEntryAllowed) {
    assert.equal(await connect.getAttribute('aria-disabled'),'true')
    assert.equal(await mirrorTextbox('API key').count(),0)
    assert.equal(ctx.searchConnected,false)
    return
  }
  await open()
  await typeKey('discard-on-cancel')
  await password.evaluate(field=>{
    field.value = 'x'.repeat(65_536)
    field.dispatchEvent(new InputEvent('input',{bubbles:true,inputType:'insertReplacementText'}))
  })
  await afterPaint()
  assert.equal(await connect.last().getAttribute('aria-disabled'),null,'Oversized replacement must preserve the draft')
  await click('Close')
  await open()
  await typeKey('discard-on-section-change')
  await section('Advanced')
  await section('Providers')
  await open()
  await typeKey('discard-when-provider-disappears')
  ctx.searchOffered = false
  await click('Refresh')
  await page.getByText('Connect Tavily',{exact:true}).waitFor({state:'detached'})
  ctx.searchOffered = true
  await click('Refresh')
  await open()
  await typeKey('discard-on-settings-close')
  await click('Close settings')
  await click('Settings')
  await open()
  await typeKey(fixtureSearchKey)
  const saved = page.waitForResponse(response=>new URL(response.url()).pathname===searchConnect)
  await page.keyboard.press('Enter')
  assert.equal((await saved).status(),204)
  await page.getByRole('button',{name:'Remove saved auth: Tavily — Fixture search account',exact:true}).waitFor({state:'attached'})
  assert.equal(await mirrorTextbox('API key').count(),0)
  assert(!(await page.locator('[data-rune-a11y]').innerText()).includes(fixtureSearchKey))
  assert(!await page.evaluate(key=>[localStorage,sessionStorage].some(storage=>
    Object.values(storage).some(value=>value.includes(key))),fixtureSearchKey))
}

export async function checkProviders(page, ui, ctx) {
  const {controls,click,afterPaint,radio,pick,section,visible,fillField} = ui
  await click('Settings')
  const memory = controls.getByRole('switch',{name:'Memory',exact:true})
  await memory.and(page.locator(':not([disabled], [aria-disabled="true"])')).waitFor({state:'attached'})
  assert.equal(await memory.getAttribute('aria-checked'),'false')
  await memory.click({force:true})
  await controls.getByRole('switch',{name:'Memory',checked:true,exact:true}).waitFor({state:'attached'})
  assert.equal(await memory.getAttribute('aria-checked'),'true')
  assert.equal(ctx.memoryRequests.filter(method=>method==='PUT').length,1)
  await controls.getByRole('button',{name:'Entries 1/200 New Needs review',exact:true}).waitFor({state:'attached'})
  assert.equal(await controls.getByRole('button',{name:'Project memory',exact:true}).count(),0)
  await click('Entries 1/200 New Needs review')
  await page.getByText('Needs review',{exact:true}).last().waitFor({state:'attached'})
  await click('Close settings')
  await click('Settings')
  await controls.getByRole('button',{name:'Entries 1/200 Needs review',exact:true}).waitFor({state:'attached'})
  await click('Project memory')
  await visible('Excluded from agent context')
  const disabledSave = controls.getByRole('button',{name:'Save',exact:true}).and(page.locator('[aria-disabled="true"]'))
  await disabledSave.waitFor({state:'attached',timeout:15000})
  const editedTitle = 'Edited project memory'
  await fillField('Title',editedTitle)
  await controls.getByRole('group',{name:'Title',exact:true})
    .and(page.locator(`[aria-description="${[...editedTitle].length}/60"]`)).waitFor({state:'attached'})
  const save = controls.getByRole('button',{name:'Save',exact:true}).and(page.locator(':not([disabled], [aria-disabled="true"])'))
  await save.click({force:true,timeout:15000})
  await controls.getByRole('button',{name:'Edited project memory',exact:true}).waitFor({state:'attached'})
  await click('Edited project memory')
  // The mirror publishes a new modal before Rune paints its pointer hit regions.
  await visible('Excluded from agent context')
  await afterPaint()
  await click('Forget')
  await visible('Forget “Edited project memory”?')
  assert(!ctx.reviews.some(({operation})=>operation.action==='delete'),'Forget needs confirmation')
  await afterPaint()
  await controls.getByRole('button',{name:'Forget',exact:true}).last().click({force:true})
  await visible('No memories yet')
  assert.equal(ctx.reviews.filter(({operation})=>operation.action==='save').length,1)
  assert.equal(ctx.reviews.filter(({operation})=>operation.action==='delete').length,1)
  await pick('Memory scope','About you')
  await controls.getByRole('button',{name:'Personal memory',exact:true}).waitFor({state:'attached'})
  assert.equal(await page.getByText('Project-only entry text',{exact:true}).count(),0)
  assert(ctx.reviews.some(({operation})=>operation.scope==='global'))
  assert.equal(ctx.streams.size,1,'Memory observes the host stream without opening another connection')
  const preferencesStream = Array.from(ctx.streams.values())[0]
  ctx.memoryEnabled = false
  preferencesStream.write('data: {"type":"memory.changed"}\n\n')
  await controls.getByRole('switch',{name:'Memory',checked:false,exact:true}).waitFor({state:'attached'})
  await radio('On').waitFor({state:'attached'})
  assert.equal(await radio('On').getAttribute('aria-checked'),'true')
  const savedOff = page.waitForResponse(response => new URL(response.url()).pathname === '/api/storage/config/ui' && response.request().method() === 'PATCH')
  await radio('Off').press('Enter')
  await savedOff
  assert.deepEqual(ctx.writes,[{settings:{highContrast:'off'}}])
  await controls.getByRole('radio',{name:'Off',checked:true,exact:true}).waitFor({state:'attached'})
  const permissionCheckbox = controls.getByRole('checkbox',{name:'Autonomous permissions for new conversations',exact:true})
  await controls.getByRole('checkbox',{name:'Autonomous permissions for new conversations',checked:true,exact:true}).waitFor({state:'attached'})
  const savedPermissions = page.waitForResponse(response => new URL(response.url()).pathname === '/api/storage/config/ui' && response.request().method() === 'PATCH')
  await permissionCheckbox.press('Enter')
  await savedPermissions
  assert.deepEqual(ctx.writes.at(-1),{settings:{newConversationPermissions:'supervised'}})
  await controls.getByRole('checkbox',{name:'Autonomous permissions for new conversations',checked:false,exact:true}).waitFor({state:'attached'})
  const languageTrigger = controls.getByRole('combobox',{name:'Language',exact:true})
  await languageTrigger.and(page.locator('[aria-description="English"]')).waitFor({state:'attached'})
  const savedFrench = page.waitForResponse(response => new URL(response.url()).pathname === '/api/storage/config/ui' && response.request().method() === 'PATCH')
  await pick('Language','Français')
  await savedFrench
  assert.deepEqual(ctx.writes.at(-1),{settings:{locale:'fr'}})
  const frenchLanguage = controls.getByRole('combobox',{name:'Langue',exact:true})
  await frenchLanguage.and(page.locator('[aria-description="Français"]')).waitFor({state:'attached'})
  const savedEnglish = page.waitForResponse(response => new URL(response.url()).pathname === '/api/storage/config/ui' && response.request().method() === 'PATCH')
  await pick('Langue','English')
  await savedEnglish
  assert.deepEqual(ctx.writes.at(-1),{settings:{locale:'en'}})
  await languageTrigger.and(page.locator('[aria-description="English"]')).waitFor({state:'attached'})

  const savedDark = page.waitForResponse(response => new URL(response.url()).pathname === '/api/storage/state/ui' && response.request().method() === 'PATCH')
  await radio('Dark').press('Enter')
  await savedDark
  assert.deepEqual(ctx.stateWrites.at(-1),{appearancePreferences:{mode:'dark'}})
  const paletteTrigger = controls.getByRole('combobox',{name:'Color scheme',exact:true})
  await paletteTrigger.and(page.locator('[aria-description="Mist"]')).waitFor({state:'attached'})
  const savedBasalt = page.waitForResponse(response => new URL(response.url()).pathname === '/api/storage/state/ui' && response.request().method() === 'PATCH')
  await pick('Color scheme','Basalt')
  await savedBasalt
  assert.deepEqual(ctx.stateWrites.at(-1),{appearancePreferences:{dark:{scheme:{id:'basalt',appearance:'dark',colors:null},presetId:null}}})
  await paletteTrigger.and(page.locator('[aria-description="Basalt"]')).waitFor({state:'attached'})
  const savedLight = page.waitForResponse(response => new URL(response.url()).pathname === '/api/storage/state/ui' && response.request().method() === 'PATCH')
  await radio('Light').press('Enter')
  await savedLight
  assert.deepEqual(ctx.stateWrites.at(-1),{appearancePreferences:{mode:'light'}})
  await paletteTrigger.and(page.locator('[aria-description="Classic"]')).waitFor({state:'attached'})
  const savedLinen = page.waitForResponse(response => new URL(response.url()).pathname === '/api/storage/state/ui' && response.request().method() === 'PATCH')
  await pick('Color scheme','Linen')
  await savedLinen
  assert.deepEqual(ctx.stateWrites.at(-1),{appearancePreferences:{light:{scheme:{id:'linen',appearance:'light',colors:null},presetId:null}}})
  await paletteTrigger.and(page.locator('[aria-description="Linen"]')).waitFor({state:'attached'})

  assert.equal(await controls.getByRole('checkbox',{name:'Keep the computer awake while CodeNomad is running',exact:true}).count(),0,'Keep awake is desktop-only')
  for (const [label, initial, expectedPatch] of [
    ['Show the message timeline', true, {showMessageTimeline:false}],
    ['Put the first/latest message arrows under the timeline', false, {scrollControlsInTimelineCorner:true}],
    ['Split tool-call diffs', true, {diffViewMode:'unified'}],
    ['Automatically expand subsessions', true, {autoExpandActiveSubsessions:false}],
    ['Queue sent prompts', false, {followUpBehavior:'queue'}],
  ]) {
    const box = controls.getByRole('checkbox',{name:label,exact:true})
    assert.equal(await box.getAttribute('aria-checked'),String(initial),label)
    const saved = page.waitForResponse(response => new URL(response.url()).pathname === '/api/storage/config/ui' && response.request().method() === 'PATCH')
    await box.press('Enter')
    await saved
    assert.deepEqual(ctx.writes.at(-1),{settings:expectedPatch})
    await controls.getByRole('checkbox',{name:label,checked:!initial,exact:true}).waitFor({state:'attached'})
  }
  await section('Chat')
  await visible('Telegram, Discord and Slack are unavailable on this server.')
  await section('General')
  assert.equal(ctx.reads.length,0,'General and Chat do not load the provider catalogue')
  await section('Providers')
  await visible(ctx.account)
  const nonConversation = () => {
    assert.equal(ctx.streams.size,1,'The catalogue shares the single multiplexed EventSource without a conversation')
    return Array.from(ctx.streams.values())[0]
  }
  nonConversation()
  ctx.account = 'default'
  nonConversation().write(`data: ${JSON.stringify({type:'instance.event',instanceId:'catalogue',event:{type:'credential.switched'}})}\n\n`)
  await visible('account@example.test')
  ctx.detached = true
  nonConversation().destroy()
  await page.getByText('account@example.test',{exact:true}).waitFor({state:'detached',timeout:15000})
  const atDisconnect = ctx.reads.length
  ctx.account = 'Reconnected fixture account'
  ctx.detached = false
  await visible(ctx.account)
  assert.equal(ctx.reads.length-atDisconnect,4,'The reconnected catalogue reloads its four source lists once')
  assert(!ctx.unexpected.some(entry=>/\/session-history|\/prompt|\/session\//.test(entry)),ctx.unexpected.join('\n'))
  ctx.memoryEnabled = true
  await section('General')
  await controls.getByRole('button',{name:'Personal memory',exact:true}).waitFor({state:'attached'})
  const tidyButton = controls.getByRole('button',{name:'Tidy up',exact:true,disabled:false}).and(page.locator(':not([aria-expanded])'))
  await tidyButton.waitFor({state:'attached'})
  await tidyButton.press('Enter')
  await visible('Review and tidy “About you” in a new project session?')
  assert.equal(ctx.cleanupCreates,0,'No session before consent')
  await afterPaint()
  let promptSettled = false
  page.on(ctx.mismatchedReceipt ? 'requestfinished' : 'requestfailed',request => {
    if (new URL(request.url()).pathname === `${base}session/${ctx.cleanupSession}/prompt`) promptSettled = true
  })
  const opening = page.waitForRequest(request =>
    new URL(request.url()).pathname === `${base}session/${ctx.cleanupSession}`).then(() => promptSettled)
  await controls.getByRole('alertdialog').getByRole('button',{name:'Tidy up',exact:true}).click({force:true})
  assert(await opening,'Open the cleanup session only after the prompt settles')
  await page.waitForFunction(()=>document.body.innerText.includes('Cleanup could not be confirmed.'))
  assert.equal(await tidyButton.count(),0,'An unconfirmed cleanup cannot be retried')
  assert.equal(ctx.cleanupCreates,1)
  if (!ctx.loseHeaders) assert.equal(ctx.cleanupPrompts,1)
  assert.equal(ctx.promptIds.size,1,'Browser transport retries retain the same native inbox identity')
  assert.deepEqual(ctx.unexpected,[])
  console.log(JSON.stringify({fixture:'providers-web',contrastSaved:true,defaultPermissionSaved:true,memoryReviewed:true,memoryEdited:true,cleanupCreates:ctx.cleanupCreates,cleanupPrompts:ctx.cleanupPrompts,cleanupIdentities:ctx.promptIds.size,initialThemeGated:true,updated:true,revokedWhileDisconnected:true,reconnected:true,requests:ctx.reads.length}))
}
