import assert from 'node:assert/strict'
import {test} from 'node:test'
import {workspacePolicy,fulfillWorkspaceCreation} from './web-workspace-policy.mjs'
import {missionsFixture} from './web-missions.mjs'

const origin='http://127.0.0.1:12345',project='D:/private/projects/synthetic'
const creation=requestId=>({path:project,requestId})
const response=(id,requestId)=>({id,requestId,location:{directory:project}})
test('paired phone can sync only its own synthetic folder',()=>{
  const key='a'.repeat(64),folder={key,path:project,profile:'',server:'fixture',sidecar:false}
  const page='rune-'+'b'.repeat(32)
  const snapshot={os:'web',windows:{[page]:{open:[folder],partition:page}},rows:{[key]:folder}}
  const p=workspacePolicy({origin,project,mobilePreferences:true})
  const allows=deviceTabs=>p.allows('PATCH','/api/storage/state/ui',{deviceTabs})
  assert(allows({mobile:snapshot}))
  assert(allows({mobile:{...snapshot,windows:{...snapshot.windows,['rune-'+'c'.repeat(32)]:{closed:true,open:[]}}}}))
  assert(!allows({mobile:snapshot,computer:snapshot}))
  assert(allows({mobile:{windows:{[page]:{closed:true,open:[]}}}}))
  assert(!allows({mobile:{...snapshot,windows:{[page]:{open:[{...folder,path:'/other'}]}}}}))
  assert(!allows({mobile:{...snapshot,rows:{[key]:{...folder,profile:'other'}}}}))
})
test('origin and cookie refusals never register a creation claim',async()=>{
  const p=workspacePolicy({origin,project})
  const req=(base,cookie)=>({url:()=>base+'/api/workspaces',method:()=> 'POST',postDataJSON:()=>creation('unadmitted'),allHeaders:async()=>({cookie})})
  assert(!await p.request(req(origin,'')))
  assert(!await p.request(req('http://localhost:12345','private=fixture')))
  assert(!await p.request(req(origin,'private=fixture'),{allowApi:false}))
  assert(!p.allows('POST','/api/workspaces/creation/cancel',{requestId:'unadmitted'}))
})
test('UI preferences are read-only and require the private origin and cookie',async()=>{
  const p=workspacePolicy({origin,project})
  for(const path of ['/api/storage/config/ui','/api/storage/state/ui']){
    const req=(base,cookie,method='GET')=>({url:()=>base+path,method:()=>method,allHeaders:async()=>({cookie})})
    assert(await p.request(req(origin,'private=fixture')))
    assert(!await p.request(req(origin,'')))
    assert(!await p.request(req('http://localhost:12345','private=fixture')))
    assert(!await p.request(req(origin,'private=fixture','PATCH')))
    assert(!await p.request(req(origin,'private=fixture'),{allowApi:false}))
  }
})
test('only the timeline scenario may save the exact reasoning filter',()=>{
  const p=workspacePolicy({origin,project,markerFilters:true})
  const route='/api/storage/config/ui'
  const settings={showThinkingBlocks:false,toolCallExpansionDefaults:{preset:'custom',thinking:'collapsed',tools:{bash:'hidden'}}}
  assert(p.allows('PATCH',route,{settings}))
  assert(!p.allows('PATCH',route,{settings:{...settings,locale:'en'}}))
  assert(!p.allows('PATCH',route,{settings:{...settings,showThinkingBlocks:true}}))
  assert(!workspacePolicy({origin,project}).allows('PATCH',route,{settings}))
  const patch={settings:{showThinkingBlocks:false,toolCallExpansionDefaults:{preset:'custom'}}}
  const conditional={query:new URLSearchParams('conditional=atomic-v1')}
  assert(p.allows('PATCH',route,patch,conditional))
  assert(!p.allows('PATCH',route,patch))
  assert(!p.allows('PATCH',route,patch,{query:new URLSearchParams('conditional=atomic-v1&extra=1')}))
  assert(!p.allows('PATCH',route,{settings:{...patch.settings,locale:'fr'}},conditional))
  assert(!p.allows('PATCH',route,{settings:{...patch.settings,toolCallExpansionDefaults:{preset:'custom',tools:{}}}},conditional))
  assert(!workspacePolicy({origin,project}).allows('PATCH',route,patch,conditional))
})
test('only the exact private project and bounded creation claims enter the owned policy',()=>{
  const p=workspacePolicy({origin,project})
  for(const input of [{path:project},creation(''),creation(' '),creation('x'.repeat(129)),{...creation('valid'),path:project+'/other'},{...creation('valid'),location:{directory:'/foreign'}}])assert(!p.allows('POST','/api/workspaces',input))
  assert(!p.allows('POST','/api/workspaces/creation/cancel',{requestId:'valid'}))
  assert(p.allows('POST','/api/workspaces',creation('own-claim')))
  assert(p.allows('POST','/api/workspaces/creation/cancel',{requestId:'own-claim'}))
  assert(!p.allows('GET','/workspaces/foreign/instance/api/session'))
  assert(!p.allows('DELETE','/api/workspaces/foreign'))
})
test('mobile Preferences admits only the private read of memory settings',async()=>{
  const smoke=workspacePolicy({origin,project,mobilePreferences:true})
  const req=(base,cookie,method='GET',suffix='settings')=>({
    url:()=>`${base}/api/memory/${suffix}`,method:()=>method,allHeaders:async()=>({cookie}),
  })
  assert(await smoke.request(req(origin,'private=fixture')))
  assert(!await smoke.request(req(origin,'')))
  assert(!await smoke.request(req('http://localhost:12345','private=fixture')))
  assert(!await smoke.request(req(origin,'private=fixture','PUT')))
  assert(!await smoke.request(req(origin,'private=fixture','GET','entries')))
  assert(!await workspacePolicy({origin,project}).request(req(origin,'private=fixture')))
})
test('mobile Preferences smoke admits only queryless bodyless GET /api/push/status with explicit pushStatus opt-in',async()=>{
  const p=workspacePolicy({origin,project,smoke:true,mobilePreferences:true,pushStatus:true})
  const req=({base=origin,cookie='private=fixture',method='GET',route='/api/push/status',raw=null,json=null}={})=>({
    url:()=>`${base}${route}`,method:()=>method,allHeaders:async()=>({cookie}),
    postDataBuffer:()=>raw,postDataJSON:()=>json,
  })
  assert(await p.request(req()))
  assert.equal(await p.synthetic(req()),undefined)
  assert(!await p.request(req({cookie:''})))
  assert(!await p.request(req(),{allowApi:false}))
  assert(!await p.request(req({base:'http://localhost:12345'})))
  assert(!await p.request(req({base:'https://fcm.googleapis.com'})))
  for(const route of ['/api/push/status?','/api/push/status?a=1','/api/push/status/','/api/push/status/extra','/api/push','/api/push/subscription','/api/push/routes/0123456789abcdef','/api/push/register'])
    assert(!await p.request(req({route})),route)
  for(const method of ['HEAD','POST','PUT','PATCH','DELETE'])
    assert(!await p.request(req({method})),method)
  for(const method of ['PUT','DELETE'])
    assert(!await p.request(req({method,route:'/api/push/subscription',raw:Buffer.from('{}'),json:{}})),`${method} subscription`)
  for(const raw of [Buffer.from('null'),Buffer.from('raw'),Buffer.alloc(0)])
    assert(!await p.request(req({raw,json:null})))
  assert(!p.allows('GET','/api/push/status',{}))
  assert(!p.allows('GET','/api/push/status',null,{query:new URLSearchParams('a=1')}))
  for(const options of [{},{smoke:true},{mobilePreferences:true},{smoke:true,mobilePreferences:true},
    {smoke:true,mobilePreferences:true,pushStatus:false},{mobilePreferences:true,subsessions:true},
    {smoke:true,mobilePreferences:true,androidPrompt:'private Android fixture text'},
    {smoke:true,mobilePreferences:true,menuPrompt:'fixture prompt'}])
    assert(!await workspacePolicy({origin,project,...options}).request(req()),JSON.stringify(options))
})
test('mobile launcher folder browse admits only bounded GET /api/filesystem reads',async()=>{
  const smoke=workspacePolicy({origin,project,mobilePreferences:true})
  const req=(base,cookie,method='GET',search='?includeFiles=')=>({
    url:()=>`${base}/api/filesystem${search}`,method:()=>method,allHeaders:async()=>({cookie}),
  })
  assert(await smoke.request(req(origin,'private=fixture')))
  assert(await smoke.request(req(origin,'private=fixture','GET','?includeFiles=&path=synthetic')))
  assert(await smoke.request(req(origin,'private=fixture','GET','?includeFiles=&path=.')))
  assert(!await smoke.request(req(origin,'')))
  assert(!await smoke.request(req('http://localhost:12345','private=fixture')))
  assert(!await smoke.request(req(origin,'private=fixture','POST')))
  assert(!await smoke.request(req(origin,'private=fixture','GET','?includeFiles=true')))
  assert(!await smoke.request(req(origin,'private=fixture','GET','?includeFiles=&path=..')))
  assert(!await smoke.request(req(origin,'private=fixture','GET','?includeFiles=&path=forbidden')))
  assert(!await smoke.request(req(origin,'private=fixture','GET','?includeFiles=&path=synthetic&extra=1')))
  assert(!await workspacePolicy({origin,project}).request(req(origin,'private=fixture')))
})
test('typed folder navigation reads only the launcher root and exact fixture project',()=>{
  const p=workspacePolicy({origin,project,typedFolder:true})
  const read=(search,method='GET')=>p.allows(method,'/api/filesystem',null,{query:new URLSearchParams(search)})
  const target=`includeFiles=&path=${encodeURIComponent(project)}`
  assert(read('includeFiles='))
  assert(read(target))
  assert(!read(`${target}/other`))
  assert(!read(`${target}&path=..`))
  assert(!read(`${target}&includeFiles=true`))
  assert(!read(target,'POST'))
  assert(!p.allows('GET','/api/memory/settings'))
})
test('browsing without recents only reads the root and its synthetic child',()=>{
  const policy=workspacePolicy({origin,project,browseFolder:true})
  const read=query=>policy.allows('GET','/api/filesystem',null,{query:new URLSearchParams(query)})
  assert(read('includeFiles='))
  assert(read('includeFiles=&path=synthetic'))
  for(const path of ['.','..','linked',project,'synthetic&path=other','synthetic&includeFiles=true'])
    assert(!read(`includeFiles=&path=${path}`))
  assert(!policy.allows('GET','/api/memory/settings'))
})
test('invalid admissions leave every workspace unowned; release requires its own claim',()=>{
  const p=workspacePolicy({origin,project}),input=creation('first')
  p.allows('POST','/api/workspaces',input)
  for(const body of [{...response('one','first'),id:'../escape'},response('one','other'),{...response('one','first'),location:{directory:'/foreign'}},{...response('one','first'),location:{directory:project,workspaceID:'native'}}]){
    assert.throws(()=>p.admit(input,body,origin));assert.equal(p.workspaces.size,0)
  }
  assert.throws(()=>p.admit(input,response('one','first'),'http://localhost:54321'))
  p.admit(input,response('one','first'),origin)
  const second=creation('second');p.allows('POST','/api/workspaces',second)
  assert.throws(()=>p.admit(second,response('one','second'),origin))
  assert.throws(()=>p.admit(input,response('two','first'),origin))
  assert(p.allows('POST','/api/workspaces/one/creation/release',{requestId:'first'}))
  assert(!p.allows('POST','/api/workspaces/one/creation/release',{requestId:'second'}))
  assert(p.allows('DELETE','/api/workspaces/one'))
  assert(!p.allows('DELETE','/api/workspaces/one',null,{forbidRelease:true}))
})
test('owned reads retain fixed sessions, history bounds and the prohibition on native mutations',()=>{
  const p=workspacePolicy({origin,project}),input=creation('own')
  p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
  for(const path of ['/api/meta','/api/workspaces','/api/events','/api/workspaces/one/pending-requests','/api/workspaces/one/sessions/ses_existing/permission-mode','/api/workspaces/one/sessions/ses_another/permission-mode','/api/workspaces/one/sessions/ses_linked/permission-mode','/api/workspaces/one/sessions/ses_linked_next/permission-mode','/api/workspaces/one/sessions/ses_existing/permission-receipts','/api/workspaces/one/sessions/ses_another/permission-receipts','/api/workspaces/one/sessions/ses_linked/permission-receipts','/api/workspaces/one/sessions/ses_linked_next/permission-receipts','/workspaces/one/instance/api/model','/workspaces/one/instance/api/session','/workspaces/one/instance/api/session/ses_existing/permission','/workspaces/one/instance/api/session/ses_another/form'])assert(p.allows('GET',path),path)
  assert(!p.allows('GET','/api/workspaces/foreign/pending-requests'))
  assert(!p.allows('POST','/api/workspaces/one/pending-requests',{}))
  assert(!p.allows('GET','/api/workspaces/one/sessions/ses_foreign/permission-mode'))
  assert(!p.allows('GET','/api/workspaces/foreign/sessions/ses_existing/permission-mode'))
  assert(!p.allows('PUT','/api/workspaces/one/sessions/ses_existing/permission-mode',{mode:'supervised'}))
  assert(!p.allows('GET','/api/workspaces/one/sessions/ses_foreign/permission-receipts'))
  assert(!p.allows('GET','/api/workspaces/foreign/sessions/ses_existing/permission-receipts'))
  assert(!p.allows('POST','/api/workspaces/one/sessions/ses_existing/permission-receipts',{}))
  assert(p.allows('POST','/api/workspaces/one/session-history/window',{sessionID:'ses_existing'}))
  assert(!p.allows('POST','/api/workspaces/one/session-history/window',{sessionID:'ses_foreign'}))
  assert(!p.allows('POST','/api/workspaces/one/session-history/window',{sessionID:'ses_existing',extra:'x'.repeat(32768)}))
  assert(p.allows('POST','/api/workspaces/one/session-history/outline',{sessionID:'ses_existing'}))
  assert(!p.allows('POST','/api/workspaces/one/session-history/outline',{sessionID:'ses_foreign'}))
  assert(p.allows('POST','/api/workspaces/one/session-history/query',{sessionID:'ses_existing',purpose:'search'}))
  assert(!p.allows('POST','/api/workspaces/one/session-history/query',{sessionID:'ses_existing',purpose:'prune'}))
  assert(!p.allows('POST','/api/workspaces/one/session-history/query',{sessionID:'ses_foreign',purpose:'search'}))
  assert(p.allows('POST','/api/workspaces/one/session-history/ranked',{version:1,limit:40}))
  for(const path of ['/api/session','/workspaces/one/instance/api/session','/workspaces/one/instance/api/session/ses_existing/prompt','/workspaces/one/instance/api/session/ses_existing/interrupt','/workspaces/one/instance/api/session/ses_existing/permission'])assert(!p.allows('POST',path),path)
})
test('command catalogue reads require an authenticated owned workspace',async()=>{
  const p=workspacePolicy({origin,project}),input=creation('own')
  p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
  const req=(base,workspace,cookie,method='GET')=>({
    url:()=>`${base}/workspaces/${workspace}/instance/api/command`,method:()=>method,
    allHeaders:async()=>({cookie}),
  })
  assert(await p.request(req(origin,'one','private=fixture')))
  assert(!await p.request(req(origin,'one','')))
  assert(!await p.request(req(origin,'foreign','private=fixture')))
  assert(!await p.request(req('http://localhost:12345','one','private=fixture')))
  assert(!await p.request(req(origin,'one','private=fixture','POST')))
})
test('prompt history reads are limited to the fixture folders and an admitted instance',()=>{
  const p=workspacePolicy({origin,project}),input=creation('own')
  const route=key=>`/api/storage/instances/${encodeURIComponent(key)}`
  assert(!p.allows('GET',route(project)))
  p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
  assert(p.allows('GET',route(project)))
  assert(p.allows('GET',route('one')))
  assert(!p.allows('GET',route('D:/other')))
  assert(!p.allows('PUT',route(project),{}))
})
test('the fetched creation is validated and admitted before browser delivery',async()=>{
  for(const valid of [true,false]){
    const p=workspacePolicy({origin,project}),input=creation('own');p.allows('POST','/api/workspaces',input)
    let fulfilled=false
    const route={request:()=>({postDataJSON:()=>input}),fetch:async options=>{
      assert.equal(options.maxRedirects,0);assert.equal(options.timeout,30000)
      return {ok:()=>true,url:()=>origin,body:async()=>Buffer.from(JSON.stringify(response('one',valid?'own':'foreign')))}
    },fulfill:async()=>{assert(p.workspaces.has('one'));fulfilled=true}}
    if(valid)assert.deepEqual(await fulfillWorkspaceCreation(route,p),{workspaceId:'one',admittedBeforeFulfill:true})
    else await assert.rejects(fulfillWorkspaceCreation(route,p))
    assert.equal(fulfilled,valid)
  }
})
test('the Android benchmark may submit only its exact prompt on an owned session',()=>{
  const androidPrompt='private Android fixture text', p=workspacePolicy({origin,project,androidPrompt})
  const input=creation('own')
  p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
  const route='/workspaces/one/instance/api/session/ses_existing/prompt'
  assert(p.allows('POST',route,{text:androidPrompt}))
  assert(!p.allows('POST',route,{text:'foreign'}))
  assert(!p.allows('POST',route,{text:androidPrompt,files:[]}))
  assert(!p.allows('POST',route.replace('/one/','/foreign/'),{text:androidPrompt}))
  assert(!p.allows('POST',route.replace('ses_existing','ses_another'),{text:androidPrompt}))
})

test('Mission control is admitted only to the recorded lifecycle fixture target',()=>{
  for(const missions of [false,true]){
    const p=workspacePolicy({origin,project,missions}),input=creation('own')
    p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
    const path='/api/workspaces/one/missions/gamma/control'
    const intent={action:'pause',expectedRevision:7,requestId:'a8df8d99-9f05-42e9-8ba6-5558eb68a166',graceful:true}
    assert.equal(p.allows('POST',path,intent),missions)
    assert(!p.allows('POST',path.replace('/one/','/outside/'),intent))
    assert(!p.allows('POST',path.replace('/gamma/','/another/'),intent))
    assert(!p.allows('POST',path,{...intent,action:'stop'}))
    assert(!p.allows('POST',path,{...intent,expectedRevision:0}))
  }
})
test('only the Missions fixture reads its three Mission maps',async()=>{
  const map=id=>`/api/workspaces/one/missions/v3/${id}/map`
  const fixture=missionsFixture({project})
  for(const missions of [false,true]){
    const p=workspacePolicy({origin,project,missions}),input=creation('own')
    assert(!p.allows('GET',map('gamma')))
    p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
    assert.equal(p.allows('GET','/api/workspaces/one/missions/v3/summaries'),missions)
    for(const id of ['alpha','beta','gamma'])assert.equal(p.allows('GET',map(id)),missions)
    for(const read of ['active','ses_actor/form','ses_actor/permission'])
      assert.equal(p.allows('GET',`/workspaces/one/instance/api/session/${read}`),missions)
    assert(!p.allows('GET',map('other')))
    assert(!p.allows('POST',map('gamma'),{}))
    assert(!p.allows('GET',map('gamma').replace('/one/','/outside/')))
  }
  const request=()=>({method:()=>'GET',postDataJSON:()=>null})
  assert(await fixture.route({request,fulfill:async({json})=>{
    assert.equal(json.mission.id,'gamma')
    assert.equal(json.mission.plan.length,52)
  }},map('gamma')))
})
test('mobile and history search read the project identity for their own checkout',()=>{
  const route='/workspaces/one/instance/api/location'
  for(const options of [{mobilePreferences:true},{historySearch:true}]){
    const p=workspacePolicy({origin,project,smoke:true,...options}),input=creation('own')
    const read=(query,url=route)=>p.allows('GET',url,null,{query:new URLSearchParams(query)})
    const here={'location[directory]':project}
    assert(!read(here))
    p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
    assert(read(here))
    assert(!read(here,route.replace('/one/','/other/')))
    assert(!read({'location[directory]':'/other'}))
    assert(!read({...here,other:'x'}))
    assert(!read({directory:project}))
  }
})
test('only the mobile conversation reads the linked session tail with the fixture page bounds',()=>{
  const route='/workspaces/one/instance/api/session/ses_linked_next/message'
  for(const [smoke,mobilePreferences,expected] of [[true,true,true],[true,false,false],[false,true,false]]){
    const p=workspacePolicy({origin,project,smoke,mobilePreferences}),input=creation('own')
    const read=(params='limit=12&order=desc',url=route)=>p.allows('GET',url,null,{query:new URLSearchParams(params)})
    assert(!read())
    p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
    assert.equal(read(),expected)
    assert(!read('limit=13&order=desc'))
    assert(!read('limit=12&order=asc'))
    assert(!read('limit=12&order=desc&directory=other'))
    assert(!read(undefined,route.replace('/one/','/other/')))
    assert(!read(undefined,route.replace('ses_linked_next','ses_linked')))
  }
})
test('mobile recovery can read forms only on the affected workspace',()=>{
  const p=workspacePolicy({origin,project,smoke:true,mobilePreferences:true}),input=creation('own')
  const route='/workspaces/one/instance/api/form'
  p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
  assert(!p.allows('GET',route))
  p.restarting.add('one')
  assert(p.allows('GET',route))
  assert(!p.allows('GET',route.replace('/one/','/other/')))
  assert(!p.allows('GET',route,null,{query:new URLSearchParams({directory:project})}))
  assert(!p.allows('POST',route))
  p.restarting.clear()
  assert(!p.allows('GET',route))
})
test('mobile menu instruction sync is scoped to the existing session and exact project',async()=>{
  const voice='/workspaces/one/instance/api/experimental/session/ses_existing/instructions/entries/codenomad.voice-mode'
  const placement=voice.replace('voice-mode','session-placement')
  const query=new URLSearchParams({directory:project})
  for(const menuPrompt of [undefined,'fixture prompt']){
    const p=workspacePolicy({origin,project,smoke:true,mobilePreferences:true,menuPrompt}),input=creation('own')
    const remove=(route=voice,params=query)=>p.allows('DELETE',route,null,{query:params})
    assert(!remove())
    p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
    assert.equal(remove(),!!menuPrompt)
    assert(!remove(placement))
    assert(!remove(voice.replace('/one/','/other/')))
    assert(!remove(voice.replace('ses_existing','ses_another')))
    assert(!remove(voice,new URLSearchParams({directory:'other'})))
    assert(!remove(voice,new URLSearchParams({directory:project,extra:'1'})))
    assert(!p.allows('DELETE',voice,{value:'unexpected'},{query}))
    assert(!p.allows('PUT',voice,{value:'unexpected'},{query}))
    assert(!p.allows('PUT',placement,{value:'unexpected'},{query}))
    const req={url:()=>`${origin}${voice}?${query}`,method:()=> 'DELETE',allHeaders:async()=>({cookie:'fixture'}),
      postDataBuffer:()=>Buffer.from('null'),postDataJSON:()=>null}
    assert(!await p.request(req))
  }
})
test('the mobile menu scene admits only its queued prompt, fixture file and history write',()=>{
  const menuPrompt='fixture prompt',p=workspacePolicy({origin,project,menuPrompt}),input=creation('own')
  const route='/workspaces/one/instance/api/session/ses_existing/prompt'
  const draft={text:menuPrompt,delivery:'queue',resume:false,
    files:[{name:'mobile-menu.txt',uri:'data:text/plain;base64,bWVudSBmaWxl'}]}
  const storage=folder=>`/api/storage/instances/${encodeURIComponent(folder)}`
  const history={messageHistory:[menuPrompt],agentModelSelections:{}}
  assert(!p.allows('POST',route,draft))
  p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
  assert(p.allows('POST',route,draft))
  assert(!p.allows('POST',route,{...draft,delivery:'steer'}))
  assert(!p.allows('POST',route,{...draft,files:[]}))
  assert(!p.allows('POST',route.replace('ses_existing','ses_another'),draft))
  assert(p.allows('PUT',storage(project),history))
  assert(!p.allows('PUT',storage('D:/other'),history))
})
test('session inbox reads stay read-only on admitted fixture sessions',()=>{
  const p=workspacePolicy({origin,project}),input=creation('own')
  p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
  assert(p.allows('GET','/workspaces/one/instance/api/session/ses_existing/inbox'))
  assert(p.allows('GET','/workspaces/one/instance/api/session/ses_linked/inbox'))
  assert(!p.allows('DELETE','/workspaces/one/instance/api/session/ses_existing/inbox'))
  assert(!p.allows('GET','/workspaces/foreign/instance/api/session/ses_existing/inbox'))
  assert(!p.allows('GET','/workspaces/one/instance/api/session/ses_foreign/inbox'))
})
test('subsessions mode admits only fixture sub-session reads without widening inventory routes',()=>{
  for(const subsessions of [false,true]){
    const p=workspacePolicy({origin,project,subsessions}),input=creation('own')
    p.allows('POST','/api/workspaces',input);p.admit(input,response('one','own'),origin)
    for(const sid of ['ses_child','ses_linked_child','ses_child_live']){
      assert.equal(p.allows('GET',`/workspaces/one/instance/api/session/${sid}`),subsessions)
      assert.equal(p.allows('GET',`/api/workspaces/one/sessions/${sid}/permission-mode`),subsessions)
      assert.equal(p.allows('POST','/api/workspaces/one/session-history/window',{sessionID:sid}),subsessions)
      assert(!p.allows('POST',`/workspaces/one/instance/api/session/${sid}/prompt`,{text:'x'}))
    }
    assert(!p.allows('GET','/workspaces/one/instance/api/location'))
    assert(!p.allows('GET','/workspaces/one/instance/api/session/ses_foreign'))
  }
})
