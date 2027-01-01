import assert from 'node:assert/strict'
import {now, withBudget} from './web-budget.mjs'

function pairingDialog(page, messages) {
  const name = messages['authRecovery.pairingTitle']
  assert(typeof name === 'string' && name.length > 0, 'Missing localized pairing dialog title')
  return page.locator('[data-rune-a11y]').getByRole('dialog', {name, exact: true})
}

export function command(action) {
  assert(process.send,'Run the mobile smoke through launcher-fixture.mjs')
  return new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>reject(Error(`No fixture acknowledgement: ${action}`)),action==='restart'?45000:15000)
    process.once('message', ({value,error})=>{
      clearTimeout(timer)
      if(error)reject(Error(error))
      else resolve(value)
    })
    process.send(action)
  })
}

export async function openSessionSearch(page, sidebar, messages, tap) {
  const name=messages['sessionList.filter.ariaLabel']
  const create=sidebar.getByRole('button',{name:messages['rune.create'],exact:true})
  const before=await create.count()
  const trigger=sidebar.getByRole('button',{name,exact:true})
  const touch=async (locator, role)=>{
    await locator.waitFor()
    const box=await locator.boundingBox()
    assert(box&&box.width>0&&box.height>0)
    await tap(box.x+box.width/2,box.y+box.height/2,{label:name,role})
  }
  const field=sidebar.getByRole('group',{name,exact:true})
  let started=await page.evaluate(()=>performance.now())
  let stage='open'
  try {
    await touch(trigger,'button')
    await field.waitFor()
    assert.equal(await trigger.getAttribute('aria-expanded'),'true')
    // A project without a conversation already shows the creation form.
    assert.equal(await create.count(),before,
      'Opening session search must not open New Session')
    stage='focus'
    started=await page.evaluate(()=>performance.now())
    const editor=page.locator('input[type="search"]:focus').and(page.getByRole('searchbox',{name,exact:true}))
    assert.equal(await editor.count(),0,'Opening search must not focus the field')
    await touch(field.getByRole('textbox',{name,exact:true}),'textbox')
    await editor.waitFor({state:'attached'})
    const semantics=await editor.evaluate(el=>({
      type:el.type,
      inputMode:el.inputMode,
      enterKeyHint:el.getAttribute('enterkeyhint'),
      autocapitalize:el.getAttribute('autocapitalize'),
      name:el.getAttribute('name'),
    }))
    assert.deepEqual(semantics,{
      type:'search',
      inputMode:'search',
      enterKeyHint:'search',
      autocapitalize:'none',
      name:'search',
    },`Session search input must expose Rune #2572 search semantics: ${JSON.stringify(semantics)}`)
    return editor
  } catch (error) {
    const [expanded, elapsed]=await Promise.all([
      trigger.getAttribute('aria-expanded').catch(()=>null),
      page.evaluate(started=>Math.round(performance.now()-started),started).catch(()=>null),
    ])
    throw new Error(`Session search ${stage}; expanded: ${expanded}; DOM elapsed: ${elapsed} ms: ${error.message}`,{cause:error})
  }
}

export async function mobileLive({page,context,url,messages,revoke,eventSources,workspaces,policy,fromLink=true,tap=(x,y)=>page.touchscreen.tap(x,y),onRestart,attestedGet}){
  const text=value=>page.getByText(value,{exact:true})
  const connecting=page.getByRole('img',{name:messages['instanceShell.connection.connecting'],exact:true})
  const before=eventSources()
  assert(before>0)
  await command('live')
  await text('Mobile live SSE only').waitFor()
  await command('cut')
  await connecting.waitFor()
  assert.equal(await text(messages['authRecovery.pairingTitle']).count(),0)
  const firstName=messages['messageSection.scroll.toFirstAriaLabel']
  const first=disabled=>page.getByRole('button',{name:firstName,exact:true,disabled})
  const hit=async locator=>{
    const box=await locator.boundingBox();assert(box)
    await tap(box.x+box.width/2,box.y+box.height/2)
  }
  const historyTarget=req=>{
    if(req.method()!=='POST'||!req.url().endsWith('/session-history/window'))return
    const input=req.postDataJSON()
    if(input.sessionID==='ses_existing')return input.target.kind
  }
  const reads=[]
  const record=req=>{
    const kind=historyTarget(req)
    if(kind==='oldest'||kind==='before')reads.push(kind)
  }
  page.on('request',record)
  try{
    await hit(first(true))
    await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))))
    assert(await connecting.isVisible())
    assert(await first(true).isVisible())
    assert.deepEqual(reads,[],'Tapping first while reconnecting must not load history')
  }finally{page.off('request',record)}
  await command('resume')
  await text('Mobile recovered history').waitFor()
  await connecting.waitFor({state:'hidden'})
  const [response]=await Promise.all([
    page.waitForResponse(res=>historyTarget(res.request())==='oldest'),
    hit(first(false)),
  ])
  assert.equal(response.status(),200)
  const oldest=await response.json()
  assert.equal(oldest.status,'window')
  assert.equal(oldest.messages[0].id,'message-00000')
  await text('Mobile history row 0').waitFor()
  // The first row can mount before scrolling finishes. Its neighbour then moves to the centre.
  await page.getByRole('button',{name:firstName,exact:true}).waitFor({state:'hidden'})
  const [latest]=await Promise.all([
    page.waitForResponse(res=>historyTarget(res.request())==='latest'),
    hit(page.getByRole('button',{name:messages['rune.latest'],exact:true})),
  ])
  assert.equal(latest.status(),200)
  await text('Mobile recovered history').waitFor()
  const older={expected:'disabled',observed:'disabled',status:'pass',resumed:'oldest'}
  const evidence={live:true,recovered:true,older}
  if(revoke){
    const draft='Draft across device revocation'
    const group=page.getByRole('group',{name:messages['rune.prompt'],exact:true})
    const focus=async()=>{
      const box=await group.boundingBox()
      const actions=await group.getByRole('button').evaluateAll(buttons=>Math.min(...buttons.map(button=>button.getBoundingClientRect().top)))
      assert(box&&Number.isFinite(actions)&&actions>box.y)
      await tap(box.x+box.width/2,(box.y+actions)/2)
      const editor=page.locator('textarea:focus')
      await editor.waitFor({timeout:2500})
      return editor
    }
    await (await focus()).fill(draft)
    const left=page.getByRole('button',{name:messages['window.menu.leftPanel'],exact:true})
    const sidebar=page.getByRole('region',{name:messages['window.menu.leftPanel'],exact:true})
    const search=sidebar.getByRole('button',{name:messages['sessionList.filter.ariaLabel'],exact:true})
    await hit(left)
    const searchEditor=await openSessionSearch(page, sidebar, messages, tap)
    await searchEditor.fill('Another session')
    await sidebar.getByRole('treeitem',{name:'Another session',exact:true}).waitFor()
    const afterTransport=eventSources()
    const previous=[...workspaces]
    const newHistory=page.waitForResponse(response=>{
      const match=new URL(response.url()).pathname.match(/^\/api\/workspaces\/([^/]+)\/session-history\/window$/)
      return match&&!previous.includes(match[1])&&response.ok()&&response.request().postDataJSON()?.sessionID==='ses_existing'
    },{timeout:45000})
    void newHistory.catch(()=>{})
    for(const id of previous)policy.restarting.add(id)
    const {older,witness,serverPid}=await command('restart')
    assert(Number.isSafeInteger(serverPid)&&serverPid>0,'Restarted fixture must report its new owned server PID')
    if(onRestart)await onRestart(serverPid)
    assert(previous.length&&previous.every(id=>older.includes(id)),'Fixture had the browser-owned workspaces before reboot')
    const rebound=await newHistory
    assert.equal((await rebound.json()).status,'window','Rebind the conversation while search is open')
    policy.restarting.clear()
    assert.equal(await search.getAttribute('aria-expanded'),'true','Search must stay open through restart')
    await hit(search)
    await sidebar.getByRole('treeitem',{name:'Existing history',exact:true}).waitFor({timeout:45000})
    await sidebar.getByRole('treeitem',{name:'Linked checkout next page',exact:true}).waitFor()
    await hit(left)
    await text('Mobile Rust restart history').waitFor({timeout:45000})
    await connecting.waitFor({state:'hidden'})
    assert(typeof attestedGet==='function','Attested GET helper required for mobileLive inventory check')
    const inventory=await attestedGet('/api/workspaces',context)
    assert(inventory.ok)
    const ids=(await inventory.json()).map(row=>row.id)
    assert(older.every(id=>!ids.includes(id)),'The restarted listener must not still have the old workspace ids')
    assert(ids.includes(witness),'Reopening by folder must leave the other occurrence intact')
    const fresh=[...workspaces].filter(id=>!previous.includes(id))
    assert(fresh.length===1&&ids.includes(fresh[0]),'Browser must claim exactly one new workspace for the active tab')
    assert.equal(new URL(rebound.url()).pathname,`/api/workspaces/${fresh[0]}/session-history/window`)
    assert.notEqual(fresh[0],witness)
    for(const id of previous)workspaces.delete(id)
    assert.equal(await (await focus()).inputValue(),draft)
    assert(eventSources()>afterTransport,'Rust restart must open a new EventSource')
    assert.equal(page.url(),url.href)
    evidence.recoveredAfterRustRestart=true
    evidence.ordinaryCatalogueAfterClosingSearch=true
    const historyUrl=`${url.origin}/api/workspaces/${fresh[0]}/session-history/window`
    const revokeDevice=()=>{
      // Losing the device cookie can interrupt the worktree read just like a server restart.
      policy.restarting.add(fresh[0])
      return command('revoke')
    }
    const reread=()=>page.waitForResponse(res=>{
      if(res.url()!==historyUrl||res.request().method()!=='POST'||!res.ok())return false
      const input=res.request().postDataJSON()
      return input.sessionID==='ses_existing'&&input.target.kind==='latest'
    },{timeout:45000})
    const verifyRecovery=async (historyRead,before)=>{
      const body=await (await historyRead).json()
      assert.equal(body.status,'window')
      assert(body.latest&&body.messages.some(row=>row.content?.some(part=>part.text==='Mobile Rust restart history')))
      await connecting.waitFor({state:'hidden'})
      await text('Mobile Rust restart history').waitFor({timeout:45000})
      await page.waitForFunction(workspaceId=>{
        const state=JSON.parse(sessionStorage.getItem('codenomad.rune.alpha.client-state.v1')||'null')?.session
        const tab=state?.tabs[state.activeTabIndex]
        return tab?.workspaceId===workspaceId&&tab.activeSessionId==='ses_existing'
      },fresh[0])
      assert.equal(await (await focus()).inputValue(),draft)
      assert.equal(eventSources(),before+1,'Re-pairing must open one real EventSource')
      assert.equal(page.url(),url.href,'Original document stays on its conversation')
      policy.restarting.delete(fresh[0])
    }
    const dialog=pairingDialog(page,messages)
    // Prepare the pairing link and second tab and restore front focus BEFORE revoking the device,
    // so neither tab creation nor bringToFront can trigger an unintercepted FocusCheck probe.
    const again=new URL(await command('pair'))
    assert.equal(again.origin,url.origin)
    assert.equal(again.pathname,'/remote-pair')
    again.searchParams.set('locale','he')
    let beforeRevoke=0,historyRead
    const tab=await context.newPage()
    try {
      const pairFlow=await preparePair(tab, again, {fromLink, waitUntil:'commit'})
      try {
        await page.bringToFront()
        beforeRevoke=eventSources()
        const staleCaptured=Promise.withResolvers()
        const releaseStale=Promise.withResolvers()
        const staleSettled=Promise.withResolvers()
        const followUpCaptured=Promise.withResolvers()
        const releaseFollowUp=Promise.withResolvers()
        const followUpSettled=Promise.withResolvers()
        const staleReceivedByBrowser=Promise.withResolvers()
        const authStatusUrl=`${url.origin}/api/auth/status`
        const eventsUrl=`${url.origin}/api/events*`
        let heldStale=false
        let heldFollowUp=false
        let staleRequest=null
        let authStatusRequests=0
        let staleAborted=null
        let staleReleased=false
        let staleDone=false
        let blockEvents=false
        let postStaleStatus=0
        let staleError=null
        const onAuthFailed=req=>{
          if(staleRequest&&req===staleRequest){
            staleAborted=req.failure()?.errorText||'aborted'
            staleReceivedByBrowser.reject(new Error(`Held /api/auth/status aborted before delivery: ${staleAborted}`))
          }
        }
        const onAuthResponse=res=>{
          if(staleRequest&&res.request()===staleRequest){
            staleReceivedByBrowser.resolve(res)
          }
        }
        void staleCaptured.promise.catch(()=>{})
        void followUpCaptured.promise.catch(()=>{})
        void staleReceivedByBrowser.promise.catch(()=>{})
        page.on('requestfailed',onAuthFailed)
        page.on('response',onAuthResponse)
        const admitRoute=async req=>{
          if(policy)return await policy.request(req,{allowApi:true})
          const requested=new URL(req.url())
          return requested.origin===url.origin&&Boolean((await req.allHeaders()).cookie)
        }
        const fetchOwnedStatus=async route=>{
          assert(typeof attestedGet==='function','Attested status fetcher required')
          const requested=new URL(route.request().url())
          assert.equal(requested.origin,url.origin,'Auth status request must stay on the owned origin')
          const response=await attestedGet(`${requested.pathname}${requested.search}`,context)
          assert.equal(response.status,200,'Auth status response must return 200 without redirecting')
          const text=await response.text()
          const body=JSON.parse(text)
          const headers={}
          const contentType=response.headers.get('content-type')
          if(contentType)headers['content-type']=contentType
          const cacheControl=response.headers.get('cache-control')
          if(cacheControl)headers['cache-control']=cacheControl
          return {status:response.status,headers,text,body}
        }
        const holdEvents=async route=>{
          if(!blockEvents)return route.fallback()
          if(!await admitRoute(route.request()))return route.abort('blockedbyclient')
          return route.fulfill({status:503,contentType:'application/json',body:'{}'})
        }
        const holdStaleStatus=async route=>{
          if(route.request().method()!=='GET')return route.fallback()
          if(!await admitRoute(route.request()))return route.abort('blockedbyclient')
          authStatusRequests++
          if(heldStale){
            if(staleReleased&&!heldFollowUp){
              heldFollowUp=true
              postStaleStatus++
              try {
                const {status,headers,text,body}=await fetchOwnedStatus(route)
                assert.equal(body.authenticated,true)
                assert(!body.pairingRequired)
                followUpCaptured.resolve()
                await releaseFollowUp.promise
                await route.fulfill({status,headers,body:text})
              } catch (err) {
                followUpCaptured.reject(err)
                await route.abort().catch(()=>{})
              } finally {
                followUpSettled.resolve()
              }
              return
            }
            if(staleReleased)postStaleStatus++
            return route.fallback()
          }
          heldStale=true
          blockEvents=true
          staleRequest=route.request()
          try {
            const {status,headers,text,body}=await fetchOwnedStatus(route)
            assert.equal(body.authenticated,false)
            assert.equal(body.pairingRequired,true)
            staleCaptured.resolve()
            await releaseStale.promise
            await route.fulfill({status,headers,body:text})
          } catch (err) {
            staleError=err
            staleCaptured.reject(err)
            await route.abort().catch(()=>{})
          } finally {
            staleDone=true
            staleSettled.resolve()
          }
        }
        // Intercept the VERY FIRST /api/auth/status triggered by device revocation (before #pairing-recovery opens),
        // then block SSE reconnects until the pairing overlay dismisses so focus/visibility alone drives recovery.
        await page.route(eventsUrl,holdEvents)
        await page.route(authStatusUrl,holdStaleStatus)
        try {
          try {
            await page.evaluate(()=>{
              globalThis.__runeReturnSignal=null
              const onFocus=()=>{ globalThis.__runeReturnSignal='focus' }
              const onVis=()=>{ if(document.visibilityState==='visible')globalThis.__runeReturnSignal='visibility' }
              window.addEventListener('focus',onFocus)
              document.addEventListener('visibilitychange',onVis)
              globalThis.__runeCleanupReturnSignal=()=>{
                window.removeEventListener('focus',onFocus)
                document.removeEventListener('visibilitychange',onVis)
                delete globalThis.__runeCleanupReturnSignal
                delete globalThis.__runeReturnSignal
              }
            })
            await revokeDevice()
            await withBudget(now()+10_000,'first pre-pairing auth status capture',()=>staleCaptured.promise)
            assert.equal(await dialog.count(),0,'#pairing-recovery must not be open yet while the first /api/auth/status is held')
            // Re-pair in the prepared tab and return focus BEFORE the first status probe delivers pairingRequired=true.
            await pairFlow.complete()
            await page.bringToFront()
            // Headless shell keeps every page visible/focused across tabs; when bringToFront emits
            // neither signal, dispatch window focus so Rune's real FocusCheck listener runs before release.
            const returnSignal=await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>{
              if(!globalThis.__runeReturnSignal)window.dispatchEvent(new Event('focus'))
              requestAnimationFrame(()=>requestAnimationFrame(()=>{
                const signal=globalThis.__runeReturnSignal
                globalThis.__runeCleanupReturnSignal?.()
                resolve(signal)
              }))
            })))
            assert(returnSignal==='focus'||returnSignal==='visibility','Expected a focus or visibility return signal before releasing the held status probe')
            assert.equal(await dialog.count(),0,'Focus return must precede opening of #pairing-recovery')
            assert(!staleDone,'Focus return must precede delivery of the held first status probe')
            assert.equal(staleAborted,null,'Held first status probe must still be in flight when focus returns')
            assert.equal(authStatusRequests,1,'No follow-up /api/auth/status may start before the held probe is delivered')
            assert.equal(eventSources(),beforeRevoke,'SSE must remain blocked so focus/visibility alone drives recovery')
          } finally {
            await page.evaluate(()=>globalThis.__runeCleanupReturnSignal?.()).catch(()=>{})
            staleReleased=true
            releaseStale.resolve()
            if(heldStale)await staleSettled.promise
          }
          if(staleError)throw staleError
          assert.equal(staleAborted,null,'Held first status probe must not abort before browser delivery')
          const staleBrowserResponse=await withBudget(now()+5_000,'browser receipt of held first auth status',()=>staleReceivedByBrowser.promise)
          assert.equal(staleBrowserResponse.status(),200)
          assert.equal(await staleBrowserResponse.finished(),null,'Browser must finish reading the held first status response')
          assert.equal((await staleBrowserResponse.json()).pairingRequired,true,'Browser must receive pairingRequired=true from the first probe')
          // Returning focus while the first status probe was in flight must queue a follow-up check
          // immediately once pairingRequired=true opens #pairing-recovery, without any click or SSE help.
          try {
            await withBudget(now()+10_000,'follow-up auth status after first stale probe',()=>followUpCaptured.promise)
            await dialog.waitFor()
            await text(messages['rune.pairing_guide']).waitFor()
            assert.equal(await dialog.getByRole('textbox').count(),0,'Browser pairing never shows a password form')
            historyRead=reread()
            void historyRead.catch(()=>{})
          } finally {
            releaseFollowUp.resolve()
            if(heldFollowUp)await followUpSettled.promise
          }
          await dialog.waitFor({state:'detached',timeout:10_000})
          assert.equal(eventSources(),beforeRevoke,'SSE stayed blocked until the pairing overlay dismissed')
          assert(postStaleStatus>=1,'Focus return during the first status probe must trigger a follow-up /api/auth/status check')
        } finally {
          blockEvents=false
          releaseFollowUp.resolve()
          if(heldFollowUp)await followUpSettled.promise
          page.off('requestfailed',onAuthFailed)
          page.off('response',onAuthResponse)
          await page.unroute(eventsUrl,holdEvents).catch(()=>{})
          await page.unroute(authStatusUrl,holdStaleStatus).catch(()=>{})
        }
      } finally { await pairFlow.dispose() }
    } finally { await tab.close().catch(()=>{}) }
    await verifyRecovery(historyRead,beforeRevoke)
    evidence.repairedWithDraft=true
    evidence.crossOriginRePairLink=fromLink

    // Leave the device revoked past the longest (4 s) stream retry delay.
    const later=new URL(await command('pair'))
    assert.equal(later.origin,url.origin)
    assert.equal(later.pathname,'/remote-pair')
    later.searchParams.set('locale','he')
    const beforeWait=eventSources()
    await revokeDevice()
    await dialog.waitFor()
    const attempts=[]
    const observe=req=>{
      const path=new URL(req.url()).pathname
      if(path==='/api/meta'||path==='/api/events'||path.endsWith('/session/active')||req.url()===historyUrl)attempts.push(path)
    }
    page.on('request',observe)
    try { await page.waitForTimeout(4500) } finally { page.off('request',observe) }
    assert.deepEqual(attempts,[],'No automatic stream or history retries while waiting for pairing')
    assert(await dialog.isVisible())
    assert.equal(eventSources(),beforeWait)
    const other=await context.newPage()
    const resumed=reread()
    void resumed.catch(()=>{})
    try {
      await navigatePair(other,later,{waitUntil:'commit'})
      await page.bringToFront()
      await page.evaluate(()=>window.dispatchEvent(new Event('focus')))
      await dialog.waitFor({state:'detached'})
    } finally { await other.close().catch(()=>{}) }
    await verifyRecovery(resumed,beforeWait)
    evidence.suspendedUntilPaired=true
  }
  await command('reset')
  return evidence
}

export async function revokedLauncher({context,url,messages}){
  const page=await context.newPage()
  try {
    // The page connects by itself; refusing that one attempt leaves the form on screen.
    const metadata=`${url.origin}/api/meta`,refuse=route=>route.abort()
    await page.route(metadata,refuse)
    await page.goto(url.href,{waitUntil:'domcontentloaded'})
    const connect=page.getByRole('button',{name:messages['folderSelection.servers.dialog.connect'],exact:true})
    await page.getByText(messages['rune.connect_error'],{exact:true}).waitFor()
    await page.unroute(metadata,refuse)
    const password=messages['authRecovery.password']
    const genericPassword=messages['window.input.password']
    assert(typeof genericPassword==='string'&&genericPassword.length>0,'Missing localized password input label')
    // Playwright's DOM-based snapshot still lists inert controls.
    const accessibility=await context.newCDPSession(page)
    const observePassword=async()=>{
      assert.equal(await page.getByText(password,{exact:true}).count(),0)
      assert.equal(await page.getByLabel(password,{exact:true}).count(),0)
      const generic=await page.getByLabel(genericPassword,{exact:true}).evaluateAll(fields=>fields.map(field=>{
        const rect=field.getBoundingClientRect(),style=getComputedStyle(field),parent=field.parentElement
        const hostForm=parent instanceof HTMLFormElement&&parent.parentElement===document.body&&parent.noValidate&&getComputedStyle(parent).pointerEvents==='none'
        return {bridge:field instanceof HTMLInputElement&&field.type==='password'&&field.autocomplete==='current-password'&&
          field.getAttribute('autocomplete')==='current-password'&&hostForm&&
          field.inert&&field.tabIndex===-1&&field!==document.activeElement&&style.opacity==='0'&&style.pointerEvents==='none',
          tag:field.tagName,type:field.type,autocomplete:field.getAttribute('autocomplete'),tabIndex:field.tabIndex,focused:field===document.activeElement,
          opacity:style.opacity,pointerEvents:style.pointerEvents,rect:[rect.width,rect.height]}
      }))
      assert(generic.length<=1&&generic.every(field=>field.bridge),`Only Rune's hidden password proxy may carry the generic label: ${JSON.stringify(generic)}`)
      assert.equal(await page.locator('input[type=password]').count(),generic.length,'Reject password controls with any other label')
      const {nodes}=await accessibility.send('Accessibility.getFullAXTree')
      assert(!nodes.some(node=>!node.ignored&&node.name?.value===genericPassword),'The inactive password proxy must stay out of the accessibility tree')
      return generic[0]?.autocomplete??null
    }
    const addressLabel=messages['folderSelection.browseMenu.addField']
    const serverAddress=page.locator('[data-rune-a11y]').getByRole('textbox',{name:addressLabel,exact:true})
    await serverAddress.waitFor()
    assert.notEqual(await serverAddress.getAttribute('aria-disabled'),'true','Launcher server address must be enabled before tapping')
    const addressBox=await serverAddress.boundingBox()
    assert(addressBox&&addressBox.width>0&&addressBox.height>0,`Launcher server address missing bounds: ${JSON.stringify(addressBox)}`)
    await page.touchscreen.tap(addressBox.x+addressBox.width/2,addressBox.y+addressBox.height/2)
    const urlInput=page.locator('input[type="url"]:focus').and(page.getByRole('textbox',{name:addressLabel,exact:true}))
    await urlInput.waitFor({state:'attached'})
    const urlSemantics=await urlInput.evaluate(el=>({
      type:el.type,
      inputMode:el.inputMode,
      autocapitalize:el.getAttribute('autocapitalize'),
      autocorrect:el.getAttribute('autocorrect'),
      spellcheck:el.spellcheck,
      name:el.getAttribute('name'),
      inForm:el.parentElement instanceof HTMLFormElement&&el.parentElement.noValidate,
    }))
    assert.deepEqual(urlSemantics,{
      type:'url',
      inputMode:'url',
      autocapitalize:'none',
      autocorrect:'off',
      spellcheck:false,
      name:'url',
      inForm:true,
    },`Launcher server address must expose Rune #2572 URL semantics: ${JSON.stringify(urlSemantics)}`)
    for(let i=0;i<4;i++){
      await page.keyboard.press('Tab')
      assert.equal(await page.locator('input[type=password]:focus').count(),0,'No launcher gesture may activate a password field')
    }
    const hiddenPasswordAutocomplete=await observePassword()
    await command('revoke')
    const box=await connect.boundingBox();assert(box)
    await page.touchscreen.tap(box.x+box.width/2,box.y+box.height/2)
    await pairingDialog(page,messages).waitFor()
    await observePassword()
    assert.equal(await connect.count(),0,'Pairing replaces the launcher form instead of covering it')
    return {launcherRevokedNoPassword:true,launcherUrlInputMode:urlSemantics.inputMode,hiddenPasswordAutocomplete}
  } finally {
    await page.evaluate(()=>globalThis.__fixtureFlushTouches?.()).catch(()=>{})
    await page.close()
  }
}

export async function preparePair(tab, url, {fromLink=false,assets,waitForRune=Boolean(assets),returnLocale=url.searchParams.get('locale'),waitUntil='load'}={}){
  const pairPath='/api/remote-control/pair'
  const referrer='https://rune-pair-source.test/'
  let observedReferrer
  const routePair=async route=>{
    const req=route.request(), requested=new URL(req.url())
    if(fromLink&&requested.href===referrer){
      const target=url.href.replaceAll('&','&amp;').replaceAll('"','&quot;')
      return route.fulfill({contentType:'text/html',body:`<a href="${target}">Pair</a>`})
    }
    if(requested.origin===url.origin&&requested.pathname==='/remote-pair'&&req.isNavigationRequest()){
      observedReferrer=(await req.allHeaders()).referer
    }
    const exchange=requested.pathname===pairPath&&req.method()==='POST'&&req.postDataJSON()?.code===url.hash.slice(1)
    return requested.origin===url.origin&&(exchange||req.method()==='GET'&&
      (['/remote-pair','/'].includes(requested.pathname)||assets?.has(requested.pathname)||
        // The paired app connects as soon as it lands.
        assets&&requested.pathname.startsWith('/api/')))
      ?route.continue():route.abort()
  }
  await tab.route('**/*', routePair)
  try {
    if(fromLink)await tab.goto(referrer)
  } catch (err) {
    await tab.unroute('**/*', routePair).catch(()=>{})
    throw err
  }
  return {
    async complete(){
      const document=tab.waitForResponse(response=>response.request().isNavigationRequest()&&
        new URL(response.url()).origin===url.origin&&new URL(response.url()).pathname==='/remote-pair')
      void document.catch(()=>{})
      const exchange=tab.waitForResponse(response=>new URL(response.url()).pathname===pairPath)
      void exchange.catch(()=>{})
      if(fromLink)await tab.getByRole('link',{name:'Pair',exact:true}).click({noWaitAfter:true})
      else await tab.goto(url.href,{waitUntil:'commit'})
      const status=(await document).status()
      if(fromLink)assert.equal(observedReferrer,referrer,'Pairing navigation must carry a real cross-origin Referer')
      assert.equal(status,200,'Serve the pairing document even with a foreign Referer')
      assert.equal((await exchange).status(),200)
      await tab.waitForURL(target=>target.pathname==='/' && target.searchParams.get('locale')===returnLocale,
        {waitUntil})
      if(waitForRune)await tab.waitForFunction(()=>globalThis.__codenomadRuneBoot?.state==='ready',undefined,{timeout:60000})
    },
    async dispose(){
      await tab.unroute('**/*',routePair).catch(()=>{})
    },
  }
}

export async function navigatePair(tab, url, options){
  const flow=await preparePair(tab, url, options)
  try { await flow.complete() } finally { await flow.dispose() }
}
