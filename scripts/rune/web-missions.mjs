import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {writeFile} from 'node:fs/promises'
import {actorWindow,assertActorActivity} from './web-mission-activity.mjs'
import {checkLifecycle,lifecycleFixture} from './web-mission-lifecycle.mjs'

const digest=rows=>createHash('sha256').update(`[${rows.join(',')}]`,'utf16le').digest('base64url')
const summary=(id,title,revision)=>JSON.stringify({
  id,title,objective:`Objectif ${title} 🦀`,status:id.startsWith('row-')?'completed':'active',coordinatorSessionId:'ses_existing',
  actorCount:1,taskCount:id==='gamma'?52:0,updatedAt:revision,revision,
})
const initial=[summary('alpha','Alpha 🦀',1),...Array.from({length:49},(_,i)=>summary(`row-${i}`,`Suite ${i}`,1)),summary('beta','Bêta',1)]
const revised=[summary('alpha','Alpha révisée 🦀',2),...initial.slice(1,50),summary('gamma','Gamma',2)]
const cleanup=JSON.stringify({
  missionID:'old',deletionID:'cleanup',requestID:'request',expectedRevision:1,
  deleteManagedSessions:false,objective:'Nettoyage vérifié',createdAt:1,removed:0,retained:1,pending:0,reasons:[],documentPending:true,
})
const tasks=Array.from({length:52},(_,order)=>({
  id:`tsk-${order}`,key:`task-${order}`,title:order===0?'Vérifier la fiche 🦀':order===50?'Tâche suivante':'Étape '+order,
  ...(order===0?{actorSessionId:'ses_actor'}:{}),
  status:order===50?'needs-input':'ready',blockedBy:order===50?['task-0']:[],role:'specialist',
  order,createdAt:1,updatedAt:1,dependents:order===0?1:0,reportCount:0,outstandingExecution:false,
}))
const taskOrder=digest(tasks.map(task=>JSON.stringify(task.key)))
const taskMarks=tasks.map(({id,key,status,updatedAt,actorSessionId})=>JSON.stringify({id,key,status,updatedAt,actorSessionId}))
const attention={counts:{notifications:0,blocked:1,failed:0,recovery:0},omitted:1,sequence:digest(['"task-50"'])}
const taskPage=(offset,end)=>({order:taskOrder,offset,end,total:tasks.length,counts:{ready:51,'needs-input':1},reports:0,attention})
const descriptor={digest:digest([]),characters:2,total:0,array:true}

export function missionsFixture({page,messages,artifact,project,getMeta}){
  let summaries=initial, corrupt=false, held, gammaRevision=6
  const reads=[]
  const lifecycle=lifecycleFixture()
  async function hold(source,offset,trigger){
    const gate=Promise.withResolvers(), arrived=Promise.withResolvers(), delivered=Promise.withResolvers()
    held={source,offset,gate,arrived,delivered}
    await trigger()
    const timer=setTimeout(()=>arrived.reject(new Error(`Missing ${source} window at ${offset}`)),20000)
    try{await arrived.promise}finally{clearTimeout(timer)}
  }
  function release(){
    const pending=held
    held=null
    pending?.gate.resolve()
    return pending?.delivered.promise
  }
  async function respond(route,source,offset,json){
    const pending=held?.source===source&&held.offset===offset?held:null
    if(pending){pending.arrived.resolve();await pending.gate.promise}
    try{await route.fulfill({json})}
    catch(error){if(!pending)throw error} // The panel can abort a held fetch upon hiding.
    finally{pending?.delivered.resolve()}
  }
  async function route(route,path){
    if(path==='/api/meta'){
      const response=await getMeta()
      assert.equal(response.status,200)
      const meta=await response.json()
      await route.fulfill({json:{...meta,capabilities:[...new Set([...(meta.capabilities??[]),'missions'])]}})
      return true
    }
    if(path.endsWith('/missions/gamma/control')){
      await lifecycle.reply(route,gammaRevision,value=>{gammaRevision=value})
      return true
    }
    if(!path.endsWith('/missions/panel-page'))return false
    const request=route.request().postDataJSON()
    if(request.field==='control'){
      const rows=lifecycle.rows(request.part).map(row=>JSON.stringify(row))
      const {offset,order}=request.window
      const selected=rows.slice(offset,offset+50), actual=digest(rows)
      assert(!order||order===actual)
      await route.fulfill({json:{available:true,version:1,projectID:'fixture-project',source:'mission',missionID:'gamma',
        revision:gammaRevision,field:'control',part:request.part,discardedEvents:0,controlUnavailable:false,
        notificationUnavailable:false,cleanupUnavailable:false,window:{order:actual,offset,end:offset+selected.length,total:rows.length},
        page:{digest:digest(selected),total:selected.length,pieces:selected.map((text,index)=>({index,offset:0,characters:text.length,text}))},
      }})
      return true
    }
    if(['mission','tasks','activity'].includes(request.source)){
      const task=request.task
      const missionID=request.missionID??task.missionID
      const offset=task?.offset??0
      reads.push({path,source:request.source,missionID,offset,order:task?.order})
      const header={root:{
        version:1,id:missionID,projectID:'fixture-project',projectCanonical:'/fixture',title:`Fiche ${missionID}`,
        excerpt:'Objectif de la fiche 🦀',template:'custom',status:'active',revision:gammaRevision,createdAt:1,updatedAt:1,
        coordinatorSessionId:'ses_existing',historyTruncated:false,bodies:{},
      },collections:{actors:descriptor,history:descriptor,reports:descriptor},
       tasks:{page:{...taskPage(0,50),attention:{...attention,keys:['task-50']}},pins:['tsk-51'],reportPins:[],version:taskOrder}}
      if(missionID!=='gamma'){
        header.tasks={page:{order:digest([]),offset:0,end:0,total:0,reports:0,counts:{}},pins:[],reportPins:[],version:digest([])}
      }else{
        const {runState,control}=lifecycle.header()
        header.root.runState=runState
        if(control)header.control=control
      }
      const live=request.source==='activity'
      const row=request.header?header:live?actorWindow(missionID,gammaRevision,taskOrder):
        task.attention===0?{taskPage:{...taskPage(0,0),attention:{...attention,offset:0,end:1}},tasks:[tasks[50]],reports:[]}:
        task.ids?{taskPage:taskPage(0,0),tasks:[tasks[51]],reports:[]}:
        {taskPage:taskPage(offset,Math.min(offset+50,tasks.length)),tasks:tasks.slice(offset,offset+50),reports:[]}
      if(task)assert.equal(task.order,taskOrder)
      // The first task response races a revision advance; the next header must join that revision.
      if(task?.offset===0&&gammaRevision===6)gammaRevision++
      const text=JSON.stringify(row)
      await respond(route,request.source,offset,{available:true,version:1,projectID:'fixture-project',source:request.source,missionID,revision:gammaRevision,
        ...(request.header?{header:true}:live?{phase:'observed',observedAt:Date.now()}:{}),
        discardedEvents:0,controlUnavailable:false,notificationUnavailable:false,cleanupUnavailable:false,
        page:{digest:digest([text]),total:1,pieces:[{index:0,offset:0,characters:text.length,text}]},
      })
      return true
    }
    const {source,window:{offset,order}}=request
    reads.push({path,source,offset,order})
    const rows=source==='summaries'?summaries:source==='task-marks'?taskMarks:[cleanup]
    const actualOrder=digest(rows)
    if(order&&order!==actualOrder){
      await route.fulfill({status:200,json:{available:false,reason:'changed'}})
      return true
    }
    const selected=rows.slice(offset,offset+50), hash=digest(selected)
    const json={available:true,version:1,projectID:'fixture-project',source,discardedEvents:0,
      controlUnavailable:false,notificationUnavailable:false,cleanupUnavailable:false,
      ...(source==='task-marks'?{missionID:'gamma',revision:gammaRevision,taskMarksThrough:1}:{}),
      ...(request.initial?{finishHighWater:0}:{}),
      window:{order:actualOrder,offset,end:offset+selected.length,total:rows.length},
      page:{digest:source==='summaries'&&corrupt?digest([]):hash,total:selected.length,
        pieces:selected.map((text,index)=>({index,offset:0,characters:text.length,text})),
      },
    }
    await respond(route,source,offset,json)
    return true
  }
  async function check(press){
    assert.equal(await page.evaluate(()=>globalThis.crypto.subtle),undefined)
    const tab=key=>messages[`instanceShell.rightPanel.tabs.${key}`]
    const retry=messages['missionsPanel.reader.retry']
    const refresh=messages['missions.control.refresh'], search=messages['missionsPanel.picker.search']
    const mirror=page.locator('[data-rune-a11y]')
    const missions=mirror.getByRole('region',{name:messages['missions.control.mapLabel'],exact:true})
    const tree=missions.getByRole('tree',{name:messages['missions.control.mapLabel'],exact:true})
    const row=name=>tree.getByRole('treeitem',{name,exact:true})
    // The pending cleanup has its own Retry.
    const cleanup=JSON.stringify(messages['missions.progress.cleanupHistory'])
    const retryDirectory=missions.getByRole('button',{name:retry,exact:true,disabled:false}).and(page.locator(`:not([aria-label=${cleanup}] *)`))
    const filter=async value=>{
      const input=page.locator('textarea:focus,input:focus')
      for(let i=0;i<72;i++){
        if(await input.count()&&await input.getAttribute('aria-label')===search){await input.fill(value);return}
        await page.keyboard.press('Tab')
        await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(resolve)))
      }
      assert.fail('Mission search must be reachable by keyboard')
    }
    const right=messages['window.menu.rightPanel']
    const toggle=mirror.getByRole('button',{name:right,exact:true})
    if(await toggle.getAttribute('aria-expanded')!=='true')await press(right)
    await mirror.getByRole('tab',{name:tab('missions'),exact:true}).waitFor()
    assert.equal(reads.length,0,'Status must not request Mission directory pages')
    await hold('summaries',50,()=>press(tab('missions'),'tab'))
    await row('Alpha 🦀').waitFor()
    await filter('Gamma')
    await row('Alpha 🦀').waitFor({state:'detached'})
    await page.waitForFunction(({search,help})=>{
      const id=document.activeElement?.getAttribute('aria-activedescendant')
      const field=id?document.getElementById(id):document.activeElement
      return field?.getAttribute('aria-label')===search&&field.getAttribute('aria-description')===help
    },{search,help:messages['missionsPanel.pages.searchLoaded']})
    assert.equal(await missions.getByText(messages['missionsPanel.picker.noMatch'],{exact:true}).count(),0)
    await missions.getByText('Nettoyage vérifié',{exact:true}).waitFor()
    await missions.getByText(messages['missions.cleanup.documentPending'],{exact:true}).waitFor()
    await release()
    await missions.getByText(messages['missionsPanel.picker.noMatch'],{exact:true}).waitFor()
    await filter('Bêta')
    await row('Bêta').waitFor()
    assert(!reads.some(read=>read.source==='mission'||read.source==='tasks'),'Directory discovery does not prefetch maps')
    await press('Bêta','treeitem')

    // A bad digest never overwrites the retained rows. Retry reads the same first window.
    summaries=revised
    corrupt=true
    await press(refresh)
    await retryDirectory.waitFor()
    await row('Bêta').waitFor()
    corrupt=false
    // Advance the directory between the two automatic windows.
    await hold('summaries',0,()=>press(retry,'button',retryDirectory))
    await row('Bêta').waitFor()
    summaries=[...revised.slice(0,50),summary('gamma','Gamma',3)]
    const changed=page.waitForResponse(response=>{
      if(!response.url().endsWith('/missions/panel-page'))return false
      const request=response.request().postDataJSON()
      return request.source==='summaries'&&request.window.order===digest(revised)
    })
    await release()
    const reply=await changed
    assert.equal((await reply.json()).reason,'changed')
    await row('Bêta').waitFor()
    await row('Bêta').waitFor({state:'detached'})
    assert.deepEqual(reads.filter(r=>r.source==='summaries').slice(-3).map(r=>[r.offset,r.order]),[
      [50,digest(revised)],[0,undefined],[50,digest(summaries)],
    ])
    await filter('Gamma')
    await row('Gamma').waitFor()
    await hold('tasks',50,()=>press('Gamma','treeitem'))
    await tree.getByRole('treeitem',{name:'Gamma',exact:true,selected:true}).waitFor()
    const expand=messages['missionsPanel.row.expanderAriaLabel'].replace('{action}',messages['missionsPanel.row.expand']).replace('{title}','Gamma')
    const disclosure=tree.getByRole('button',{name:expand,exact:true,expanded:false}).or(
      tree.getByRole('button',{name:messages['sessionList.expand.withChildActivity'].replace('{action}',expand)
        .replace('{activity}',messages['missionsPanel.row.childActivity.input']),exact:true,expanded:false}))
    await press(expand,'button',disclosure)
    await press(messages['missionsPanel.overview'])
    const overview=mirror.getByRole('region',{name:messages['missions.control.overview'],exact:true})
      .filter({has:page.getByRole('heading',{name:messages['missions.control.overview'],exact:true})})
    await overview.getByRole('button',{name:/^Fiche gamma · /}).waitFor()
    assert.equal(await overview.getByRole('button',{name:/^Fiche beta · /}).count(),0)
    await press(messages['missions.control.reader.close'])
    await assertActorActivity(page,row(tasks[0].title),messages)
    assert.equal(reads.filter(read=>read.source==='mission'&&read.missionID==='gamma').length,2)
    const pinned=row('Étape 51'), next=row('Tâche suivante')
    // The tree spans all tasks. The browser also clips rows to the scrollport below the toolbar.
    const visibility=target=>target.evaluateAll(nodes=>new Promise(resolve=>{
      if(!nodes.length)return resolve([])
      const observer=new IntersectionObserver(entries=>{
        observer.disconnect()
        resolve(entries.map(({target,boundingClientRect:{width,height},intersectionRatio})=>
          target.isConnected&&width>0&&height>0?intersectionRatio:null))
      })
      for(const node of nodes)observer.observe(node)
    }))
    await pinned.waitFor({state:'attached'})
    assert.deepEqual(await visibility(pinned),[0],'The pinned task must start wholly outside the scrollport')
    const box=await row(tasks[0].title).boundingBox()
    const scrollTail=async(target,expected)=>{
      await page.mouse.move(box.x+box.width/2,box.y+box.height/2)
      for(let step=0;step<12;step++){
        const ratios=await visibility(target)
        if(ratios.length===expected&&ratios.every(ratio=>ratio===1))return
        await page.mouse.wheel(0,700)
        // The scroll-only accessibility mirror commits after the 150 ms settling interval.
        await page.waitForTimeout(200)
      }
      assert.deepEqual(await visibility(target),Array(expected).fill(1),'Scrolling must fully reveal the requested tasks')
    }
    await scrollTail(pinned,1)
    assert.equal(await next.count(),0)
    const detail=tree.getByRole('region',{name:messages['missions.control.overview'],exact:true})
    const attentionLabel=messages['missionsPanel.tasks.attention.one'].replace('{count}','1')
    const attentionAction=detail.getByRole('button',{name:attentionLabel,exact:true})
    await attentionAction.waitFor()
    await release()
    await next.waitFor({state:'attached'})
    await scrollTail(pinned.or(next),2)
    await attentionAction.waitFor({state:'detached'})
    assert.equal(await next.count(),1,'The next task appears once on the numbered page')
    assert.equal(await pinned.count(),1,'A pinned task is reconciled into its numbered window')
    await checkLifecycle(page,messages,lifecycle.calls)
    await page.waitForFunction(folder=>{
      const raw=sessionStorage.getItem('codenomad.rune.alpha.client-state.v1')
      const current=raw&&JSON.parse(raw).session.tabs.find(tab=>tab.folder===folder)
      return current?.viewState?.rightPanelTab==='missions'&&current.viewState.missions?.selected==='gamma'
    },project)

    // Deliver a superseded response after the switch; it must not publish on return.
    summaries=[summary('stale','Résultat périmé',4)]
    await hold('summaries',0,()=>press(refresh))
    await press(tab('status'),'tab')
    await row('Gamma').waitFor({state:'detached'})
    summaries=[summary('alpha','Alpha à jour 🦀',5),...revised.slice(1)]
    await release()
    await press(tab('missions'),'tab')
    await row('Gamma').waitFor()
    await filter('Alpha')
    await row('Alpha à jour 🦀').waitFor()
    await row('Gamma').waitFor({state:'detached'})
    await filter('')
    await row('Gamma').waitFor()
    assert.equal(await row('Résultat périmé').count(),0)
    await writeFile(`${artifact}.aria.yml`,await page.locator('body').ariaSnapshot())
    await page.screenshot({path:`${artifact}.png`})
    await writeFile(`${artifact}.json`,JSON.stringify({webCrypto:false,reads},null,2))
    await press(tab('status'),'tab')
  }
  return {route,check,release}
}
