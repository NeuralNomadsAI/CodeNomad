// Attach only to an explicitly supplied isolated loopback server. Never starts a server.
import assert from 'node:assert/strict'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {GITHUB_STARS_URL,githubStarsResponse,workspacePolicy} from './web-workspace-policy.mjs'
import {mobileClientHints} from './web-mobile.mjs'
import {mobileMoreActions, menuPrompt} from './web-paste.mjs'
import {missionsFixture} from './web-missions.mjs'
import {recordTouches} from './web-touch-trace.mjs'
import {checkGitImages, gitImageReadAllowed} from './web-git-images.mjs'
import {parseSmokeConfig, initSmokeSession} from './web-smoke/setup.mjs'
import {createConnectedControls} from './web-smoke/controls.mjs'
import {connectAndCheckMobile, selectInitialSessions} from './web-smoke/connected-flow.mjs'
import {runTouchHistory, runDesktopTimeline, runTabletTimeline} from './web-smoke/history-timeline.mjs'
import {runSyntheticScene, verifyAndMeasureScene, captureFailureArtifacts, writeSmokeReport} from './web-smoke/scenarios.mjs'

const root = fileURLToPath(new URL('../../', import.meta.url))
const {
  values,
  url,
  searchOnly,
  moreActionsOnly,
  recallScene,
  messages,
  out,
  rootReal,
  palette,
  assets,
} = await parseSmokeConfig(root)

const runtime = {
  outputAuthorized: false,
  outputRootReal: null,
  attestedFetch: null,
  ownedBrowser: null,
  browser: null,
}
const records = []
let primaryError = null
try {
  const {
    browser,
    browserStorageState,
    attestedFetch,
    cookieHeaderFor,
    fulfillWorkspaceCreation,
    onRestart,
    attestedGet,
    attestedPatch,
    android,
    sizes,
  } = await initSmokeSession({root, rootReal, out, url, values}, runtime)
  for (const [name, width, height, touch] of moreActionsOnly ? sizes.slice(0,1) : sizes) {
    const control=name==='phone-dpr1-control'
    if(searchOnly&&control)continue
    for (const colorScheme of control||searchOnly||moreActionsOnly?['light']:['light','dark']) {
      const context = await browser.newContext({viewport: {width, height}, deviceScaleFactor: 1, hasTouch: touch, isMobile: touch, colorScheme,
        ...(values.mobile?{...android,ignoreHTTPSErrors:true,...(control?{deviceScaleFactor:1}:{})}:{}),
        ...(values['storage-state'] ? {storageState: browserStorageState ?? values['storage-state']} : {})})
      const touches = touch ? [] : undefined
      const flushTouches = touch ? await recordTouches(context, touches) : async () => {}
      const page = await context.newPage()
      page.setDefaultTimeout(15000)
      if (values.mobile) await page.addInitScript(() => {
        window.Notification = class {
          static permission = 'default'
          static requestPermission() { throw Error('Unexpected system permission request in the mobile smoke') }
        }
      })
      const missions=values.missions?missionsFixture({page,messages,artifact:path.join(out,`missions-${colorScheme}`),project:values.project,
        getMeta:()=>attestedGet('/api/meta',context)}):null
      if(missions)await context.addInitScript(()=>Object.defineProperty(Crypto.prototype,'subtle',{value:undefined}))
      const errors = [], forbiddenRequests = [], routes=[], history=[], settlements=[], streamEvents=[], clientDiagnostics=[]
      let holdOlder
      let holdAnchor
      let holdPreview
      let measured, tabBar, lastPress
      const tap=(x,y,meta)=>{
        if(meta)lastPress={...meta,x,y,requestedAt:Date.now()}
        return page.touchscreen.tap(x,y)
      }
      const policy=values.connected?workspacePolicy({origin:url.origin,project:values.project,assets,missions:!!missions,smoke:true,
        historySearch:values['history-search'],browseFolder:true,mobilePreferences:values.mobile===true,pushStatus:values.mobile===true&&!recallScene,markerFilters:values.timeline,menuPrompt:moreActionsOnly?menuPrompt:undefined}):null
      let eventSource=0
      let releaseLinked
      const beforeLinked=values.mobile?new Promise(resolve=>{releaseLinked=resolve}):null
      const nextPage=values.mobile&&!recallScene?Promise.withResolvers():null
      const inventory=values.mobile?Promise.withResolvers():null
      let markLinked
      const linkedRequested=values.mobile?new Promise(resolve=>{markLinked=resolve}):null
      const failLinkedPage=values.mobile&&!recallScene&&!control&&colorScheme==='light'
      const linkedReads=[]
      let linkedContinuationRecovered
      let linkedAcrossSwitch
      let folderBrowse = false
      let holdRecall = false, releaseRecall, markRecall
      const recallHeld = new Promise(resolve => { markRecall = resolve })
      const recallGate = new Promise(resolve => { releaseRecall = resolve })
      let transcriptWhileRecallHeld = false
      page.on('response',async response=>{
        if(!values.connected)return
        const request=response.request(),pathname=new URL(response.url()).pathname
        if(pathname==='/api/events'&&response.status()===200&&request.resourceType()==='eventsource')eventSource++
        if(pathname.endsWith('/session-history/window')&&response.ok())history.push({input:request.postDataJSON(),body:await response.json().catch(()=>null)})
        if(/\/(?:storage\/instances\/[^/]+|instance\/api\/session\/[^/]+|session-history\/window)$/.test(pathname))
          settlements.push({at:performance.now(),path:pathname,status:response.status()})
      })
      page.on('requestfailed',request=>{
        if(values.connected)settlements.push({at:performance.now(),path:new URL(request.url()).pathname,error:request.failure()?.errorText})
      })
      page.on('pageerror', error => errors.push({name: error.name, message: error.message}))
      page.on('console', message=>{
        if(values['history-search']&&message.type()==='error'&&/panic|token|panicked/i.test(message.text()))errors.push({name:'Rune',message:message.text()})
        if(values.connected&&message.type()==='error'&&clientDiagnostics.length<64)
          clientDiagnostics.push({at:performance.now(),message:message.text().slice(0,256)})
      })
      // Connected scenes admit only their private creations; synthetic scenes refuse all API access.
      await context.route('**/*', async route => {
        const requested = new URL(route.request().url())
        const req=route.request(),p=requested.pathname
        if(values.connected&&req.method()==='GET'&&requested.href===GITHUB_STARS_URL)
          return route.fulfill(githubStarsResponse(url.origin,10))
        const protectedRoute=/^\/(api|workspaces)(?:\/|$)/.test(p)
        const json=values.connected&&await policy.synthetic(req)
        const allowed=policy?json||await policy.request(req,{allowApi:values.connected}):requested.origin===url.origin&&
          ['GET','HEAD'].includes(req.method())&&assets.has(p)
        if (!allowed) {
          forbiddenRequests.push({origin: requested.origin, path: requested.pathname})
          return route.abort('blockedbyclient')
        }
        if(protectedRoute){
          assert(routes.length<4000,'Protected browser request bound')
          const entry={at:performance.now(),method:req.method(),path:p,query:requested.search,cookie:true};routes.push(entry)
          if(json)return route.fulfill({json})
          if(req.method()==='POST'&&p==='/api/workspaces'){
            try{Object.assign(entry,await fulfillWorkspaceCreation(route,policy,context));return}
            catch{errors.push({name:'WorkspaceAdmission',message:'Private workspace response was refused before delivery'});return route.abort('blockedbyclient')}
          }
          if(missions&&await missions.route(route,p))return
        }
        if(values.mobile&&req.method()==='GET'&&p.endsWith('/worktrees')){
          markLinked()
          await beforeLinked
        }
        if(p.endsWith('/session-history/window')){
          const kind=req.postDataJSON()?.target?.kind
          if(holdOlder&&kind==='before'){
            const release=holdOlder;holdOlder=undefined
            await release
            return route.continue().catch(()=>{})
          }
          if(holdAnchor&&kind==='around'){
            const held=holdAnchor;holdAnchor=undefined
            await held.release.promise
            return route.continue().catch(()=>{})
          }
        }
        if(holdPreview&&p.endsWith('/session/ses_another/message/message-00000')){
          const held=holdPreview;holdPreview=undefined
          await held.promise
        }
        if(holdRecall&&req.method()==='GET'&&p.startsWith('/api/storage/instances/')){
          assert(typeof attestedFetch==='function','Attested fetch required for holdRecall')
          const headers={...(await req.allHeaders())}
          delete headers['host'];delete headers['content-length']
          const cookie=await cookieHeaderFor(context)
          if(cookie)headers['cookie']=cookie
          const res=await attestedFetch(req.url(),{method:req.method(),headers,signal:AbortSignal.timeout(15000)})
          const bytes=Buffer.from(await res.arrayBuffer())
          markRecall(res.status)
          await recallGate
          const outHeaders=Object.fromEntries(res.headers.entries())
          return moreActionsOnly&&res.ok
            ? route.fulfill({status:res.status,headers:outHeaders,json:{messageHistory:[menuPrompt],agentModelSelections:{}}})
            : route.fulfill({status:res.status,headers:outHeaders,body:bytes})
        }
        if(values.mobile&&req.method()==='GET'&&p.endsWith('/instance/api/session')){
          const cursor=requested.searchParams.get('cursor')
          const directory=requested.searchParams.get('directory')
          // A complete background inventory replaces both checkout lists, including their retry cursors.
          if(requested.searchParams.get('project')==='fixture_project'&&!requested.searchParams.has('search'))await inventory.promise
          // Only the main checkout omits directory on continuation. Keep its second row off-page during search.
          if(nextPage&&cursor&&directory===null)await nextPage.promise
          if(directory===path.join(path.dirname(values.project),'linked')){
            linkedReads.push(cursor)
            if(failLinkedPage&&cursor&&linkedReads.length===2)return route.fulfill({status:503})
          }
        }
        await route.continue()
      })
       if(values['git-images'])await context.route('**/api/workspaces/**', async route=>{
         const request=route.request()
         if(await gitImageReadAllowed(request,{origin:url.origin,project:values.project,workspaces:policy.workspaces})){
           const requested=new URL(request.url())
           routes.push({method:request.method(),path:requested.pathname,query:requested.search,cookie:true})
           await route.continue()
         }else await route.fallback()
       })
       const started = performance.now()
      try {
        let network
         if(values.mobile){
          const cdp=await mobileClientHints(page,browser)
          await cdp.send('Network.enable')
          cdp.on('Network.eventSourceMessageReceived',({requestId,eventName,data})=>{
            if(streamEvents.length>=512)return
            let envelope
            try{envelope=JSON.parse(data)}catch{return}
            streamEvents.push({at:performance.now(),requestId,eventName,type:envelope.type,
              status:envelope.status,reason:envelope.reason,native:envelope.event?.type,session:envelope.event?.data?.sessionID})
          })
          if(colorScheme==='dark'){
            network=cdp
            await cdp.send('Network.emulateNetworkConditions',{
              offline:false,latency:80,downloadThroughput:2_500_000,uploadThroughput:625_000,connectionType:'cellular4g',
            })
          }
        }
        await page.goto(url.href, {waitUntil: 'domcontentloaded', timeout: 60_000})
        await page.waitForFunction(() => ['ready', 'failed'].includes(globalThis.__codenomadRuneBoot?.state), undefined, {timeout: 60_000})
        assert.equal(await page.evaluate(() => globalThis.__codenomadRuneBoot.state), 'ready', 'Shared WASM app must initialize')
        await page.waitForFunction(() => document.querySelector('[data-rune-a11y] button'), undefined, {timeout: 30_000})
        const firstAccessibleMs = performance.now() - started
        if(network)await network.send('Network.emulateNetworkConditions',{offline:false,latency:0,downloadThroughput:-1,uploadThroughput:-1})
        assert.equal(await page.locator('html').getAttribute('lang'), values.locale)
        assert.equal(await page.locator('html').getAttribute('dir'), values.locale === 'he' ? 'rtl' : 'ltr')
        const viewportMeta = await page.locator('meta[name="viewport"]').getAttribute('content')
        assert(viewportMeta?.split(',').includes('viewport-fit=cover'), `App viewport must include viewport-fit=cover: ${viewportMeta}`)
        const gates = {
          setHoldOlder: promise => { holdOlder = promise },
          setHoldAnchor: held => { holdAnchor = held },
          setHoldPreview: held => { holdPreview = held },
          setHoldRecall: value => { holdRecall = value },
          recallHeld,
          linkedRequested,
          releaseLinked,
          nextPage,
          inventory,
          linkedReads,
          failLinkedPage,
        }
        if (values.connected) {
          if (values.mobile) {
            await page.waitForFunction(() =>
              ['web.handover.done', 'web.gpu.failed', 'web.handover.failed'].some(mark => performance.getEntriesByName(mark).length),
            )
          }
          const controls = createConnectedControls({
            page,
            messages,
            width,
            height,
            touch,
            mobile: values.mobile,
            tap,
            onPress: pressInfo => { lastPress = pressInfo },
          })
          const flow = await connectAndCheckMobile({
            page,
            context,
            values,
            messages,
            out,
            name,
            colorScheme,
            width,
            recallScene,
            searchOnly,
            controls,
            tap,
            attestedGet,
            routes,
            gates,
            flushTouches,
            forbiddenRequests,
            errors,
            touches,
          })
          folderBrowse = flow.folderBrowse
          tabBar = flow.tabBar
          linkedAcrossSwitch = flow.linkedAcrossSwitch
          linkedContinuationRecovered = flow.linkedContinuationRecovered
          if (flow.earlyRecord) {
            records.push(flow.earlyRecord)
            continue
          }
          await selectInitialSessions({page, values, messages, recallScene, controls, gates})
          inventory?.resolve()
          if (values['touch-history']) {
            await runTouchHistory({page, context, messages, history, controls, gates})
          }
          if (values.timeline && name === 'desktop') {
            await runDesktopTimeline({page, context, url, values, messages, width, height, routes, history, controls, gates, attestedPatch})
          }
          if (values.timeline && name === 'tablet') {
            await runTabletTimeline({page, context, url, values, messages, routes, attestedPatch})
          }
          if (missions) await missions.check(controls.press)
          if (values['git-images']) await checkGitImages(page, messages, controls.press, path.join(out, `git-images-${colorScheme}`))
          if (holdRecall) {
            transcriptWhileRecallHeld = true
            holdRecall = false
            releaseRecall()
          }
          if (recallScene) {
            assert(transcriptWhileRecallHeld && eventSource)
            const menu = moreActionsOnly ? await mobileMoreActions(page, messages, controls.press, values.project) : undefined
            assert.deepEqual(forbiddenRequests, [])
            assert.deepEqual(errors, [])
            records.push({name, colorScheme, transcriptWhileRecallHeld, menu, routes, history, pass: true})
            continue
          }
        } else {
          const {earlyRecord} = await runSyntheticScene({
            page,
            values,
            messages,
            out,
            name,
            colorScheme,
            width,
            height,
            touch,
            outputRootReal: runtime.outputRootReal,
            forbiddenRequests,
            errors,
          })
          if (earlyRecord) {
            records.push(earlyRecord)
            continue
          }
        }
        const {canvas} = await verifyAndMeasureScene({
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
          outputRootReal: runtime.outputRootReal,
          policy,
          routes,
          history,
          getEventSource: () => eventSource,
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
          setMeasured: value => { measured = value },
        })
        await flushTouches()
        records.push({
          name,
          colorScheme,
          width,
          height,
          emulatedTouch: touch,
          firstAccessibleMs,
          canvasBounds: canvas,
          routes,
          history,
          eventSource,
          tabBar,
          touches,
          ...measured,
          ...(values.mobile ? {requiredChecksPassed: true, knownGaps: []} : {pass: true}),
        })
      } catch (error) {
        primaryError = error
        await captureFailureArtifacts({
          page,
          out,
          name,
          colorScheme,
          outputAuthorized: runtime.outputAuthorized,
          outputRootReal: runtime.outputRootReal,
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
        })
        throw error
      } finally {
        missions?.release()
        releaseRecall()
        releaseLinked?.()
        nextPage?.resolve()
        inventory?.resolve()
        try {
          await context.close()
        } catch (closeError) {
          console.error(`Failed to close browser context: ${closeError.message}`)
          if (!primaryError) throw closeError
        }
      }
    }
  }
} catch (error) {
  if (!primaryError) primaryError = error
  throw error
} finally {
  await runtime.attestedFetch?.close().catch(() => {})
  try {
    if (runtime.ownedBrowser) await runtime.ownedBrowser.close()
    else if (runtime.browser) await runtime.browser.close()
  } catch (closeError) {
    console.error(`Failed to close browser: ${closeError.message}`)
    if (!primaryError) throw closeError
  }
  if (runtime.outputAuthorized && runtime.outputRootReal) {
    try {
      await writeSmokeReport({out, values, searchOnly, records, outputRootReal: runtime.outputRootReal})
    } catch (writeError) {
      console.error(`Failed to write smoke-report.json: ${writeError.message}`)
      if (!primaryError) throw writeError
    }
  }
}
console.log(`Rune web smoke evidence: ${out}`)
