import assert from 'node:assert/strict'
import {mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import path from 'node:path'
import test from 'node:test'
import {assertWorktreeTestRoot} from '../../../scripts/rune/web-workspace-policy.mjs'
import {commit,filename,prompt,title} from './journey-host.mjs'
import {guardJourney} from './journey-web-policy.mjs'

const origin='http://127.0.0.1:1', project='/trial/project', location={directory:project}
const sessions='/workspaces/ws_trial/instance/api/session', id='ses_created'
const model={providerID:'fixture',id:'journey'}

async function setup(){
  const {testsReal}=await assertWorktreeTestRoot(path.resolve(import.meta.dirname,'../../..'))
  const web=await mkdtemp(path.join(testsReal,'trial-journey-policy-'))
  let handler,receipt
  const forwarded=[], refused=[]
  try{
    await writeFile(path.join(web,'bundle-manifest.json'),JSON.stringify({
      generator:'scripts/rune/bundle-web.mjs',files:[{file:'index.html'}],
    }))
    await guardJourney({routeWebSocket(){},route(_,fn){handler=fn}},{
      origin,project,web,refused,attestedFetch:async url=>{
        forwarded.push(new URL(url).pathname)
        return typeof receipt==='function'?receipt():Response.json(receipt,{status:201})
      },
    })
  }finally{await rm(web,{recursive:true})}
  let reply
  async function send(method,pathname,body,result,headers={},base=origin){
    receipt=result
    reply=undefined
    const request={url:()=>base+pathname,method:()=>method,allHeaders:async()=>({cookie:'trial=fixture',...headers}),
      postDataJSON:()=>body,postDataBuffer:()=>body?Buffer.from(JSON.stringify(body)):null}
    let action
    await handler({request:()=>request,fulfill(value){reply=value;action='fulfilled'},continue(){action='continued'},abort(){action='refused'}})
    return action
  }
  const requestId='trial-journey'
  assert.equal(await send('POST','/api/workspaces',{path:project,requestId},{id:'ws_trial',requestId,location}),'fulfilled')
  forwarded.length=0
  return {send,forwarded,refused,reply:()=>reply}
}

const workspace='/api/workspaces/ws_trial', native='/workspaces/ws_trial/instance/api'
const directory=encodeURIComponent(project), scope={'x-codenomad-session-directory':directory}
const history=`/api/storage/instances/${directory}`
const document={messageHistory:[prompt],agentModelSelections:{}}
const entries=`${native}/experimental/session/${id}/instructions/entries/codenomad`
const voice=`${entries}.voice-mode?directory=${directory}`
const placement=`${entries}.session-placement?directory=${directory}`
// Exercise the client's actual instruction without copying its prose into the fixture.
const source=await readFile(new URL('../../../crates/codenomad-client/src/session_instructions.rs',import.meta.url),'utf8')
const instruction=source.split('const PLACEMENT_INSTRUCTION: &str = concat!(')[1].split(');')[0]
  .trim().split(/,\s*\r?\n/).map(line=>JSON.parse(line.replace(/,$/,''))).join('')
const parent=`\n\nThe default worktree parent for this CodeNomad project is: ${project}/.codenomad/worktrees`

test('one mobile journey admits the full send, recall, permission, preview, commit and restore sequence',async()=>{
  const {send,refused}=await setup()
  const session=`${sessions}/${id}`, git=`${workspace}/worktrees/root/git-`
  const window={sessionID:id,target:{kind:'latest'}}
  for(const request of [
    ['GET','/api/filesystem?includeFiles='],
    ['GET',`/api/filesystem?includeFiles=&path=${directory}`],
    ['GET','/api/sidecars'],['GET','/api/direct/threads'],['GET','/api/speech/capabilities'],
    ['PATCH','/api/storage/state/ui',{recentFolders:[{path:project,lastAccessed:1}]},undefined,{'content-type':'application/json'}],
    ['GET',`${sessions}?directory=${directory}&limit=200&order=desc`],
    ['GET',`${native}/agent`],['GET',`${native}/model/default`],
    ['POST',sessions,{location,model},{data:{id,location,title:'New session'}}],
    ['GET',session],['POST',`${workspace}/session-history/window`,window],
    ['GET',`${workspace}/session-favorites?reconcile=1`],['GET',`${session}/inbox`],
    ['GET',`${workspace}/worktrees`],['GET',`${workspace}/background-shells?directory=${directory}`],
    ['GET',`${workspace}/pending-requests?directories=${directory}`],
    ['GET',`${session}/permission`],['GET',`${session}/form`],
    ['PATCH',session,{title}],['GET',history],
    ['DELETE',voice,undefined,undefined,scope],
    ['GET',history],['PUT',history,document],
    ['PUT',placement,{value:instruction+parent},undefined,scope],
    ['POST',`${session}/prompt?directory=${directory}`,{id:'msg_0123456789ab0123456789abcd',text:prompt,delivery:'steer'},undefined,scope],
    ['GET',`${session}/permission`],['GET',`${session}/permission/per_trial`],
    ['POST',`${session}/permission/per_trial/reply`,{decision:'once',message:''}],
    ['GET',`${workspace}/sessions/${id}/permission-receipts?unanchored=true`],
    ['GET',`${workspace}/files?path=&directory=${directory}`],
    ['GET',`${workspace}/files/preview?path=${filename}&directory=${directory}`,undefined,{relativePath:filename}],
    ['GET',`${git}status`],['GET',`${git}diff?path=${filename}&scope=unstaged`],
    ['POST',`${git}stage`,{paths:[filename]}],['POST',`${git}commit`,{message:commit}],
    ['GET',`${git}history?offset=0`],['DELETE',workspace],
    ['POST','/api/workspaces',{path:project,requestId:'reopen'},{id:'ws_reopen',requestId:'reopen',location}],
    ['GET',`/workspaces/ws_reopen/instance/api/session/${id}`],
    ['POST','/api/workspaces/ws_reopen/session-history/window',window],
  ])await send(...request)
  assert.deepEqual(refused,[])
})

test('instruction writes require the exact entry, project, operation and created conversation',async()=>{
  const {send}=await setup()
  const write=(method,url,body,headers=scope)=>send(method,url,body,undefined,headers)
  assert.equal(await write('DELETE',voice),'refused')
  assert.equal(await send('POST',sessions,{location},{data:{id,location}}),'fulfilled')
  for(const [method,url,body,headers] of [
    ['PUT',voice,{value:instruction}],['DELETE',placement],['DELETE',voice,{value:'other'}],
    ['DELETE',voice.replace(id,'ses_other')],['DELETE',voice.replace('ws_trial','ws_other')],
    ['DELETE',voice.replace('voice-mode','other')],['DELETE',voice.replace(directory,'other')],
    ['PUT',placement,{value:'other'}],['PUT',placement,{value:instruction,other:true}],
    ['PUT',placement,{value:instruction+parent+'-other'}],
    ['PUT',placement,{value:instruction},{'x-codenomad-session-directory':'other'}],
    ['PUT',`${placement}&directory=other`,{value:instruction}],
  ])assert.equal(await write(method,url,body,headers),'refused',`${method} ${url}`)
  assert.equal(await write('PUT',placement,{value:instruction}),'continued')
})

test('recall writes only the single journey prompt into its own project after creation',async()=>{
  const {send}=await setup()
  assert.equal(await send('PUT',history,document),'refused')
  assert.equal(await send('POST',sessions,{location},{data:{id,location}}),'fulfilled')
  for(const body of [
    {...document,messageHistory:['other']},{...document,messageHistory:[prompt,'other']},
    {...document,agentModelSelections:{build:model}},{...document,extra:true},
  ])assert.equal(await send('PUT',history,body),'refused')
  assert.equal(await send('PUT','/api/storage/instances/ws_trial',document),'refused')
  assert.equal(await send('PUT','/api/storage/instances/%2Ftrial%2Flinked',document),'refused')
  assert.equal(await send('PUT',history,document),'continued')
})

for(const body of [{location},{location,model}]){
  test(`create without title ${body.model?'with':'without'} model, then rename only the created session`,async()=>{
    const {send,forwarded}=await setup()
    const session=`${sessions}/${id}`
    assert.equal(await send('PATCH',session,{title}),'refused')
    assert.equal(await send('POST',sessions,body,{data:{id,location,title:body.model?'New session':''}}),'fulfilled')
    assert.equal(await send('GET',session),'continued')
    assert.equal(await send('POST',sessions,body),'refused')
    assert.deepEqual(forwarded,[sessions])
    assert.equal(await send('PATCH',`${sessions}/ses_other`,{title}),'refused')
    assert.equal(await send('PATCH',session,{title:'Other'}),'refused')
    assert.equal(await send('PATCH',session,{title,archived:true}),'refused')
    assert.equal(await send('DELETE',session),'refused')
    assert.equal(await send('PATCH',session,{title}),'continued')
  })
}

test('foreign or malformed creation requests and receipts cannot authorize a rename',async()=>{
  const {send,forwarded}=await setup()
  const other={directory:'/other'}, foreign={...location,workspaceID:'foreign'}
  for(const body of [{location:other},{location:foreign},{location,title},{location,permissions:[]},{location,model:{}}]){
    assert.equal(await send('POST',sessions,body,{data:{id,location,title}}),'refused')
  }
  assert.deepEqual(forwarded,[])
  for(const data of [{id,location:other},{id,location:foreign},{id},{id:'invalid',location}]){
    const {send,forwarded}=await setup()
    assert.equal(await send('POST',sessions,{location},{data}),'refused')
    assert.equal(await send('PATCH',`${sessions}/${data.id}`,{title}),'refused')
    assert.deepEqual(forwarded,[sessions])
  }
})

test('favorites are read only in the admitted workspace',async()=>{
  const {send}=await setup()
  const favorites='/api/workspaces/ws_trial/session-favorites'
  assert.equal(await send('GET',`${favorites}?reconcile=1`),'continued')
  assert.equal(await send('GET',favorites),'continued')
  assert.equal(await send('GET',`${favorites}?reconcile=2`),'refused')
  assert.equal(await send('GET','/api/workspaces/ws_other/session-favorites?reconcile=1'),'refused')
  assert.equal(await send('PUT',`${favorites}/${id}`,{favorite:true}),'refused')
})

test('only the created session inbox can be read',async()=>{
  const {send}=await setup()
  const inbox=`${sessions}/${id}/inbox`
  assert.equal(await send('GET',inbox),'refused')
  assert.equal(await send('POST',sessions,{location},{data:{id,location}}),'fulfilled')
  assert.equal(await send('GET',inbox),'continued')
  assert.equal(await send('GET',`${sessions}/ses_other/inbox`),'refused')
  assert.equal(await send('GET',`${inbox}?directory=/other`),'refused')
  assert.equal(await send('PATCH',`${inbox}/item`,{delivery:'queue'}),'refused')
})

test('one in-flight creation owns the eventual rename',async()=>{
  const {send,forwarded}=await setup()
  const started=Promise.withResolvers(),pending=Promise.withResolvers()
  const first=send('POST',sessions,{location,model},()=>{
    started.resolve()
    return pending.promise
  })
  await started.promise
  const second=await send('POST',sessions,{location},{data:{id:'ses_other',location}})
  pending.resolve(Response.json({data:{id,location}},{status:201}))
  assert.equal(await first,'fulfilled')
  assert.equal(second,'refused')
  assert.deepEqual(forwarded,[sessions])
  assert.equal(await send('PATCH',`${sessions}/ses_other`,{title}),'refused')
  assert.equal(await send('PATCH',`${sessions}/${id}`,{title}),'continued')
})

test('an explicit model rejection allows a retry without the model',async()=>{
  const {send,forwarded}=await setup()
  assert.equal(await send('POST',sessions,{location,model},()=>new Response(null,{status:400})),'fulfilled')
  assert.equal(await send('POST',sessions,{location},{data:{id,location}}),'fulfilled')
  assert.deepEqual(forwarded,[sessions,sessions])
  assert.equal(await send('PATCH',`${sessions}/${id}`,{title}),'continued')
})

test('an uncertain creation cannot be repeated',async()=>{
  const {send,forwarded}=await setup()
  assert.equal(await send('POST',sessions,{location},()=>new Response(null,{status:500})),'fulfilled')
  assert.equal(await send('POST',sessions,{location},{data:{id,location}}),'refused')
  assert.deepEqual(forwarded,[sessions])
})

test('passive UI routes are simulated read-only without forwarding or opening subpaths',async()=>{
  const {send,forwarded,refused,reply}=await setup()
  const syntheticRoutes=[
    ['/api/direct/threads',{threads:[]},['/api/direct/threads/dth_1','/api/direct/threads/dth_1/replies','/api/direct/threads/dth_1/read']],
    ['/api/sidecars',{sidecars:[]},['/api/sidecars/sc_1','/api/sidecars/sc_1/start']],
    ['/api/speech/capabilities',{available:false,configured:false},['/api/speech/transcribe','/api/speech/synthesize/stream','/api/speech/engine']],
  ]
  for(const [route,expected,subpaths] of syntheticRoutes){
    assert.equal(await send('GET',route),'fulfilled',route)
    assert.deepEqual(reply(),{json:expected})
    assert.equal(await send('GET',route,undefined,undefined,{cookie:''}),'refused',`${route} no cookie`)
    assert.equal(await send('GET',route,undefined,undefined,{},'http://localhost:1'),'refused',`${route} wrong origin`)
    assert.equal(await send('GET',`${route}?extra=1`),'refused',`${route} query`)
    for(const method of ['POST','PATCH','DELETE','HEAD'])
      assert.equal(await send(method,route),'refused',`${method} ${route}`)
    for(const subpath of subpaths){
      assert.equal(await send('GET',subpath),'refused',`GET ${subpath}`)
      assert.equal(await send('POST',subpath,{}),'refused',`POST ${subpath}`)
    }
  }
  assert.equal(await send('GET','/api/speech/capabilities?'),'refused')
  assert.equal(await send('GET','/api/speech/capabilities',{}),'refused')
  const recent={recentFolders:[{path:project,lastAccessed:1}]}
  const jsonHeader={'content-type':'application/json'}
  assert.equal(await send('PATCH','/api/storage/state/ui',recent,undefined,jsonHeader),'fulfilled')
  assert.deepEqual(reply(),{json:recent})
  for(const [body,headers] of [
    [{recentFolders:[{path:'/other',lastAccessed:1}]},jsonHeader],
    [{recentFolders:[{path:project,lastAccessed:1},{path:project,lastAccessed:2}]},jsonHeader],
    [{recentFolders:[{path:project,lastAccessed:1}],extra:true},jsonHeader],
    [{deviceTabs:{mobile:{os:'web'}}},jsonHeader],
    [recent,{}],
    [recent,{...jsonHeader,cookie:''}],
  ])assert.equal(await send('PATCH','/api/storage/state/ui',body,undefined,headers),'refused')
  assert.equal(await send('PATCH','/api/storage/state/ui?extra=1',recent,undefined,jsonHeader),'refused')
  assert.equal(await send('PATCH','/api/storage/state/ui',recent,undefined,jsonHeader,'http://localhost:1'),'refused')
  assert.deepEqual(forwarded,[])
  assert.ok(refused.length>0)
})

test('directory browser reads only the launcher root and exact journey project',async()=>{
  const {send,refused}=await setup()
  const target=`/api/filesystem?includeFiles=&path=${directory}`
  assert.equal(await send('GET','/api/filesystem?includeFiles='),'continued')
  assert.equal(await send('GET',target),'continued')
  assert.deepEqual(refused,[])
  for(const [method,route,headers,base] of [
    ['GET','/api/filesystem'],
    ['GET','/api/filesystem?includeFiles=true'],
    ['GET',`/api/filesystem?includeFiles=&path=${encodeURIComponent(project+'/other')}`],
    ['GET','/api/filesystem?includeFiles=&path=..'],
    ['GET','/api/filesystem?includeFiles=&path=.'],
    ['GET',`${target}&extra=1`],
    ['POST',target],
    ['GET',target,{cookie:''}],
    ['GET',target,{},'http://localhost:1'],
  ])assert.equal(await send(method,route,undefined,undefined,headers,base),'refused',`${method} ${route}`)
})

test('background shells and individual permission detail reads stay bound to the journey project and session',async()=>{
  const {send,refused}=await setup()
  const shells=`${workspace}/background-shells`
  assert.equal(await send('GET',`${shells}?directory=${directory}`),'continued')
  assert.deepEqual(refused,[])
  for(const [method,route] of [
    ['GET',shells],
    ['GET',`${shells}?directory=${encodeURIComponent('/other')}`],
    ['GET',`${shells}?directory=${directory}&extra=1`],
    ['GET',`/api/workspaces/ws_other/background-shells?directory=${directory}`],
    ['POST',`${shells}?directory=${directory}`],
  ])assert.equal(await send(method,route),'refused',`${method} ${route}`)

  const detail=`${sessions}/${id}/permission/per_trial`
  assert.equal(await send('GET',detail),'refused')
  assert.equal(await send('POST',sessions,{location},{data:{id,location}}),'fulfilled')
  assert.equal(await send('GET',detail),'continued')
  for(const [method,route] of [
    ['GET',`${sessions}/ses_other/permission/per_trial`],
    ['GET',`${sessions}/${id}/permission/other`],
    ['GET',`${detail}/extra`],
    ['GET',`${detail}?directory=${directory}`],
    ['GET',`${detail}?extra=1`],
    ['POST',detail],
    ['DELETE',detail],
  ])assert.equal(await send(method,route),'refused',`${method} ${route}`)
  for(const route of [`${shells}?directory=${directory}`,detail]){
    assert.equal(await send('GET',route,undefined,undefined,{cookie:''}),'refused',`${route} no cookie`)
    assert.equal(await send('GET',route,undefined,undefined,{},'http://localhost:1'),'refused',`${route} wrong origin`)
  }
})
