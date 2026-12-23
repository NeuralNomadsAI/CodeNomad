import assert from 'node:assert/strict'
import path from 'node:path'
import {openTypedProject} from './web-launcher.mjs'
import {workspacePolicy} from './web-workspace-policy.mjs'
import {maskSetCookieHeaders,parseCookiePairs,substitutePlaceholderCookies} from '../native-fixture-http.mjs'

export async function pendingBrowser({values,m,browser,ownedBrowser,storageState,realCookieHeader,attestedFetch,writeOutput,appendOutput,recordCleanupError}) {
  assert(browser&&typeof attestedFetch==='function'&&typeof writeOutput==='function'&&typeof appendOutput==='function','Attested browser, attestedFetch, writeOutput, and appendOutput required for pendingBrowser')
  const parsedUrl=new URL(values.url)
  const origin=parsedUrl.origin,isHttp=parsedUrl.protocol==='http:',results=[]
  const authHeaders=realCookieHeader?{cookie:realCookieHeader}:{}
  const realCookieMap=parseCookiePairs(realCookieHeader)
  const forwardRoute=async route=>{
    const req=route.request()
    const headers={...(await req.allHeaders())}
    delete headers['host'];delete headers['content-length']
    if(isHttp&&headers['cookie']){
      headers['cookie']=ownedBrowser
        ?ownedBrowser.substituteCookies(headers['cookie'])
        :(realCookieMap.size?substitutePlaceholderCookies(headers['cookie'],realCookieMap):headers['cookie'])
    }
    const res=await attestedFetch(req.url(),{method:req.method(),headers,body:req.postDataBuffer()??undefined,signal:AbortSignal.timeout(30000)})
    const body=Buffer.from(await res.arrayBuffer())
    const outHeaders=Object.fromEntries(res.headers.entries())
    const rawSetCookies=res.headers.getSetCookie?.()??(outHeaders['set-cookie']?[outHeaders['set-cookie']]:[])
    if(rawSetCookies.length){
      outHeaders['set-cookie']=(isHttp
        ?(ownedBrowser?ownedBrowser.maskSetCookies(rawSetCookies):(realCookieMap.size?maskSetCookieHeaders(rawSetCookies,realCookieMap):rawSetCookies))
        :rawSetCookies).join('\n')
    }
    return {status:res.status,headers:outHeaders,body,json:()=>JSON.parse(body.toString('utf8'))}
  }
  let primaryError=null
  try {for(const mode of ['post','ack','quota','corrupt']) {
    let context,page,held,oldClaim,oldRecord,heldRoute,heldBody,latePostStatus,errors=0
    const policy=workspacePolicy({origin,project:values.project}),network=[],pendingAppends=new Set()
    const stage=async value=>writeOutput(`pending-${mode}-stage.json`,JSON.stringify({stage:value,network},null,2),{overwrite:true})
    const base=origin+'/'
    try {
    context=await browser.newContext({viewport:{width:1100,height:900},storageState})
    // The reloaded page reconnects by itself; holding its metadata read delays that until departure is qualified.
    let metaGate
    await context.route(`${origin}/api/meta`,async route=>{await metaGate;await route.continue()})
    await context.route(`${origin}/api/workspaces`,async route=>{
      const req=route.request();if(req.method()!=='POST')return route.continue()
      const body=req.postDataJSON()
      assert(policy.allows('POST','/api/workspaces',body))
      const entry={method:'POST',path:'/api/workspaces',requestId:body.requestId}
      network.push(entry)
      const hold=network.length===2
      if(hold){
        oldClaim=body.requestId;heldRoute=route;heldBody=body
        if(mode==='post'){held=true;return}
      }
      const response=await forwardRoute(route);assert.equal(response.status,201)
      entry.workspaceId=policy.admit(body,response.json(),req.url())
      if(hold){oldRecord=entry.workspaceId;held=true;return}
      await route.fulfill({status:response.status,headers:response.headers,body:response.body})
    })
    page=await context.newPage();page.setDefaultTimeout(20000)
    page.on('response',response=>{
      const req=response.request()
      if(req.method()!=='POST'||response.status()!==204)return
      const entry=network.find(row=>row.workspaceId&&response.url()===`${origin}/api/workspaces/${row.workspaceId}/creation/release`)
      if(entry&&req.postDataJSON().requestId===entry.requestId)entry.adopted=true
    })
    const error=message=>{
      if(errors++<64){
        const task=appendOutput(`pending-${mode}-errors.log`,`${String(message).slice(0,512)}\n`).catch(()=>{})
        pendingAppends.add(task)
        task.then(()=>pendingAppends.delete(task))
      }
    }
    page.on('pageerror',error);page.on('console',message=>{if(message.type()==='error')error(message.text())})
    const KEY='codenomad.rune.alpha.client-state.v1',PROOF='codenomad.fixture.rune.pending.v1'
    await page.addInitScript(({KEY,PROOF,corrupt})=>{
      const original=Storage.prototype.setItem,fetch0=fetch,doc=crypto.randomUUID()
      globalThis.__pendingQuota=false
      const report=(kind,extra={})=>{try{const rows=JSON.parse(sessionStorage.getItem(PROOF)||'[]');rows.push({doc,kind,...extra});original.call(sessionStorage,PROOF,JSON.stringify(rows.slice(-128)))}catch{}}
      Storage.prototype.setItem=function(key,value){if(this===sessionStorage&&(key===KEY||key==='codenomad.rune.alpha.records-released')){if(globalThis.__pendingQuota){report('quota');throw new DOMException('fixture quota','QuotaExceededError')}report(key===KEY?'snapshot':'marker')}return original.call(this,key,value)}
      globalThis.fetch=function(input,init){const url=new URL(typeof input==='string'?input:input.url,location.href);if(url.pathname==='/api/workspaces/creation/cancel')report('cancel',{base:url.origin,method:init?.method,redirect:init?.redirect,keepalive:init?.keepalive,credentials:init?.credentials,body:JSON.parse(init?.body??'{}')});return fetch0.apply(this,arguments)}
      addEventListener('pagehide',event=>report('pagehide',{persisted:event.persisted}))
      if(corrupt)original.call(sessionStorage,KEY,'{invalid-fixture')
    },{KEY,PROOF,corrupt:mode==='corrupt'})
    const mirror=()=>page.locator('[data-rune-a11y]'),button=name=>mirror().getByRole('button',{name,exact:true})
    const press=async locator=>{await locator.waitFor({state:'attached'});for(const end=Date.now()+20000;await locator.evaluate(el=>el.disabled||el.getAttribute('aria-disabled')==='true');){assert(Date.now()<end,'control disabled');await page.waitForTimeout(20)}await locator.click({force:true})}
    const boot=()=>page.waitForFunction(()=>globalThis.__codenomadRuneBoot?.state==='ready',undefined,{timeout:60000})
    const inventory=async()=>{const r=await attestedFetch(`${origin}/api/workspaces`,{headers:authHeaders,signal:AbortSignal.timeout(15000)});assert(r.ok);return (await r.json()).map(row=>row.id)}
      await stage('boot');await page.goto(base+'?locale=fr',{waitUntil:'domcontentloaded',timeout:60000});await boot()
      await stage('connect')
      await openTypedProject(page,m,values.project,press);await button(m['window.menu.leftPanel']).waitFor()
      await stage('first-opened');await press(button(m['instanceTabs.new.ariaLabel']))
      if(mode!=='corrupt')await page.waitForFunction(key=>{try{return JSON.parse(sessionStorage.getItem(key)).session.tabs.length===2}catch{return false}},KEY)
      await openTypedProject(page,m,values.project,press)
      for(const end=Date.now()+20000;!held;){assert(Date.now()<end,'creation not held');await page.waitForTimeout(20)}
      const before=await inventory();assert.equal(before.length,mode==='post'?1:2)
      assert.deepEqual(new Set(before),policy.workspaces)
      if(mode==='quota')await page.evaluate(()=>globalThis.__pendingQuota=true)
      const reconnect=Promise.withResolvers();metaGate=reconnect.promise
      await stage('reload-held');await page.reload({waitUntil:'domcontentloaded'});await boot();await stage('reloaded')
      if(mode==='post'){
        const late=await attestedFetch(`${origin}/api/workspaces`,{method:'POST',headers:{'content-type':'application/json',...authHeaders},body:JSON.stringify(heldBody),signal:AbortSignal.timeout(15000)})
        latePostStatus=late.status;assert.equal(latePostStatus,400,'early cancellation fences the delayed exact POST')
      }
      await heldRoute.abort().catch(()=>{})
      let after;for(const end=Date.now()+5000;;){after=await inventory();if(!after.includes(oldRecord)&&after.length===(['quota','corrupt'].includes(mode)?1:0))break;assert(Date.now()<end,'departure cleanup inventory');await page.waitForTimeout(30)}
      if(after.length)assert.deepEqual(after,[network[0].workspaceId],'failed storage must retain the adopted occurrence')
      const proof=await page.evaluate(key=>JSON.parse(sessionStorage.getItem(key)||'[]'),PROOF)
      const cancel=proof.find(e=>e.kind==='cancel'&&e.body.requestId===oldClaim)
      assert(cancel&&cancel.keepalive===true&&cancel.credentials==='same-origin'&&cancel.base===origin&&cancel.method==='POST'&&cancel.redirect==='error','exact original claim requires captured-origin authenticated keepalive')
      assert.deepEqual(cancel.body,{requestId:oldClaim})
      const departure=proof.findIndex(e=>e.kind==='pagehide'&&!e.persisted&&e.doc===cancel.doc),cancelAt=proof.indexOf(cancel)
      assert(departure>=0&&cancelAt>departure)
      const closing=proof.slice(departure,cancelAt).filter(e=>e.doc===cancel.doc)
      if(mode==='corrupt'){
        assert(!closing.some(e=>['snapshot','marker'].includes(e.kind)))
        assert.equal(await page.evaluate(key=>sessionStorage.getItem(key),KEY),'{invalid-fixture')
      }else if(mode==='quota')assert(closing.some(e=>e.kind==='quota')&&!closing.some(e=>e.kind==='marker'))
      else {
        const saved=closing.findIndex(e=>e.kind==='snapshot')
        assert(saved>0&&closing.findIndex(e=>e.kind==='marker')>saved,'snapshot precedes release marker and cancellation')
      }
      // Reconnect only after the authoritative inventory has qualified departure.
      reconnect.resolve()
      await openTypedProject(page,m,values.project,press);await button(m['window.menu.leftPanel']).waitFor()
      // The inactive project also reopens unless the saved window was corrupt.
      const expected=mode==='corrupt'?1:2
      const tabs=mirror().getByRole('tablist',{name:m['instanceShell.rightPanel.customize.tabs'],exact:true})
        .getByRole('tab',{name:path.basename(values.project),exact:true})
      await tabs.nth(expected-1).and(page.locator('[aria-selected=true]')).waitFor()
      for(const end=Date.now()+20000;network.slice(2).filter(row=>row.adopted).length<expected;){
        assert(Date.now()<end,'restored creations must be adopted by their exact claims')
        await page.waitForTimeout(20)
      }
      const successors=network.slice(2).map(row=>row.workspaceId)
      assert.equal(new Set(network.map(row=>row.requestId)).size,network.length,'every opening owns a distinct claim')
      assert.equal(successors.length,expected)
      assert.equal(new Set(successors).size,expected)
      assert(successors.every(id=>!before.includes(id)))
      assert.equal(await tabs.count(),expected)
      if(mode!=='corrupt')await page.waitForFunction(({key,project,ids})=>{
        const {tabs,activeTabIndex}=JSON.parse(sessionStorage.getItem(key)).session
        return activeTabIndex===1&&tabs.length===ids.length&&tabs.every(tab=>tab.folder===project)&&
          ids.every(id=>tabs.some(tab=>tab.workspaceId===id))
      },{key:KEY,project:values.project,ids:successors})
      const current=(await inventory()).filter(id=>!before.includes(id))
      assert.deepEqual(current.sort(),[...successors].sort(),'old claim preserves every new occurrence')
      results.push({mode,before:before.length,after:after.length,successors,successorProtected:true,oldClaimDispatched:true,receiptUnavailableAtDeparture:true,departedDocumentReceiptDelivered:false,latePostStatus,proof,network})
    }catch(error){primaryError??=error;if(page)await writeOutput(`pending-${mode}-failure.yml`,await page.locator('body').ariaSnapshot().catch(()=>'')).catch(()=>{});await stage(String(error)).catch(()=>{});throw error}finally {
      let modeCleanupError=null
      if(context){try{await context.close()}catch(closeError){recordCleanupError?.(`pending-open ${mode} context.close`,closeError);modeCleanupError??=closeError}}
      while(pendingAppends.size){await Promise.allSettled([...pendingAppends])}
      for(const id of policy.workspaces){
        try{const r=await attestedFetch(`${origin}/api/workspaces/${id}`,{method:'DELETE',headers:authHeaders,signal:AbortSignal.timeout(15000)});assert(r.ok)}catch(deleteError){
          recordCleanupError?.(`pending-open ${mode} workspace delete ${id}`,deleteError)
          modeCleanupError??=deleteError
        }
      }
      if(!primaryError&&modeCleanupError)throw modeCleanupError
    }
  }}catch(error){primaryError=error;throw error}finally{
    try{await writeOutput('pending-open-proof.json',JSON.stringify(results,null,2))}catch(writeError){
      recordCleanupError?.('pending-open proof write',writeError)
      if(!primaryError)throw writeError
    }
  }
  console.log(JSON.stringify({pendingBrowser:true,cases:results.length,success:true}))
}
