// Real CodeNomad Rust + synthetic OpenCode; no native window or user profile.
import assert from 'node:assert/strict'
import {spawn,execFile} from 'node:child_process'
import {spawnFixtureChild,stopFixtureChild,fixtureChildPid} from '../../../scripts/native-fixture-guards.mjs'
import {RELAY_PLACEHOLDER_PASSWORD,createAttestedRelay,stripFixtureServerSecrets} from '../../../scripts/native-fixture-http.mjs'
import {promisify} from 'node:util'
import {lstat,mkdir,readFile,writeFile,rename,unlink,access,realpath} from 'node:fs/promises'
import {createHash,randomUUID} from 'node:crypto'
import path from 'node:path'
import {FixtureStore} from './fixture-store.mjs'
import {fixtureDatabase} from './fixture-database.mjs'
import {seedHistory,historyPreview} from './launcher-history.mjs'
import {responseFor,textStream} from './fixture-response.mjs'
import {privateEnvironment} from './private-profile.mjs'
import {controlsFixture} from './controls-fixture.mjs'
import {pendingOpenFixture} from './pending-open-fixture.mjs'
import {requireTestSupport,clientBinary,serverBinary} from './fixture-binaries.mjs'
import {webLiveFixture} from './web-live-fixture.mjs'
import {seedGitImages} from '../../../scripts/rune/web-git-images.mjs'
import {launchWeb} from './launcher-web.mjs'
import {launchRustFixture,rustOrigin,signInFixture} from './fixture-host.mjs'
import {fixtureEndpoint} from '../../../scripts/native-fixture-proof.mjs'
import {createFixtureRoot} from '../../../scripts/native-fixture-root.mjs'
import {assertWorktreeTestRoot} from '../../../scripts/rune/web-workspace-policy.mjs'
import {needsOwnedWindowsWorker} from './launcher-worker-guard.mjs'
const webMoreActions=process.argv.includes('--web-mobile-more-actions')
const webAndroid=process.argv.includes('--web-android'),webMobile=webAndroid||webMoreActions||process.argv.includes('--web-mobile')
const webMobileDrawers=process.argv.includes('--web-mobile-drawers')
const webKeyboard=process.argv.includes('--web-keyboard-viewport')
const webOutline=process.argv.includes('--web-outline-restore')
const webSubsessions=process.argv.includes('--web-subsessions')
const mobileSessionSearch=process.argv.includes('--mobile-session-search')
const historyReturnOnly=process.argv.includes('--history-return-only')
assert(!mobileSessionSearch||webMobile&&!webAndroid,'Session search isolation requires the Chromium mobile smoke')
assert(!historyReturnOnly || webMobile&&!webAndroid)
assert(!webMoreActions||!webAndroid&&!historyReturnOnly&&!process.argv.includes('--web-mobile'))
if(needsOwnedWindowsWorker(process.argv)||((webMobile||webKeyboard||webOutline||webMobileDrawers||webSubsessions)&&!process.argv.includes('--owned-mobile-worker'))){
  const worker=spawnFixtureChild(process.execPath,[...process.execArgv,...process.argv.slice(1),'--owned-mobile-worker'],{windowsHide:true,stdio:'inherit'})
  const closed=new Promise(resolve=>worker.once('close',resolve))
  const stop=()=>void stopFixtureChild(worker,closed).catch(error=>console.error(error.message))
  process.once('SIGINT',stop)
  process.once('SIGTERM',stop)
  const code=await closed
  process.exit(code??1)
}
const webMissions=process.argv.includes('--web-missions')
const webGitImages=process.argv.includes('--web-git-images')
const solid=webAndroid&&process.env.RUNE_ANDROID_SOLID_DIR
const compare=webAndroid&&process.env.RUNE_ANDROID_COMPARE
const probeGpu=webAndroid&&process.env.RUNE_ANDROID_GPU_PROBE==='only'
const sampleScroll=webAndroid&&process.env.RUNE_ANDROID_SAMPLE==='scroll'
const sameOriginPairing=process.argv.includes('--same-origin-pairing')
const webTouchHistory=process.argv.includes('--web-touch-history')
const webTimeline=process.argv.includes('--web-timeline')||webTouchHistory
const webSearch=process.argv.includes('--web-history-search')
assert(!sameOriginPairing || webMobile&&!webAndroid,'Same-origin control is only for the Chromium mobile smoke')
const webFileWrap=process.argv.includes('--web-file-wrap')
const webPending=process.argv.includes('--web-pending-open'),webRestore=process.argv.includes('--web-restore')||webPending||webFileWrap||webMobileDrawers||webOutline||webKeyboard,web=process.argv.includes('--web')||webRestore||webMobile||webMissions||webGitImages||webSubsessions||webTimeline||webSearch,root=path.resolve(import.meta.dirname,'../../..')
assert(!webFileWrap||(!webPending&&!webMobile),'File wrap uses the loopback Chromium restoration fixture')
assert(!webMobileDrawers||(!webPending&&!webFileWrap&&!webMobile&&!webOutline&&!webTimeline&&!webSearch&&!webKeyboard&&!process.argv.includes('--web-restore')),'Mobile drawers uses its own loopback Chromium fixture mode')
assert(!webKeyboard||(!webPending&&!webFileWrap&&!webMobile&&!webOutline&&!webTimeline&&!webSearch&&!webMobileDrawers&&!process.argv.includes('--web-restore')),'Keyboard viewport uses its own loopback Chromium fixture mode')
assert(!webMissions||!webRestore&&!webMobile)
assert(!webGitImages||!webRestore&&!webMobile&&!webMissions&&!webSearch)
assert(!webSubsessions||!webRestore&&!webMobile&&!webMissions&&!webGitImages)
if(!web)requireTestSupport()
const gitPanel=process.argv.includes('--git-panel'),gitOutput=gitPanel?process.env.RUNE_TEST_GIT_OUTPUT:undefined
const placeWorktree=process.argv.includes('--place-worktree'),moves=[]
const placementAmbiguous=process.argv.includes('--placement-ambiguity')
const placementBusy=process.argv.includes('--placement-busy')
const placement=placeWorktree?{mode:placementAmbiguous?'ambiguous':placementBusy?'busy':'normal',moves}:undefined
let placementProof
let activePlacementChecks=0,inFlightPlacements=0
let failedPlacementActivity=false
assert(!placeWorktree||gitPanel,'Placement uses the isolated Git panel fixture')
assert(!placementAmbiguous||placeWorktree,'Ambiguity requires placement mode')
assert(!placementBusy||placeWorktree&&!placementAmbiguous,'Busy refusal requires normal placement mode')
if(gitOutput)assert(path.isAbsolute(gitOutput),'Git fixture output must be absolute')
const restoreFileDrafts=process.argv.includes('--file-draft-restart')
const draftOutput=restoreFileDrafts?process.env.RUNE_TEST_FILES_OUTPUT:undefined
if(draftOutput)assert(path.isAbsolute(draftOutput),'Files fixture output must be absolute')
const here=path.resolve(import.meta.dirname,'..')
let output=draftOutput??gitOutput??(web?path.join(root,'target/rune-web-tests'):path.join(here,'fixture-profile'))
if(web&&!draftOutput&&!gitOutput){
  output=(await assertWorktreeTestRoot(root)).testsReal
}else if(draftOutput||gitOutput){
  const parent=path.dirname(output)
  const parentReal=await realpath(parent)
  output=path.join(parentReal,path.basename(output))
  const existing=await lstat(output).catch(error=>{if(error.code!=='ENOENT')throw error;return null})
  assert(!existing||(!existing.isSymbolicLink()&&existing.isDirectory()),`Fixture output root must be a real directory: ${output}`)
}
const run=`launcher-${randomUUID()}`
await mkdir(output,{recursive:true})
const profile=createFixtureRoot(path.join(output,run))
const database=fixtureDatabase(profile)
const browserOutput=path.join(output,run,'browser')
const project=path.join(profile,'projects','synthetic');await mkdir(project,{recursive:true})
if(webFileWrap)await writeFile(path.join(project,'wrap.txt'),'Workspace word wrap fixture: '+'wide source '.repeat(24)+'\n')
if(webMobileDrawers)await writeFile(path.join(project,'drawer-probe.txt'),'Mobile drawer fixture file\n')
const forbidden=path.join(profile,'forbidden');if(web)await mkdir(forbidden)
const ui=path.resolve(root,process.env.RUNE_WEB_DIR??'target/rune-web-connected')
const manifest=web?JSON.parse(await readFile(path.join(ui,'bundle-manifest.json'),'utf8')):null
if(web){assert.equal(manifest.generator,'scripts/rune/bundle-web.mjs');assert.equal(manifest.testSupport,false,'Connected qualification requires the default product bundle')}
const gitCount=Number(process.env.RUNE_TEST_GIT_COUNT??0)
const review=path.join(path.dirname(project),'review')
const gitBaseEnv=gitPanel||webGitImages||gitCount||((webMobile&&!webAndroid)||webSubsessions||webSearch||webMobileDrawers)?await privateEnvironment(profile):undefined
const gitEnv=gitPanel||webGitImages?gitBaseEnv:undefined
const git=async (...args)=>(await promisify(execFile)('git',['-C',project,...args],{windowsHide:true,env:gitEnv})).stdout
if(webGitImages)await seedGitImages(project,git)
if(gitPanel){
  assert(!gitCount,'Git panel uses real worktrees')
  await git('init','--quiet','-b','main')
  await git('config','user.name','Rune Fixture')
  await git('config','user.email','fixture@example.invalid')
  await writeFile(path.join(project,'git-panel.txt'),'git-panel initial\n')
  await git('add','--','git-panel.txt')
  await git('commit','--quiet','-m','Initial Git panel fixture')
  await git('worktree','add','--quiet','-b','review',review)
  await writeFile(path.join(project,'git-panel.txt'),'git-panel edited\n')
}
if(gitCount)await promisify(execFile)('git',['init','--quiet',project],{windowsHide:true,env:gitBaseEnv})
const linked=(webMobile&&!webAndroid||webSubsessions||webSearch||webMobileDrawers)?path.join(path.dirname(project),'linked'):null
if(linked){
  const hooks=path.join(profile,'empty-hooks')
  await mkdir(hooks)
  const git=(...args)=>promisify(execFile)('git',['-c',`core.hooksPath=${hooks}`,'-C',project,...args],{
    windowsHide:true,env:gitBaseEnv,
  })
   await git('init','--quiet',...(webSearch?['-b','history-fixture']:[]))
  await git('-c','user.name=Fixture','-c','user.email=fixture@invalid','commit','--quiet','--allow-empty','-m','synthetic')
   await git('worktree','add','--quiet',...(webSearch?['-b','history-linked']:['--detach']),linked,'HEAD')
}
const records=new Map(),stores=new Map(),streams=new Set(),requests=[]
const stats={created:0,prompts:0,lists:0}
const fixtureModel={id:'fixture',providerID:'fixture',name:'Fixture',limit:{context:100000,output:4096},cost:[],variants:[]}
const fixtureTokens={input:0,output:0,reasoning:0,cache:{read:0,write:0}}
const uncertain=process.argv.includes('--uncertain-create')
const withTools=process.argv.includes('--with-tools')
const controls=process.argv.includes('--controls')
const workspaceClaims=process.argv.includes('--workspace-claims')
const restoreState=process.argv.includes('--restore-state')
const pendingOpen=process.argv.includes('--pending-open')
const documentState=process.argv.includes('--document-state')
const filesState=process.argv.includes('--files-state')||documentState
assert(!gitPanel||(!web&&!controls&&!withTools&&!uncertain&&!workspaceClaims&&!restoreState&&!pendingOpen&&!filesState),'Git panel uses its own qualification mode')
assert(!filesState||(!web&&!controls&&!withTools&&!uncertain&&!workspaceClaims&&!restoreState&&!pendingOpen),'Files state uses its own qualification mode')
if(filesState){await mkdir(path.join(project,'src'));await writeFile(path.join(project,'initial.txt'),'initial');await writeFile(path.join(project,'src/initial.ts'),'initial')}
assert(!workspaceClaims||(!web&&!controls&&!withTools&&!uncertain),'Workspace claims use their own qualification mode')
assert(!restoreState||(!web&&!controls&&!withTools&&!uncertain&&!workspaceClaims),'Restore uses its own qualification mode')
assert(!restoreFileDrafts||restoreState,'File draft restart requires --restore-state')
if(restoreFileDrafts)await writeFile(path.join(project,'draft.txt'),'original')
const gates=new Map(),visibleProof=[],restoreStages=[],restorePrompts=[]
const filesStages=[],filesExpected=['reader-visible','create','rename','delete','collapsed','hidden','tabbed']
if(documentState)filesExpected.push('document-external','document-cancelled','document-race','document-conflict','document-saved')
const documentDraft='Rune saved · été 🦀\nsecond line',documentExternal='External change · 日本語',documentRace='Changed after confirmation'
const readerTexts=['initial','Reader visible · été 🦀\nsecond version','Reader hidden · 日本語\nthird version','Reader resumed · quatrième\nversion after suspension']
let filesChain=Promise.resolve(),filesProof
async function filesStage(ack) {
  assert.equal(ack.stage,filesExpected[filesStages.length]);filesStages.push(ack)
  switch(ack.stage){
    case 'reader-visible': await writeFile(path.join(project,'src/initial.ts'),readerTexts[1]);break
    case 'create': await writeFile(path.join(project,'new.txt'),'created');await writeFile(path.join(project,'src/nested.ts'),'nested');break
    case 'rename': await rename(path.join(project,'new.txt'),path.join(project,'renamed.txt'));break
    case 'delete': await unlink(path.join(project,'renamed.txt'));await unlink(path.join(project,'src/nested.ts'));break
    case 'collapsed': await writeFile(path.join(project,'src/collapsed.ts'),'collapsed');break
    case 'hidden': await writeFile(path.join(project,'hidden.txt'),'hidden');await writeFile(path.join(project,'src/initial.ts'),readerTexts[2]);break
    case 'tabbed': await writeFile(path.join(project,'tabbed.txt'),'tabbed');await writeFile(path.join(project,'src/initial.ts'),readerTexts[3]);break
    case 'document-external': await writeFile(path.join(project,'src/initial.ts'),documentExternal);break
    case 'document-cancelled': assert.equal(await readFile(path.join(project,'src/initial.ts'),'utf8'),documentExternal);break
    case 'document-race': await writeFile(path.join(project,'src/initial.ts'),documentRace);break
    case 'document-conflict': assert.equal(await readFile(path.join(project,'src/initial.ts'),'utf8'),documentRace);break
    case 'document-saved': assert.equal(await readFile(path.join(project,'src/initial.ts'),'utf8'),documentDraft);break
  }
  client.stdin.write(`${JSON.stringify({stage:ack.stage})}\n`)
}
let clientLog='',clientLines=''
let removeReview, reviewRemoved=false, allowReviewRemoval
const readerClosedBeforeRemoval=new Promise(resolve=>{allowReviewRemoval=resolve})
function visibleGate(turn,replyID) {
  return new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>{gates.delete(turn);reject(Error(`Missing visible streaming ACK for turn ${turn}`))},10000)
    gates.set(turn,{replyID,resolve:()=>{clearTimeout(timer);gates.delete(turn);resolve()},reject:()=>{clearTimeout(timer);gates.delete(turn);reject(Error('Launcher probe ended before visible streaming ACK'))}})
  })
}
function clientOutput(chunk) {
  clientLog=(clientLog+chunk).slice(-262144);process.stdout.write(chunk)
  clientLines+=chunk
  if(clientLines.length>65536){for(const gate of gates.values())gate.reject();clientLines='';return}
  for(let at;(at=clientLines.indexOf('\n'))>=0;){
    const line=clientLines.slice(0,at);clientLines=clientLines.slice(at+1)
    let ack;try{ack=JSON.parse(line)}catch{continue}
    if(gitPanel&&ack.type==='files-evacuation'){
      removeReview=(async()=>{
        const inventory=await http.get(`/api/workspaces/${encodeURIComponent(ack.workspace)}/worktrees`)
        assert(inventory.ok(),await inventory.text())
        const checkout=(await inventory.json()).worktrees.find(row=>path.resolve(row.directory)===review)
        assert(checkout&&checkout.slug!=='root')
        const response=await http.delete(`/api/workspaces/${encodeURIComponent(ack.workspace)}/worktrees/${encodeURIComponent(checkout.slug)}`)
        assert.equal(response.status(),204,await response.text())
        client.stdin.write('removed\n')
      })()
      removeReview.catch(error=>{console.error(error);client.kill()});continue
    }
    if(gitPanel&&ack.type==='files-reader-closed'){allowReviewRemoval();continue}
    if(placement&&ack.type==='worktree-placement-proof'){placementProof=ack;continue}
    if(filesState&&ack.type==='files-state-stage'){filesChain=filesChain.then(()=>filesStage(ack));filesChain.catch(error=>{console.error(error);client.kill()});continue}
    if(filesState&&ack.type==='files-state-proof'){filesProof=ack;continue}
    if(restoreState&&ack.type==='window-restore-stage'){restoreStages.push(ack);continue}
    if(restoreState&&ack.type==='window-restore-stream-visible'){visibleProof.push(ack);continue}
    if(controls&&ack.type==='controls-stopped'){control.onStopped();continue}
    if(ack.type!=='launcher-stream-visible')continue
    const gate=gates.get(ack.turn)
    if(!gate||ack.assistantMessageID!==gate.replyID||ack.phase!=='Streaming'||ack.afterTool!==withTools){for(const item of gates.values())item.reject();continue}
    visibleProof.push(ack);gate.resolve()
  }
}
function add(id,title,directory=project,count=0) {
  const row={id,title,projectID:linked||gitPanel?'fixture_project':'global',location:{directory},permissions:[{action:'*',resource:'*',effect:'deny'}],time:{created:1,busy:0,idle:1}}
  if(compare)Object.assign(row,{tokens:fixtureTokens,cost:0,agent:'build',model:{id:'fixture',providerID:'fixture'}})
  records.set(id,row)
  stores.set(id,new FixtureStore(count,compare?{agent:row.agent,model:row.model}:undefined))
  return row
}
// Insert a full ranked window before the current conversations. The history reader scans SQLite row IDs.
if(webSearch){
  const earlier=add('ses_linked','Earlier conversation',linked,16_384)
  stores.get(earlier.id).rows[0].content[0].text='Existing older result'
}
const existing=add('ses_existing','Existing history')
if(webSearch)existing.time.updated=Date.now()
if(webKeyboard)for(let i=0;i<36;i++)stores.get('ses_existing').append('assistant',`Keyboard passage ${i} — enough prose to wrap across narrow portrait viewports.`)
add('ses_another','Another session',webSearch?linked:gitPanel&&!placeWorktree?review:project)
if(webKeyboard)for(let i=0;i<36;i++)stores.get('ses_another').append('assistant',`Question passage ${i} — enough prose to wrap across narrow portrait viewports.`)
const outlineStep=seedHistory({stores,webTimeline,webTouchHistory,webOutline,webMobile,webAndroid,webSearch})
function changeOutline(){
  outlineStep.content.push({type:'tool',id:'delta',name:'outline-delta',state:{status:'completed',input:{},content:[]}})
  database.sync(records.get('ses_existing'),stores.get('ses_existing').rows)
}
if(gitPanel)for(let i=0;i<50;i++)stores.get('ses_another').append('assistant',`Reading position ${i}\n\nA second paragraph in the fixture.`)
if(placeWorktree){
  add('ses_child','Child session').parentID='ses_existing'
  add('ses_other_child','Unrelated child').parentID='ses_another'
  for(const row of records.values())row.projectID='fixture_project'
  for(let i=0;i<32;i++)stores.get('ses_existing').append('assistant',`Placement history ${i}`)
}
if(linked&&!webSearch){
  add('ses_linked','Linked checkout session',linked)
  add('ses_linked_next','Linked checkout next page',linked)
  stores.get('ses_linked_next').append('assistant','Linked checkout answer')
}
if(webSubsessions){
  const child=add('ses_child','Child subsession')
  child.parentID='ses_existing'
  stores.get('ses_child').append('user','Child prompt')
  stores.get('ses_child').append('assistant','Child subsession answer')
  const linkedChild=add('ses_linked_child','Linked child subsession',linked)
  linkedChild.parentID='ses_linked'
  stores.get('ses_linked_child').append('user','Linked child prompt')
  stores.get('ses_linked_child').append('assistant','Linked child answer')
}
const subsessionsCommand=webSubsessions?async(action,http)=>{
  if(action==='issue-pairing'){
    const issue=await http.post('/api/remote-control/pairings')
    assert.equal(issue.status(),200)
    return {url:(await issue.json()).url}
  }
  if(action==='emit-live-child'){
    const nowMs=Date.now()
    const row=add('ses_child_live','Live spawned subagent')
    row.parentID='ses_existing'
    row.time={created:nowMs,busy:0,idle:nowMs,updated:nowMs}
    stores.get('ses_child_live').append('user','Live subagent prompt')
    stores.get('ses_child_live').append('assistant','Live subagent answer')
    const event={id:randomUUID(),type:'session.created',created:nowMs,location:{directory:project},data:{sessionID:row.id,parentID:row.parentID,title:row.title,time:row.time,permissions:row.permissions}}
    for(const stream of streams)stream.write(`data: ${JSON.stringify(event)}\n\n`)
    return {id:row.id}
  }
  if(action==='rename-live-child'){
    const row=records.get('ses_child_live')
    assert(row,'Live child session must exist before rename')
    row.title='Live renamed subagent'
    const event={id:randomUUID(),type:'session.renamed',created:Date.now(),location:{directory:project},data:{sessionID:row.id,title:row.title}}
    for(const stream of streams)stream.write(`data: ${JSON.stringify(event)}\n\n`)
    return {id:row.id,title:row.title}
  }
  if(action==='stats'){
    return {lists:stats.lists,requests:[...requests]}
  }
  throw Error(`Unknown subsessions fixture command: ${action}`)
}:null
const mobile=webMobile?webLiveFixture({stores,project,streams,compare}):null
let keyboardPermissionSettled=false,keyboardFormSettled=false
if(withTools)stores.get('ses_existing').rows[1].content.push({type:'tool',id:'historical-read',name:'read',state:{status:'completed',input:{file:'synthetic.rs'},content:[{type:'text',text:'fn historical() {}'}]}})
const control=controls?controlsFixture({records,stores,streams,project,stats}):null
const backendPassword=randomUUID(),nativePassword=randomUUID()
function syncHistory(){
  for(const [id,record] of records)database.sync(record,stores.get(id).rows)
}
// The search archive is immutable. Write it before the first request.
if(webSearch)syncHistory()
const upstream=fixtureEndpoint(async(req,res)=>{
  try {
    const url=new URL(req.url,'http://127.0.0.1');requests.push(`${req.method} ${url.pathname}`)
    if(filesState||gitPanel)assert(!(url.pathname==='/api/session'&&req.method==='POST')&&!url.pathname.endsWith('/prompt'),'Read-only native session fixture')
    assert.equal(req.headers.authorization,`Basic ${Buffer.from(`opencode:${nativePassword}`).toString('base64')}`)
    let raw='';for await(const chunk of req){raw+=chunk;assert(raw.length<262144)}
    const json=data=>{res.setHeader('content-type','application/json');res.end(JSON.stringify(data))}
    if(!webSearch)syncHistory()
    if(url.pathname==='/api/experimental/space/write')return json(database.write(raw))
    if(url.pathname==='/api/config')return json([{type:'directory',path:project}])
    if(web){
      assert(!(url.pathname.endsWith('/interrupt')||url.pathname.endsWith('/prompt')&&!webAndroid&&!webMoreActions)&&
        !(url.pathname==='/api/session'&&req.method==='POST'),'Web fixture admits prompts only in the Android and mobile menu scenes')
      if(url.pathname==='/api/model')return json({location:{directory:url.searchParams.get('location[directory]')??project},data:compare?[fixtureModel]:webKeyboard?[{...fixtureModel,enabled:true}]:[]})
      if(url.pathname==='/api/command'&&webSearch)return json({location:{directory:project},data:[]})
      if(webKeyboard){
        const keyboardPermission={id:'permission-keyboard',sessionID:'ses_existing',action:'edit',
          resources:Array.from({length:12},(_,i)=>`/synthetic/keyboard-${i}.rs`),message:'Approve synthetic edit'}
        const keyboardForm={id:'form-keyboard',sessionID:'ses_another',title:'Synthetic keyboard question',
          fields:Array.from({length:8},(_,i)=>({key:`q${i}`,type:'string',title:`Question field ${i}`}))}
        if(req.method==='GET'&&url.pathname==='/api/session/ses_existing/permission')return json({data:keyboardPermissionSettled?[]:[keyboardPermission]})
        if(req.method==='GET'&&url.pathname==='/api/session/ses_existing/permission/permission-keyboard'){
          if(keyboardPermissionSettled){res.statusCode=404;return json({_tag:'PermissionNotFoundError',requestID:'permission-keyboard',message:'Permission is no longer pending for this session'})}
          return json({data:keyboardPermission})
        }
        if(req.method==='POST'&&url.pathname==='/api/session/ses_existing/permission/permission-keyboard/reply'){keyboardPermissionSettled=true;return json({data:{}})}
        if(req.method==='GET'&&url.pathname==='/api/session/ses_another/form')return json({data:keyboardFormSettled?[]:[keyboardForm]})
        if(req.method==='GET'&&url.pathname==='/api/session/ses_another/form/form-keyboard'){
          if(keyboardFormSettled){res.statusCode=404;return json({_tag:'FormNotFoundError',id:'form-keyboard',message:'Question is no longer pending for this session'})}
          return json({data:{...keyboardForm,state:{status:'pending'}}})
        }
        if(req.method==='DELETE'&&url.pathname==='/api/session/ses_another/form/form-keyboard'){keyboardFormSettled=true;return json({data:{}})}
      }
      if(/^\/api\/session\/[^/]+\/(permission|form)$/.test(url.pathname))return json({data:[]})
    }
    if(control&&await control.route(req,url,raw,json,res))return
    if(url.pathname==='/api/event') {
      if(mobile?.held){res.statusCode=503;return json({})}
      res.writeHead(200,{'content-type':'text/event-stream'});res.write(`data: ${JSON.stringify({id:randomUUID(),type:'server.connected',created:Date.now(),data:{}})}\n\n`)
      // Match OpenCode's idle heartbeat; only the explicit outage stops this fixture's stream.
      const heartbeat=setInterval(()=>res.write(': heartbeat\n\n'),15000).unref()
      streams.add(res)
      res.once('close',()=>{clearInterval(heartbeat);streams.delete(res)})
      return
    }
    if((webMobile||compare||webMobileDrawers)&&req.method==='GET'&&url.pathname==='/api/command')return json({data:[]})
    if(compare){
      if(url.pathname==='/api/session/active')return json({data:{}})
      if(url.pathname==='/api/project')return json([])
      if(url.pathname==='/api/provider')return json({data:[{id:'fixture',name:'Fixture'}]})
      if(url.pathname==='/api/model/default')return json({data:fixtureModel})
      if(url.pathname==='/api/agent')return json({data:[{id:'build',name:'Build',mode:'primary'},{id:'plan',name:'Plan',mode:'primary'}]})
      if(url.pathname==='/api/mcp')return json({location:{directory:project},data:[]})
      if(url.pathname==='/api/debug/location')return json([{directory:project}])
      if(url.pathname==='/api/form'||url.pathname==='/api/permission/request')return json({location:{directory:project},data:[]})
    }
    if(url.pathname==='/api/location'){
      if(gitPanel){
        const directory=url.searchParams.get('location[directory]')??project
        assert([project,review].some(owned=>path.resolve(directory)===owned))
        return json({directory,project:{id:'fixture_project',canonical:project,directory}})
      }
      const directory=url.searchParams.get('location[directory]')??project
      return json(gitCount||linked||webGitImages?{directory,project:{id:'fixture_project',canonical:project,directory}}:
        compare?{directory:project,project:{id:'global',canonical:project,directory:project}}:{data:{directory:project}})
    }
    if(linked&&url.pathname==='/api/worktree')return json([{directory:project},{directory:linked}])
    if(webGitImages&&url.pathname==='/api/worktree')return json([{directory:project}])
    if((linked||webGitImages)&&url.pathname==='/api/worktree/refresh'){res.writeHead(204);res.end();return}
    if(gitPanel&&url.pathname==='/api/worktree'&&req.method==='DELETE'){
      const body=JSON.parse(raw);assert.deepEqual(body,{projectID:'fixture_project',directory:review,force:false})
      // Hold physical removal (and its inventory announcement) until Rune acknowledges the move.
      await readerClosedBeforeRemoval
      await git('worktree','remove',review)
      reviewRemoved=true
      return json({})
    }
    if(gitPanel&&url.pathname==='/api/worktree')return json([{directory:project},...(!reviewRemoved?[{directory:review}]:[])])
    if(gitPanel&&url.pathname==='/api/worktree/refresh'&&req.method==='POST')return json({})
    if(gitPanel&&url.pathname==='/api/debug/location')return json([{directory:project},{directory:review}])
    if(gitPanel&&url.pathname==='/api/project')return json([{id:'fixture_project'}])
    if(gitPanel&&/^\/api\/experimental\/session\/[^/]+\/terminal$/.test(url.pathname))return json({data:[]})
    if(gitPanel&&['/api/pty','/api/shell'].includes(url.pathname))return json({data:[]})
    if(url.pathname==='/api/session/active'){
      if(gitPanel&&placementAmbiguous&&moves.length>=2&&!failedPlacementActivity&&url.searchParams.has('directory')){
        failedPlacementActivity=true
        res.statusCode=503
        return json({error:'Synthetic activity outage'})
      }
      return json({data:gitPanel&&placementBusy&&inFlightPlacements>0&&activePlacementChecks++===0?{ses_child:{}}:{}})
    }
    if(gitCount&&url.pathname==='/api/worktree')return json(Array.from({length:gitCount},(_,i)=>({directory:i?path.join(profile,`absent-checkout-${i}`):project})))
    if(url.pathname==='/api/session'&&req.method==='GET') {
      stats.lists++
      const cursor=url.searchParams.get('cursor')
      const parentID=url.searchParams.get('parentID')
      const childrenOnly=!cursor&&parentID&&parentID!=='null'
      const projectId=url.searchParams.get('project')
      const search=url.searchParams.get('search')?.toLowerCase()
      const matches=row=>(!projectId||row.projectID===projectId)&&(!search||row.title.toLowerCase().includes(search))
      if((gitPanel||linked)&&projectId==='fixture_project'){
        assert.equal(url.searchParams.get('directory'),null)
        const order=url.searchParams.get('order')
        if(order==='asc')assert.equal(url.searchParams.get('limit'),'100')
        else assert.equal(order,'desc')
        if(!childrenOnly)return json({data:[...records.values()].filter(matches),cursor:{}})
      }
      if(childrenOnly){
        return json({data:[...records.values()].filter(row=>row.parentID===parentID),cursor:{}})
      }
      const decodedCursor=cursor?JSON.parse(Buffer.from(cursor,'base64url')):null
      const directory=decodedCursor?decodedCursor.directory:url.searchParams.get('directory')
      assert(directory===project||linked&&directory===linked||gitPanel&&directory===review,'An ordinary page uses its own checkout')
      const rootsOnly=decodedCursor?Boolean(decodedCursor.rootsOnly):parentID==='null'
      let rows=[...records.values()].filter(row=>row.location.directory===directory&&(!rootsOnly||!row.parentID)&&matches(row))
      let next
      if(!cursor){
        assert.equal(url.searchParams.get('limit'),'200')
        if((webMobile||webMobileDrawers)&&search!==undefined)return json({data:rows,cursor:{}})
        if(rows.length>1)next=Buffer.from(JSON.stringify({directory,rootsOnly,anchor:{id:rows[0].id,time:1,direction:'next'}})).toString('base64url')
        rows=rows.slice(0,1)
      }else rows=rows.slice(1)
      return json({data:rows,cursor:next?{next}:{}})
    }
    if(url.pathname==='/api/session'&&req.method==='POST') {
      const body=JSON.parse(raw);assert.equal(body.location.directory,project)
      const created=add(`ses_created_${++stats.created}`,body.title??'')
      if(uncertain&&stats.created===1){res.statusCode=500;return json({error:'simulated response lost after creation'})}
      return json({data:created})
    }
    if(url.pathname==='/api/plugin')return json({location:{directory:url.searchParams.get('location[directory]')??project},data:[]})
    if(placeWorktree&&url.pathname==='/api/model')return json({data:[]})
    const instructionMatch=url.pathname.match(/^\/api\/experimental\/session\/([^/]+)\/instructions\/entries\/([a-z0-9._-]+)$/i)
    if(instructionMatch&&['PUT','DELETE'].includes(req.method)&&records.has(instructionMatch[1])){
      if(req.method==='PUT'){
        let body;try{body=JSON.parse(raw)}catch{res.statusCode=400;return json({error:'Invalid JSON body'})}
        if(!body||typeof body.value!=='string'||!body.value.length){res.statusCode=400;return json({error:'Invalid instruction value'})}
      }
      res.statusCode=204;res.end();return
    }
    const match=url.pathname.match(/^\/api\/session\/([^/]+)(?:\/(.*))?$/)
    if(match){
      const [,id,action]=match,record=records.get(id),store=stores.get(id);assert(record,'known fixture session')
      if(!action)return json({data:record})
      if(webSearch&&action.startsWith('message/'))return json(historyPreview(store,action))
      if(action==='message'){
        const ascending=url.searchParams.get('order')==='asc'
        const limit=Number(url.searchParams.get('limit'))
        const data=store.rows.slice(-limit)
        return json({data:compare&&!ascending?data.reverse():data,cursor:ascending?{next:'future-read-anchor'}:{}})
      }
      if(placeWorktree&&['permission','form'].includes(action))return json({data:[]})
      if(placeWorktree&&action==='move'){
        assert.equal(req.method,'POST')
        assert(['ses_existing','ses_child'].includes(id))
        const directory=JSON.parse(raw).directory
        moves.push(id)
        if(placementAmbiguous&&(id==='ses_child'||directory===project)){
          // Native has answered; verification finds the child and rollback did not move.
          return json({data:record})
        }
        assert.equal(directory,review)
        // OpenCode 2.4.2+ cascades Session.move to same-location descendants unless simulating partial failure.
        const fromDir=record.location.directory
        const targets=[record]
        if(!placementAmbiguous){
          const seen=new Set([id])
          for(let grew=true;grew;){
            grew=false
            for(const row of records.values()){
              if(!seen.has(row.id)&&row.location.directory===fromDir&&row.parentID&&seen.has(row.parentID)){
                seen.add(row.id);targets.push(row);grew=true
              }
            }
          }
        }
        for(const target of targets){
          const previous=target.location
          target.location={directory:review}
          const event={id:randomUUID(),type:'session.moved',created:Date.now(),location:previous,data:{sessionID:target.id,location:target.location}}
          for(const stream of streams)stream.write(`data: ${JSON.stringify(event)}\n\n`)
        }
        return json({data:record})
      }
      if(action==='environment'){res.statusCode=204;res.end();return}
      if(gitPanel&&id==='ses_another'&&action==='move'){
        assert.equal(req.method,'POST');assert.equal(record.location.directory,review)
        assert.deepEqual(JSON.parse(raw),{directory:project})
        const previous=record.location
        record.location={directory:project}
        const event={id:randomUUID(),type:'session.moved',created:Date.now(),location:previous,data:{sessionID:id,location:record.location}}
        for(const stream of streams)stream.write(`data: ${JSON.stringify(event)}\n\n`)
        return json({data:record})
      }
      if(compare&&action==='inbox')return json({data:[]})
      if(compare&&['agent','model'].includes(action)&&req.method==='POST'){res.statusCode=204;res.end();return}
      if(action==='prompt'){
        const body=JSON.parse(raw)
        if(webMoreActions){
          assert.equal(id,'ses_existing')
          assert.equal(++stats.prompts,1)
          assert.equal(body.delivery,'queue')
          assert.equal(body.resume,false)
          assert.equal(body.files?.[0]?.name,'mobile-menu.txt')
          assert(typeof body.id==='string'&&body.id,'Expected the client prompt ID')
          return json({data:{id:body.id}})
        }
        if(webAndroid){
          assert.equal(++stats.prompts,1)
          mobile.androidTurn(record,body)
          return json({data:{id:body.id??'inbox-android'}})
        }
        const turn=++stats.prompts;assert(id.startsWith('ses_created_'),'send belongs to selected created session')
        assert(typeof body.id==='string'&&body.id,'Expected the client prompt ID')
        if(restoreState){assert.equal(id,turn===1?'ses_created_2':'ses_created_1');assert.equal(body.text,turn===1?'Bêta · 日本語 🦀\nsecond brouillon':'Alpha · été 🦀\npremier brouillon');restorePrompts.push({sessionID:id,turn,utf16Length:body.text.length})}
        // Authoritative user precedes assistant.
        store.append('user',body.text,true,body.id)
        const reply=store.append('assistant','',false,`reply-${id}-${turn}`)
        const emit=(type,data)=>{for(const stream of streams)stream.write(`data: ${JSON.stringify({id:randomUUID(),type,created:Date.now(),location:{directory:project},data:{sessionID:id,...data}})}\n\n`)}
        record.time.busy=Date.now();emit('session.step.started',{assistantMessageID:reply.id,agent:'fixture',model:{providerID:'fixture',id:'fixture'}})
        json({data:{id:body.id}})
        let tool
        if(withTools){
          const preface=textStream(reply,emit);preface.append(`Preparing turn ${turn}`);preface.close()
          tool={type:'tool',id:`tool-${turn}`,name:'bash',state:{status:'streaming'}};reply.content.push(tool)
          emit('session.tool.input.started',{assistantMessageID:reply.id,id:tool.id,name:tool.name})
          emit('session.tool.input.delta',{assistantMessageID:reply.id,id:tool.id,delta:'{"command":'})
          emit('session.tool.input.delta',{assistantMessageID:reply.id,id:tool.id,delta:'"fixture"}'})
          await new Promise(r=>setTimeout(r,350))
          tool.state={status:'running',input:{command:'fixture'}}
          emit('session.tool.called',{assistantMessageID:reply.id,id:tool.id,input:tool.state.input,executed:true})
          // These snapshots exist only in SSE, never in the HTTP history fixture.
          for(const output of ['\x1b[31',`\x1b[31mLive output ${turn}`]){
            emit('session.tool.progress',{assistantMessageID:reply.id,id:tool.id,metadata:{output}})
            await new Promise(r=>setTimeout(r,350))
          }
          tool.state={...tool.state,status:'completed',content:[{type:'text',text:`Synthetic output ${turn}`}]}
          emit('session.tool.success',{assistantMessageID:reply.id,id:tool.id,content:tool.state.content,executed:true})
        }
        const characters=Array.from(responseFor(turn,body.text)),size=withTools?3:1
        const text=textStream(reply,emit,withTools?1:0)
        for(let i=0;i<characters.length;i+=size){
          const gate=!restoreState&&i<7&&i+size>=7?visibleGate(turn,reply.id):null
          text.append(characters.slice(i,i+size).join(''))
          if(gate)await gate
          await new Promise(r=>setTimeout(r,15))
        }
        text.close()
        reply.time.completed=Date.now();record.time.idle=Date.now();emit('session.execution.succeeded',{});return
      }
    }
    res.statusCode=404;json({_tag:'RpcError',type:'rpc.method_not_found',message:'Unsupported fixture route'})
  }catch(error){console.error(error);if(!res.writableEnded){res.statusCode=500;res.end('{}')}}
})
await new Promise(r=>upstream.listen(0,'127.0.0.1',r))
const env=await privateEnvironment(profile)
if(gitPanel)env.CODENOMAD_PROFILE='trial-git-panel'
Object.assign(env,{CNRS_SERVER_PASSWORD:backendPassword,CNRS_FIXTURE_URL:`http://127.0.0.1:${upstream.address().port}/`,CNRS_FIXTURE_PASSWORD:nativePassword,OPENCODE_DB:database.file,CNRS_FIXTURE_STDIN_STOP:'1',GIT_CEILING_DIRECTORIES:profile,CODENOMAD_REMOTE_CONTROL:'disabled'})
if(web)env.CNRS_FIXTURE_UI_DIR=solid||ui
if(webMobile||webSubsessions)Object.assign(env,{CODENOMAD_REMOTE_CONTROL:'',CNRS_HTTPS_BIND:'127.0.0.1:0',CNRS_HTTPS_NAME:'127.0.0.1',CNRS_FIXTURE_INGRESS:'1'})
let host,server,log='',client,clientRelay,androidCleanup,result=1,http,expired=false
const webState={diagnostic:''}
async function startServer(){
  const blockedCli=path.join(profile,'disabled-opencode-cli.exe')
  host=launchRustFixture(serverBinary,[path.dirname(project),path.join(profile,'identity.json'),'0',blockedCli],
    {cwd:profile,env,shutdown:'shutdown\n',graceMs:3000})
  server=host.child
  return host.ready(rustOrigin)
}
async function stopServer(){
  if(!host)return
  try{await host.stop()}finally{log=(log+host.output()).slice(-1048576);host=undefined}
}
async function signIn(origin){
  await http?.dispose()
  const serverPid=await host.pid()
  assert(Number.isSafeInteger(serverPid)&&serverPid>0,'Owned fixture server PID unavailable')
  http=await signInFixture(origin,backendPassword,serverPid)
}
async function restartWeb(previous,uiOrigin){
  const {serverId}=await (await previous.get('/api/meta')).json()
  const older=(await (await previous.get('/api/workspaces')).json()).map(row=>row.id)
  assert(older.length>=2)
  mobile.restartHistory()
  await stopServer()
  assert.equal(server.exitCode,0,'The original listener must actually exit')
  env.CNRS_HTTPS_BIND=new URL(uiOrigin).host
  await signIn(await startServer())
  assert(host.stdout().includes(`HTTPS ${uiOrigin}`))
  assert.equal((await (await http.get('/api/meta')).json()).serverId,serverId)
  const opened=await http.post('/api/workspaces',{data:{path:project}})
  assert(opened.ok())
  return {http,value:{older,witness:(await opened.json()).id,serverPid:await host.pid()}}
}
try{
  const origin=await startServer()
  const serverPid=await host.pid()
  const clientEnv=stripFixtureServerSecrets(env)
  if(web){
    await signIn(origin)
    await launchWeb({root,profile,project,browserOutput,ui,manifest,solid,env:clientEnv,origin,serverPid,runLog:host.stdout(),http,mobile,restart:restartWeb,
      webMobile,webAndroid,webMoreActions,historyReturnOnly,menuLive:()=>mobile.menuLive(records.get('ses_existing')),mobileSessionSearch,webMissions,webGitImages,webSubsessions,subsessionsCommand,sameOriginPairing,webPending,webFileWrap,webMobileDrawers,webKeyboard,resetKeyboard:()=>{keyboardPermissionSettled=false;keyboardFormSettled=false},webRestore,webTimeline,webTouchHistory,webSearch,webOutline,changeOutline},webState)
    client=webState.client
  }else if(pendingOpen){
    await pendingOpenFixture({origin,serverPid,backendPassword,profile,project,env,clientBinary});result=0
  }else if(restoreState){
    if(restoreFileDrafts)await signIn(origin)
    clientRelay=await createAttestedRelay(origin,serverPid,{requireClientAttestation:true,substitutePassword:backendPassword,isolateSessionCookie:true})
    for(const stage of ['prepare','resume','verify']){
      if(restoreFileDrafts&&stage==='verify')await writeFile(path.join(project,'draft.txt'),'external')
      clientLines=''
      client=spawnFixtureChild(clientBinary,['--probe-window-restore'],{cwd:profile,windowsHide:true,stdio:['ignore','pipe','pipe'],env:{...clientEnv,RUNE_BACKEND:`${clientRelay.origin}/`,RUNE_PASSWORD:RELAY_PLACEHOLDER_PASSWORD,RUNE_TEST_FOLDER:project,RUNE_LOCALE:'fr',RUNE_STATE_DIR:path.join(profile,'rune-state'),RUNE_TEST_RESTORE_STAGE:stage,RUNE_TEST_FILE_DRAFTS:restoreFileDrafts?'1':'0'}})
      const stageClosed=new Promise((resolve,reject)=>{client.on('close',resolve);client.on('error',reject)})
      clientRelay.allowClientPid(fixtureChildPid(client),stageClosed)
      client.stdout.on('data',clientOutput);client.stderr.on('data',d=>{clientLog=(clientLog+d).slice(-262144);process.stderr.write(d)})
      const timer=setTimeout(()=>client.kill(),120000)
      try{result=await stageClosed}finally{clearTimeout(timer)}
      assert.equal(result,0,`Restore stage ${stage}`)
      assert.equal(restoreStages.at(-1)?.stage,stage,'Each process publishes its stage proof')
      if(restoreFileDrafts){
        assert.equal(restoreStages.at(-1)?.fileDrafts,true)
        assert.equal(restoreStages.at(-1)?.nativeWindow,process.platform==='win32')
        assert.equal(await readFile(path.join(project,'draft.txt'),'utf8'),stage==='verify'?'external':'original')
        assert.deepEqual(await (await http.get('/api/workspaces')).json(),[])
      }
      assert.equal(stats.created,2,'Restore must not create native sessions');assert.equal(stats.prompts,stage==='prepare'?0:2,'Only explicit resumed sends submit prompts')
    }
  }else {
    if(gitPanel)await signIn(origin)
    clientRelay=await createAttestedRelay(origin,serverPid,{requireClientAttestation:true,substitutePassword:backendPassword,isolateSessionCookie:true,onRequest:(req,res,url)=>{
      if(gitPanel&&placementBusy&&req.method==='POST'&&/\/sessions\/[^/]+\/worktree$/.test(url.pathname)){
        inFlightPlacements++
        res.once('close',()=>{inFlightPlacements=Math.max(0,inFlightPlacements-1)})
      }
    }})
    const args=gitPanel?'--probe-git-panel':filesState?'--probe-files-state':workspaceClaims?'--probe-workspace-claims':controls?'--probe-controls':'--probe-launcher'
    client=spawnFixtureChild(clientBinary,[args],{cwd:profile,windowsHide:true,stdio:[filesState||gitPanel?'pipe':'ignore','pipe','pipe'],env:{...clientEnv,RUNE_BACKEND:`${clientRelay.origin}/`,RUNE_PASSWORD:RELAY_PLACEHOLDER_PASSWORD,RUNE_TEST_FOLDER:project,RUNE_LOCALE:'fr',...(filesState||gitPanel?{RUNE_STATE_DIR:path.join(profile,'rune-state'),RUNE_TEST_DOCUMENT_STATE:documentState?'1':'0'}:{}),...(uncertain?{RUNE_TEST_CREATE_UNCERTAIN:'1'}:{}),...(withTools?{RUNE_TEST_TOOLS:'1'}:{}),...(placement?{RUNE_TEST_PLACE_WORKTREE:placement.mode}:{})}})
    const clientClosed=new Promise(resolve=>client.once('exit',resolve))
    clientRelay.allowClientPid(fixtureChildPid(client),clientClosed)
    client.stdout.on('data',clientOutput);client.stderr.on('data',d=>{clientLog=(clientLog+d).slice(-262144);process.stderr.write(d)})
    client.on('close',()=>{for(const gate of gates.values())gate.reject()})
  }
  if(!restoreState&&!pendingOpen){
    const maxBudget=webMobile?480000:300000
    const budget=webAndroid?Number(process.env.RUNE_ANDROID_CLIENT_BUDGET_MS??300000):webMobile?480000:web||filesState||gitPanel?300000:120000
    assert(Number.isInteger(budget)&&budget>0&&budget<=maxBudget,'Invalid client deadline')
    const timer=setTimeout(()=>{expired=true;client.kill()},budget)
    // Native probes can write their final proof just before exit. Drain both pipes first.
    try{result=await new Promise((resolve,reject)=>{client.once(web?'exit':'close',resolve);client.once('error',reject)})}finally{clearTimeout(timer)}
    assert(!expired,`Client probe exceeded ${budget}ms; last Files stage: ${filesStages.at(-1)?.stage??'none'}`)
  }
  assert.equal(result,0,webState.diagnostic||undefined);if(web){assert.equal(stats.created,0);assert.equal(stats.prompts,webMoreActions||webAndroid&&!probeGpu&&!sampleScroll?1:0);if(!webRestore&&!probeGpu)assert(stats.lists>=(webAndroid||mobileSessionSearch||historyReturnOnly||webMoreActions?1:webTouchHistory||webSubsessions?4:webMissions||webGitImages?2:webMobile?6:12))}else if(workspaceClaims||pendingOpen||filesState||gitPanel){assert.equal(stats.created,0);assert.equal(stats.prompts,0)}else if(controls){control.done()}else{assert.equal(stats.created,restoreState?2:1);assert.equal(stats.prompts,2)}
  if(gitPanel){
    if(!placeWorktree){
      await removeReview
      assert(reviewRemoved)
      await assert.rejects(access(review),{code:'ENOENT'})
    }
    assert(clientLog.split(/\r?\n/).includes('{"type":"git-panel-proof","mounted":true}'))
    assert.equal((await git('log','-1','--format=%s','main')).trim(),'Commit from Rune')
    assert.equal((await git('show','main:git-panel.txt')).trim(),'git-panel edited')
    assert.equal((await git('show','review:git-panel.txt')).trim(),'git-panel initial')
    assert.equal(await git('status','--porcelain'),'')
    if(placeWorktree){
      assert(!requests.some(route=>route.endsWith('/prompt')), 'No native prompt request during placement qualification')
      assert.deepEqual(moves,placementAmbiguous?['ses_existing','ses_existing']:['ses_existing'])
      assert.equal(activePlacementChecks>0,placementBusy,'Busy scenario must report an active child during placement')
      assert.equal(failedPlacementActivity,placementAmbiguous)
      assert.equal(records.get('ses_another').location.directory,project)
      assert.equal(records.get('ses_other_child').location.directory,project)
      assert.equal(records.get('ses_child').location.directory,placementAmbiguous?project:review)
      assert.deepEqual(placementProof,{type:'worktree-placement-proof',draftRetained:true,unconfirmed:placementAmbiguous})
      placement.client=placementProof
    }
  }
  if(filesState){
    await filesChain;assert(filesProof);assert.deepEqual(filesStages.map(s=>s.stage),filesExpected)
    const version=text=>`"${createHash('sha256').update(text).digest('hex')}"`
    assert.deepEqual(filesProof.readerVersions.map(p=>p.text),readerTexts)
    assert.deepEqual(filesProof.readerVersions.map(p=>p.version),readerTexts.map(version))
    for(const preview of filesProof.readerVersions){assert.equal(preview.path,'src/initial.ts');assert.equal(path.resolve(preview.directory),project);assert.equal(preview.session,'ses_existing');assert(preview.workspace)}
    assert.equal(new Set(filesProof.readerVersions.map(p=>p.workspace)).size,1)
    assert.equal(filesProof.readerReplacement.path,'initial.txt');assert.equal(filesProof.readerReplacement.text,'initial');assert.equal(filesProof.readerReplacement.version,version('initial'))
    for(const key of ['readerHiddenLive','readerSuspensionRetained','readerQueuedCloseAndReplacementFenced','readerClosed'])assert.equal(filesProof[key],true)
    if(documentState)assert.deepEqual(filesProof.document,{cancelled:true,versionConflict:true,saved:documentDraft,draftRetained:true,lateEditRejected:true,discarded:true,interfaceQualified:false})
    assert(!requests.includes('POST /api/session'));assert(!requests.some(r=>r.endsWith('/prompt')))
    await signIn(origin);assert.deepEqual(await (await http.get('/api/workspaces')).json(),[])
  }
  if(!web&&!controls&&!workspaceClaims&&!pendingOpen&&!filesState&&!gitPanel)assert.deepEqual(visibleProof.map(p=>p.turn),[1,2],'Both distinct assistant turns must be visible before their endings')
  if(restoreState){assert.deepEqual(restoreStages.map(s=>s.stage),['prepare','resume','verify']);assert.deepEqual(restorePrompts.map(p=>p.sessionID),['ses_created_2','ses_created_1']);for(const id of ['ses_created_1','ses_created_2']){const rows=stores.get(id).rows;assert.deepEqual(rows.map(r=>r.type),['user','assistant']);assert(rows[1].time.completed)}}
}catch(error){result=1;console.error(JSON.stringify({profile,stats,placement}));throw error}finally{
  control?.close()
  for(const gate of gates.values())gate.reject()
  client??=webState.client
  if(client?.exitCode===null&&client.signalCode===null)client.kill()
  if(webState.deviceLease){
    await webState.clientClosed
    androidCleanup=await webState.deviceLease.close()
  }else if(webState.androidRelay){
    await webState.androidRelay.close().catch(error=>{androidCleanup=[`relay close: ${error.message}`]})
  }
  await webState.mobileAction
  await clientRelay?.close().catch(()=>{})
  await http?.dispose()
  await stopServer()
  for(const stream of streams)stream.destroy();upstream.closeAllConnections();upstream.close()
  try{
    if(result===0){
      if(webState.deviceLease||androidCleanup)assert.deepEqual(androidCleanup,[],'Android fixture cleanup must complete')
      assert.equal(server.exitCode,0,'Owned server must exit cleanly')
    }
  }catch(error){result=1;throw error}finally{
    await writeFile(path.join(profile,'proof.json'),JSON.stringify({result,stats,placement,visibleProof,restoreStages,restorePrompts,filesStages,filesProof,requests,static:webState.staticProof,profile,project,forbidden,androidCleanup,expired,clientExitSignal:client?.signalCode,serverExitCode:server?.exitCode,serverExitSignal:server?.signalCode},null,2))
    await writeFile(path.join(profile,'rust.log'),log)
    if(!web)await writeFile(path.join(profile,'client.log'),clientLog)
    if(web)await writeFile(path.join(profile,'browser-run.log'),webState.diagnostic)
  }
}
console.log(JSON.stringify({fixture:'launcher',uncertain,withTools,workspaceClaims,restoreState,webRestore,filesState,documentState,placement,...stats,profile}))
process.exitCode=result??1
