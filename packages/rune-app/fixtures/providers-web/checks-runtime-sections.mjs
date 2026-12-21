import assert from 'node:assert/strict'
import {setTimeout as delay} from 'node:timers/promises'
import {deviceId,directOrigin,project,usageRoute} from './context.mjs'

export async function checkStats(page, ui, ctx) {
  const {click,section,visible} = ui
  assert.equal(ctx.streams.size,1,'Stats shares the single multiplexed EventSource')
  const stream = Array.from(ctx.streams.values())[0]
  assert(stream,'Project catalogue stream must be attached')
  const emit = value => stream.write(`data: ${JSON.stringify({instanceId:project.id,...value})}\n\n`)
  const hint = type => emit({type:'instance.event',event:{type,data:{sessionID:'ses_unselected'}}})
  const model = id => page.getByRole('rowheader',{name:`fixture/${id} · fast`,exact:true})
  const dialog = page.getByRole('dialog',{name:'Settings',exact:true})
  const stale = dialog.getByText('Previous statistics · awaiting refresh',{exact:true})
  await click('Settings')
  assert.equal(ctx.aggregates.length,0)
  await Promise.all([
    page.waitForRequest(request=>new URL(request.url()).pathname===usageRoute),
    section('Stats'),
  ])
  await model('cached').waitFor({state:'attached'})
  assert.deepEqual(ctx.aggregates,[{days:7,restore:true}])
  await stale.waitFor({state:'attached'})
  assert(ctx.statsRead)
  ctx.statsRead()
  await model('fresh').waitFor({state:'attached'})
  assert.equal(await model('cached').count(),0)
  assert.equal(await page.getByRole('columnheader',{name:'Model'}).count(),1)
  await visible('12,345')
  const activity = page.getByRole('group',{name:'2026-11-20 · Steps: 52'})
  await activity.waitFor({state:'attached'})
  if (process.env.RUNE_STATS_SCREENSHOT) await page.screenshot({path:process.env.RUNE_STATS_SCREENSHOT})
  hint('session.deleted')
  await model('updated').waitFor({state:'attached'})
  await stale.waitFor({state:'detached'})
  emit({type:'instance.eventStatus',status:'disconnected',generation:2})
  await stale.waitFor({state:'attached'})
  assert.equal(await model('updated').count(),1)
  ctx.selectedPeriod = 90 // The other window's successful aggregate selected this period on the backend.
  emit({type:'instance.eventStatus',status:'connected',generation:2})
  await dialog.getByText('Could not refresh statistics. Check the OpenCode connection.',{exact:true}).waitFor({state:'attached'})
  await model('other-window').waitFor({state:'attached'})
  assert.equal(await model('updated').count(),0)
  assert.deepEqual(ctx.aggregates[2],{days:7,restore:true})
  const period = page.getByRole('combobox',{name:'Period · Last 90 days',exact:true})
  await period.press('Enter')
  await page.getByRole('option',{name:'Last 365 days',exact:true}).press('Enter')
  await model('other-window').waitFor({state:'detached'})
  await visible('Daily activity')
  assert.deepEqual(ctx.aggregates.at(-1),{days:365,restore:false})
  assert.equal(await page.getByRole('rowheader').count(),0)
  assert.equal(await activity.count(),0)
  const setVisibility = state => page.evaluate(state => {
    Object.defineProperty(document, 'visibilityState', {configurable:true, get:()=>state})
    document.dispatchEvent(new Event('visibilitychange'))
  },state)
  hint('session.deleted')
  await Promise.race([ctx.held, delay(10000,undefined,{ref:false}).then(()=>assert.fail('In-flight aggregate did not start'))])
  await setVisibility('hidden')
  await stale.waitFor({state:'attached'})
  assert.equal(await Promise.race([ctx.heldClosed,delay(10000,false,{ref:false})]),true,'Hiding the document aborts the HTTP request')
  hint('session.execution.succeeded')
  hint('session.deleted')
  assert.equal(ctx.aggregates.length,5)
  await setVisibility('visible')
  await stale.waitFor({state:'detached'})
  assert.equal(ctx.aggregates.length,6)
  await section('General')
  hint('session.deleted')
  await page.waitForFunction(()=>!document.body.innerText.includes('Daily activity'))
  assert.equal(ctx.aggregates.length,6)
  assert.deepEqual(ctx.unexpected,[])
  assert.equal(ctx.streams.size,1,'Stats keeps the single multiplexed EventSource')
  console.log(JSON.stringify({fixture:'settings-stats',mobile:true,aggregates:ctx.aggregates,restoredOtherWindow:true,emptyBreakdowns:true,hiddenAbort:true,hiddenRefresh:false}))
}

export async function checkRemoteAccess(page, ui, ctx) {
  const {click,section,visible} = ui
  await click('Settings')
  await section('Remote Access')
  if (ctx.noDeviceRegistry) {
    await visible('Remote Control is off')
    assert.equal(await page.getByRole('heading',{name:'Paired devices',exact:true}).count(),0)
    assert.equal(await page.getByRole('button',{name:/^Create HTTPS pairing link/}).count(),0)
    assert.deepEqual(ctx.remoteRequests,['GET status','GET devices'])
    console.log(JSON.stringify({fixture:'remote-access-without-device-registry',remoteRequests:ctx.remoteRequests}))
    return
  }
  await visible('Fixture Tablet')
  await visible(`HTTPS · ${directOrigin}`)
  const seen = page.getByText(/^Last seen /)
  await seen.waitFor({state:'attached'})
  const revoke = detail => page.getByRole('button',{name:`Revoke · Fixture Tablet · HTTPS · ${directOrigin} · ${detail}`,exact:true})
  const activeRevoke = revoke(await seen.textContent())
  await activeRevoke.waitFor({state:'attached'})
  assert.deepEqual(ctx.remoteRequests,['GET status','GET devices'])
  assert.equal(await page.getByRole('button',{name:'Start Remote Control',exact:true}).count(),1)
  const pair = page.getByRole('button',{name:`Create HTTPS pairing link · ${directOrigin}`,exact:true,disabled:false})
  if (ctx.remoteReceipts) {
    await Promise.all([
      page.waitForResponse(response=>new URL(response.url()).pathname==='/api/remote-control/devices'),
      pair.press('Enter'),
    ])
    await visible('Connection failed')
    await pair.waitFor({state:'attached'})
    assert.deepEqual(ctx.remoteRequests,['GET status','GET devices','POST pairings','GET status','GET devices'])
    assert.equal(await page.getByRole('button',{name:'Copy link',exact:true}).count(),0)
  }
  await pair.press('Enter')
  const copy = page.getByRole('button',{name:'Copy link',exact:true})
  await copy.waitFor({state:'attached'})
  const link = `${directOrigin}/remote-pair#abcdefghijklmnopqrstuv`
  await visible(link)
  await page.evaluate(()=>{window.rejectPairingCopy=true})
  await copy.press('Enter')
  await visible('Copy failed')
  await page.evaluate(()=>{window.rejectPairingCopy=false})
  await copy.press('Enter')
  await page.waitForFunction(expected=>window.pairingClipboard===expected,link)
  await visible('Copied')
  await activeRevoke.press('Enter')
  if (ctx.remoteReceipts) {
    await visible('Revocation pending')
    await revoke('Revocation pending').press('Enter')
    assert.equal(ctx.remoteRequests.filter(value=>value.startsWith('DELETE')).length,1)
    await page.getByRole('button',{name:'Refresh',exact:true}).press('Enter')
  }
  await visible('No devices are paired yet.')
  assert.equal(await page.getByText('Connection failed',{exact:true}).count(),0)
  assert.deepEqual(ctx.remoteRequests,ctx.remoteReceipts
    ? ['GET status','GET devices','POST pairings','GET status','GET devices','POST pairings',`DELETE devices/${deviceId}`,'GET status','GET devices','GET status','GET devices']
    : ['GET status','GET devices','POST pairings',`DELETE devices/${deviceId}`,'GET status','GET devices'])
  assert.deepEqual(ctx.opencodeRequests,[])
  console.log(JSON.stringify({fixture:'remote-access',remoteRequests:ctx.remoteRequests}))
}

export async function checkOpenCode(page, ui, ctx) {
  const {controls,click,section,visible} = ui
  await Promise.all([
    page.waitForResponse(response=>new URL(response.url()).pathname==='/api/meta'),
    click('Settings'),
  ])
  const sections = controls.getByRole('combobox',{name:'Settings sections',exact:true})
  await sections.press('Enter')
  const providers = controls.getByRole('option',{name:'Providers',exact:true})
  await providers.waitFor({state:'attached',timeout:15000})
  const openCode = controls.getByRole('option',{name:'OpenCode',exact:true})
  const update = controls.getByRole('button',{name:'Update to OpenCode 2.3.2',exact:true})
  if (ctx.local) await openCode.waitFor({state:'attached'})
  assert.deepEqual(ctx.opencodeRequests,[],'No diagnostic until OpenCode is opened')
  if (ctx.local) {
    const loginLoaded = page.waitForResponse(
      response=>new URL(response.url()).pathname==='/api/opencode/login-start' && response.request().method()==='GET'
    )
    await openCode.press('Enter')
    await Promise.all([update.waitFor({state:'attached'}), loginLoaded])
    assert.deepEqual(ctx.opencodeRequests,['GET'])
    const logging = controls.getByRole('combobox',{name:'OpenCode Log Level',exact:true})
    await logging.and(page.locator('[aria-description="Debug"]')).waitFor({state:'attached'})
    await logging.click({force:true})
    await controls.getByRole('option',{name:'Warn',exact:true}).click({force:true})
    await logging.and(page.locator('[aria-description="Warn"]')).waitFor({state:'attached'})
    assert.deepEqual(ctx.logLevelWrites,[{logLevel:'WARN'}])
    const loginSwitch = controls.getByRole('switch',{name:'Launch at startup',exact:true})
    await loginSwitch.and(page.locator(':not([disabled], [aria-disabled="true"])')).waitFor({state:'attached'})
    await loginSwitch.click({force:true})
    await loginSwitch.and(page.locator('[aria-checked="true"]')).waitFor({state:'attached'})
    assert.deepEqual(ctx.loginStartWrites,[{enabled:true}])
    const openLogs = controls.getByRole('button',{name:'View OpenCode logs',exact:true})
    await openLogs.click({force:true})
    await visible('fixture opencode log line')
    assert.equal(ctx.opencodeLogsReads,1)
    await controls.getByRole('dialog',{name:'OpenCode logs',exact:true}).getByRole('button',{name:'Close',exact:true}).click({force:true})
    await Promise.all([
      page.waitForRequest(request=>new URL(request.url()).pathname==='/api/opencode/update' && request.method()==='POST'),
      update.click({force:true}),
    ])
    await click('Close settings')
    await sections.waitFor({state:'detached'})
    const reread = page.waitForResponse(response=>new URL(response.url()).searchParams.get('recheck')==='1')
    ctx.releaseInstall()
    await reread
    assert.deepEqual(ctx.opencodeRequests,['GET','GET','POST','GET?recheck=1'])
    await click('Settings')
    await Promise.all([
      page.waitForResponse(response=>new URL(response.url()).pathname==='/api/opencode/update'),
      section('OpenCode'),
    ])
    await visible('2.3.2')
    assert.equal(await update.count(),0)
    assert.deepEqual(ctx.opencodeRequests,['GET','GET','POST','GET?recheck=1','GET'])
  } else {
    assert.equal(await openCode.count(),0)
    assert.equal(await controls.getByRole('option',{name:'Remote Access',exact:true}).count(),0)
    await providers.press('Enter')
    await visible(ctx.account)
    assert.deepEqual(ctx.remoteRequests,[])
    assert.deepEqual(ctx.opencodeRequests,[])
    assert.deepEqual(ctx.logLevelWrites,[])
    assert.deepEqual(ctx.loginStartWrites,[])
    assert.equal(ctx.opencodeLogsReads,0)
    assert.deepEqual(ctx.unexpected,[])
  }
  console.log(JSON.stringify({fixture:'opencode-web',channel:ctx.local?'local':'remote',opencodeRequests:ctx.opencodeRequests,logLevelWrites:ctx.logLevelWrites,loginStartWrites:ctx.loginStartWrites,opencodeLogsReads:ctx.opencodeLogsReads}))
}
