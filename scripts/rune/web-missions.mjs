import assert from 'node:assert/strict'
import {writeFile} from 'node:fs/promises'
import {checkLifecycle,lifecycleFixture} from './web-mission-lifecycle.mjs'

const summary=(id,title,revision)=>({
  id,parentID:null,title,excerpt:`Objectif ${title} 🦀`,status:id.startsWith('row-')?'completed':'running',
  scheduled:false,open:!id.startsWith('row-'),lastOutcome:null,passes:1,steps:id==='gamma'?52:0,
  sessionID:'ses_existing',updatedAt:revision,revision,
})
const initial=[summary('alpha','Alpha 🦀',1),...Array.from({length:49},(_,i)=>summary(`row-${i}`,`Suite ${i}`,1)),summary('beta','Bêta',1)]
const revised=[summary('alpha','Alpha révisée 🦀',2),...initial.slice(1,50),summary('gamma','Gamma',2)]
const tasks=Array.from({length:52},(_,order)=>({
  id:`tsk-${order}`,key:`task-${order}`,kind:'task',
  title:order===0?'Vérifier la fiche 🦀':order===50?'Tâche suivante':'Étape '+order,
  ...(order===0?{sessionID:'ses_actor'}:{}),
  status:order===50?'blocked':'ready',blockedBy:order===50?['task-0']:[],role:'specialist',
  createdAt:1,updatedAt:1,texts:{},results:[],
}))
const objective='Objectif complet de la fiche 🦀'
export function missionsFixture({page,messages,artifact,project,getMeta}){
  let summaries=initial, failing=false, changing=false, held, gammaRevision=6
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
    // The first step's conversation asks a question; its Mission shows it before it is opened.
    const pending=path.match(/\/session\/ses_actor\/(permission|form)$/)?.[1]
    if(pending){
      await route.fulfill({json:{data:pending==='permission'?[]:[{id:'form-actor',sessionID:'ses_actor',title:'Question de la fiche',
        fields:[{key:'choix',type:'string',title:'Choix'}]}]}})
      return true
    }
    if(path.endsWith('/missions/gamma/control')){
      await lifecycle.reply(route,gammaRevision,value=>{gammaRevision=value})
      return true
    }
    if(path.endsWith('/missions/v3/summaries')){
      reads.push({path,source:'summaries'})
      if(failing)await route.fulfill({status:500,json:{error:'fixture refusal'}})
      else if(changing){
        changing=false
        await route.fulfill({status:409,json:{error:'The Missions keep changing'}})
      }else await respond(route,'summaries',0,{projectID:'fixture-project',missions:summaries})
      return true
    }
    if(path.endsWith('/missions/v3/gamma/text')){
      reads.push({path,source:'text'})
      await route.fulfill({json:{revision:gammaRevision,content:objective}})
      return true
    }
    const missionID=path.match(/\/missions\/v3\/([^/]+)\/map$/)?.[1]
    if(!missionID)return false
    reads.push({path,source:'map',missionID})
    const {runState,control}=missionID==='gamma'?lifecycle.header():{runState:'running'}
    await route.fulfill({json:{projectID:'fixture-project',directory:'/fixture',mission:{
      id:missionID,parentID:null,title:`Fiche ${missionID}`,excerpt:'Objectif de la fiche 🦀',status:runState,
      scheduled:false,open:true,lastOutcome:null,sessionID:'ses_existing',revision:gammaRevision,updatedAt:1,
      template:'custom',projectCanonical:'/fixture',texts:missionID==='gamma'?{objective:objective.length}:{},schedules:[],control:control??null,
      plan:missionID==='gamma'?tasks:[],
    }}})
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
    const retryDirectory=missions.getByRole('button',{name:retry,exact:true,disabled:false})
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
    await press(tab('missions'),'tab')
    await row('Alpha 🦀').waitFor()
    await filter('Gamma')
    await row('Alpha 🦀').waitFor({state:'detached'})
    await missions.getByText(messages['missionsPanel.picker.noMatch'],{exact:true}).waitFor()
    await filter('Bêta')
    await row('Bêta').waitFor()
    await press('Bêta','treeitem')

    // A refused read never overwrites the retained rows.
    summaries=revised
    failing=true
    await press(refresh)
    await retryDirectory.waitFor()
    await row('Bêta').waitFor()
    failing=false
    // Missions that keep changing leave the rows until the panel reads again by itself.
    changing=true
    const changed=page.waitForResponse(response=>response.url().endsWith('/missions/v3/summaries')&&response.status()===409)
    await press(retry,'button',retryDirectory)
    await changed
    await row('Bêta').waitFor()
    await row('Bêta').waitFor({state:'detached'})
    await filter('Gamma')
    await row('Gamma').waitFor()
    await press('Gamma','treeitem')
    await tree.getByRole('treeitem',{name:'Gamma',exact:true,selected:true}).waitFor()
    const expand=messages['missionsPanel.row.expanderAriaLabel'].replace('{action}',messages['missionsPanel.row.expand']).replace('{title}','Gamma')
    const disclosure=tree.getByRole('button',{name:messages['sessionList.expand.withChildActivity'].replace('{action}',expand)
      .replace('{activity}',messages['missionsPanel.row.childActivity.input']),exact:true,expanded:false})
    await disclosure.waitFor()
    await press(expand,'button',disclosure)
    await press(messages['missionsPanel.overview'])
    const overview=mirror.getByRole('region',{name:messages['missions.control.overview'],exact:true})
      .filter({has:page.getByRole('heading',{name:messages['missions.control.overview'],exact:true})})
    await overview.getByRole('button',{name:/^Fiche gamma · /}).waitFor()
    assert.equal(await overview.getByRole('button',{name:/^Fiche beta · /}).count(),0)
    await overview.getByText(objective,{exact:true}).waitFor()
    await press(messages['missions.control.reader.close'])
    assert(reads.some(read=>read.missionID==='gamma'))
    const last=row('Étape 51'), next=row('Tâche suivante')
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
    await next.waitFor({state:'attached'})
    await scrollTail(next.or(last),2)
    assert.equal(await next.count(),1,'Every step of the plan appears once')
    // Reading the open Mission again keeps the place and the selection.
    const again=page.waitForResponse(response=>response.url().endsWith('/missions/v3/gamma/map'))
    await press(refresh)
    await again
    await page.waitForTimeout(500)
    assert.deepEqual(await visibility(next.or(last)),[1,1],'A new read must not move the list')
    await tree.getByRole('treeitem',{name:'Gamma',exact:true,selected:true}).waitFor({state:'attached'})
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
