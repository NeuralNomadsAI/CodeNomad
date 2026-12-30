import assert from 'node:assert/strict'
import {test} from 'node:test'
import {mkdir,mkdtemp,readFile,writeFile,rm} from 'node:fs/promises'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import ts from 'typescript'
import {GITHUB_STARS_URL,bundleAssetPaths,githubStarsResponse,workspacePolicy,fulfillWorkspaceCreation} from './web-workspace-policy.mjs'
import {gitImageReadAllowed} from './web-git-images.mjs'

const origin='http://127.0.0.1:12345',project='D:/private/projects/synthetic'
async function handler(file,assets,{connected=true,nextPage,inventory,missions=false,admitted=true,historySearch=false}={}){
  const text=await readFile(new URL(file,import.meta.url),'utf8'),ast=ts.createSourceFile(file,text,ts.ScriptTarget.Latest,true,ts.ScriptKind.JS),callbacks=[]
  const visit=node=>{if(ts.isCallExpression(node)&&ts.isPropertyAccessExpression(node.expression)&&node.expression.name.text==='route'&&node.arguments[0]?.text==='**/*')callbacks.push(node.arguments[1]);ts.forEachChild(node,visit)};visit(ast)
  assert.equal(callbacks.length,1);assert(ts.isArrowFunction(callbacks[0]))
  const policy=workspacePolicy({origin,project,assets,missions,smoke:file==='web-smoke.mjs',historySearch}),input={path:project,requestId:'owned'}
  if(admitted){
    policy.allows('POST','/api/workspaces',input)
    policy.admit(input,{id:'one',requestId:'owned',location:{directory:project}},origin)
  }
  const scope={assert,GITHUB_STARS_URL,githubStarsResponse,url:new URL(origin),values:{connected,project,mobile:!!nextPage},policy,assets,routes:[],errors:[],
    proof:{refused:[]},inflightRoutes:new Set(),isShutdownError:()=>false,failRoute:error=>{throw error},
    forbiddenRequests:[],fulfillWorkspaceCreation,record:{requests:[],forbidden:[],errors:[]},stamp:()=>1,forbidRelease:false,
    missions:null,holdOlder:null,holdAnchor:null,holdPreview:null,outlineGate:null,metaGate:null,holdRecall:false,nextPage,inventory,path,linkedReads:[],failLinkedPage:false}
  const callback=new Function(...Object.keys(scope),`return (${callbacks[0].getText(ast)})`)(...Object.values(scope))
  return async(method,pathname,{cookie='private=fixture',body,base=origin,raw=JSON.stringify(body),type='application/json'}={})=>{
    let disposition
    const request=()=>({url:()=>new URL(pathname,base).href,method:()=>method,postDataJSON:()=>raw&&JSON.parse(raw),
      postDataBuffer:()=>raw?Buffer.from(raw):null,allHeaders:async()=>({cookie,'content-type':type})})
    await callback({request,fulfill:async reply=>{disposition=reply},continue:async()=>{disposition='continued'},abort:async()=>{disposition='aborted'},fetch:async()=>{throw Error('The boundary reproduction must never use the network')}})
    return disposition
  }
}
test('mobile drawers and Missions simulate Status on the admitted session and exact checkout without forwarding',async()=>{
  const drawers=await handler('web-mobile-drawers.mjs',new Set())
  const fresh=await handler('web-mobile-drawers.mjs',new Set(),{admitted:false})
  const restore=await handler('web-restore.mjs',new Set())
  const missions=await handler('web-smoke.mjs',new Set(),{missions:true})
  const base='/api/workspaces/one/',session=base+'sessions/ses_existing/'
  const location={directory:project},inventory={location,data:[]},linked=project.replace('/synthetic','/linked')
  const cases=[
    [session+'goal',null,{status:'goal',goal:null}],
    [session+'automations',null,{status:'ok',automations:[]}],
    [base+'background-shells','directory',inventory],
    [base+'plugin-controls','directory',{location,runtime:[],configured:{rules:[],sources:[]},controls:[],targets:[]}],
    [base+'integrations','directory',{location,catalog:{state:'fresh'},integrations:[]}],
    ['/workspaces/one/instance/api/mcp','location[directory]',inventory],
  ]
  const reads=cases.map(([path,key])=>key?`${path}?${new URLSearchParams({[key]:project})}`:path)
  assert.deepEqual(await Promise.all(reads.map(path=>drawers('GET',path))),cases.map(([,,json])=>({json})))
  for(const [index,url] of reads.entries()){
    const [path,key]=cases[index]
    assert.equal(await fresh('GET',url),'aborted')
    assert.equal(await restore('GET',url),'aborted')
    assert.deepEqual(await missions('GET',url),{json:cases[index][2]})
    assert.equal(await missions('GET',url,{cookie:''}),'aborted')
    assert.equal(await missions('GET',url.replace('/one/','/foreign/')),'aborted')
    assert.equal(await drawers('GET',url,{cookie:''}),'aborted')
    assert.equal(await drawers('GET',url,{base:'http://localhost:12345'}),'aborted')
    assert.equal(await drawers('GET',url.replace('/one/','/foreign/')),'aborted')
    for(const method of ['POST','PATCH','DELETE','HEAD'])assert.equal(await drawers(method,url),'aborted')
    if(key){
      for(const query of ['',`${key}=foreign`,`${key}=${project}&${key}=${project}`,`${key}=${project}&other=1`,
        `${key}=${linked}`,`${key==='directory'?'location[directory]':'directory'}=${project}`])
        assert.equal(await drawers('GET',`${path}?${query}`),'aborted')
    }else{
      assert.equal(await drawers('GET',path.replace('ses_existing','ses_another')),'aborted')
      assert.equal(await drawers('GET',path+'?directory='+project),'aborted')
    }
  }
  assert.equal(await drawers('GET',base+'missions/calendars'),'aborted')
})
for(const file of ['web-smoke.mjs','web-restore.mjs'])test(`${file}: launcher reads and recent writes are simulated only for the private fixture`,async()=>{
  const route=await handler(file,new Set())
  const state='/api/storage/state/ui',body={recentFolders:[{path:project,lastAccessed:1234}]}
  const fresh=await handler(file,new Set(),{admitted:false})
  assert.deepEqual(await fresh('GET','/api/sidecars'),{json:{sidecars:[]}})
  assert.deepEqual(await fresh('GET','/api/direct/threads'),{json:{threads:[]}})
  assert.equal(await fresh('PATCH',state,{body}),'aborted')
  assert.deepEqual(await route('GET','/api/sidecars'),{json:{sidecars:[]}})
  assert.deepEqual(await route('GET','/api/direct/threads'),{json:{threads:[]}})
  assert.equal(workspacePolicy({origin,project}).allows('GET','/api/direct/threads'),false)
  assert.deepEqual(await route('PATCH',state,{body}),{json:body})
  assert.equal(await route('PATCH',state,{body,type:'text/plain'}),'aborted')
  for(const [method,path] of [['GET','/api/sidecars'],['GET','/api/direct/threads'],['PATCH',state]]){
    for(const options of [{cookie:''},{base:'http://localhost:12345'}])
      assert.equal(await route(method,path,{body,...options}),'aborted')
    assert.equal(await route(method,path+'?extra=1',{body}),'aborted')
  }
  for(const method of ['POST','PATCH','DELETE','HEAD'])
    assert.equal(await route(method,'/api/direct/threads'),'aborted')
  for(const path of ['/api/direct/threads/dth_1','/api/direct/threads/dth_1/replies','/api/direct/threads/dth_1/read']){
    assert.equal(await route('GET',path),'aborted')
    assert.equal(await route('POST',path,{body:{}}),'aborted')
  }
  for(const invalid of [{...body,locale:'fr'},{recentFolders:[]},{recentFolders:[...body.recentFolders,...body.recentFolders]},
    ...[{path:'foreign'},{lastAccessed:-1},{lastAccessed:1.5},{extra:1}].map(change=>({recentFolders:[{...body.recentFolders[0],...change}]}))])
    assert.equal(await route('PATCH',state,{body:invalid}),'aborted')
  for(const raw of ['{',' '.repeat(32768)+JSON.stringify(body)])
    assert.equal(await route('PATCH',state,{raw}),'aborted')
  if(file==='web-smoke.mjs'){
    const offline=await handler(file,new Set(),{connected:false})
    assert.equal(await offline('GET','/api/sidecars'),'aborted')
    assert.equal(await offline('GET','/api/direct/threads'),'aborted')
    assert.equal(await offline('PATCH',state,{body}),'aborted')
  }
})
test('connected smoke bounds startup reads to the admitted project, sessions and page size',async()=>{
  const route=await handler('web-smoke.mjs',new Set())
  const instance='/workspaces/one/instance/api/',workspace='/api/workspaces/one/'
  const recent=instance+'session/ses_existing/message?limit=12&order=desc'
  const files=workspace+'files?path=.&directory='+project
  for(const path of [recent,files,instance+'session/active?paginated=1',workspace+'session-favorites']){
    assert.equal(await route('GET',path),'continued')
    assert.equal(await route('GET',path,{cookie:''}),'aborted')
    assert.equal(await route('GET',path.replace('/one/','/other/')),'aborted')
    assert.equal(await route('GET',path+(path.includes('?')?'&':'?')+'other=1'),'aborted')
    assert.equal(await route('POST',path),'aborted')
  }
  for(const path of [recent.replace('12','200'),recent.replace('desc','asc'),recent.replace('existing','foreign'),
    files.replace(project,'other'),files.replace('path=.','path=..')])assert.equal(await route('GET',path),'aborted')
  const agent=instance+'agent?location[directory]='+project
  assert.deepEqual(await route('GET',agent),{json:{data:[]}})
  assert.equal(await route('GET',agent.replace(project,'other')),'aborted')
  assert.equal(await route('GET',agent,{cookie:''}),'aborted')
  assert.equal(await route('GET',agent.replace('/one/','/other/')),'aborted')
})
test('the smoke fallback cannot reopen the linked folder refused by Git images',async()=>{
  const directory=path.join(path.dirname(project),'linked')
  const files='/api/workspaces/one/files?'+new URLSearchParams({path:'.',directory})
  const req={url:()=>origin+files,method:()=>'GET',allHeaders:async()=>({cookie:'private=fixture'})}
  assert.equal(await gitImageReadAllowed(req,{origin,project,workspaces:new Set(['one'])}),false)
  const fallback=await handler('web-smoke.mjs',new Set())
  assert.equal(await fallback('GET',files),'aborted')
  const search=await handler('web-smoke.mjs',new Set(),{historySearch:true})
  assert.equal(await search('GET',files),'continued')
  assert.equal(await search('GET',files+'&extra=1'),'aborted')
})
test('Missions supplies calendars and coordinator goal only on its authenticated workspace',async()=>{
  const route=await handler('web-smoke.mjs',new Set(),{missions:true})
  const normal=await handler('web-smoke.mjs',new Set())
  for(const [suffix,json] of [['missions/calendars',{calendars:[]}],['sessions/ses_existing/goal',{status:'goal',goal:null}]]){
    const path='/api/workspaces/one/'+suffix
    assert.deepEqual(await route('GET',path),{json})
    assert.equal(await normal('GET',path),'aborted')
    assert.equal(await route('GET',path,{cookie:''}),'aborted')
    assert.equal(await route('GET',path,{base:'http://localhost:12345'}),'aborted')
    assert.equal(await route('GET',path+'?directory=foreign'),'aborted')
    assert.equal(await route('GET',path.replace('/one/','/foreign/')),'aborted')
    assert.equal(await route('POST',path),'aborted')
  }
  assert.equal(await route('GET','/api/workspaces/one/sessions/ses_another/goal'),'aborted')
})
for(const file of ['web-smoke.mjs','web-restore.mjs'])test(`${file}: real route callback closes every relay and mutation boundary`,async()=>{
  const assets=new Set(['/','/boot.js','/nested/bridge.js','/Inter-Regular.ttf']),route=await handler(file,assets)
  for(const method of ['POST','PUT','PATCH','DELETE','OPTIONS'])for(const address of ['/sidecars/foreign/action','/','/boot.js','/nested/bridge.js'])assert.equal(await route(method,address),'aborted',`${method} ${address}`)
  for(const address of ['/sidecars/foreign/action','/unknown.js','/nested/foreign.js','/nested/bridge.js/extra','/api','/workspaces','/api/session','/api/workspaces/foreign'])assert.equal(await route('GET',address),'aborted',address)
  for(const method of ['GET','HEAD'])for(const address of assets)assert.equal(await route(method,address,{cookie:''}),'continued',`${method} listed ${address}`)
  assert.equal(await route('HEAD','/api/meta'),'aborted')
  assert.equal(await route('GET','/boot.js',{base:'http://localhost:12345'}),'aborted','Another loopback origin is foreign')
  assert.equal(await route('GET','data:text/plain,foreign'),'aborted','Non-HTTP URLs have no bundle authority')
  assert.equal(await route('GET','/api/meta',{cookie:''}),'aborted','Protected reads require the fixture cookie')
  assert.equal(await route('GET','/api/meta'),'continued')
  for(const path of ['/api/workspaces/one/session-favorites?reconcile=1','/api/panel-scripts']){
    assert.equal(await route('GET',path),'continued',path)
    assert.equal(await route('GET',path,{cookie:''}),'aborted')
    assert.equal(await route('GET',path,{base:'http://localhost:12345'}),'aborted')
    assert.equal(await route('POST',path),'aborted')
  }
  for(const path of ['/api/workspaces/foreign/session-favorites?reconcile=1',
    '/api/workspaces/one/session-favorites?reconcile=0','/api/workspaces/one/session-favorites?reconcile=1&reconcile=1',
    '/api/workspaces/one/session-favorites?reconcile=1&other=1','/api/panel-scripts?other=1','/api/panel-scripts/catalog']){
    assert.equal(await route('GET',path),'aborted',path)
  }
  assert.equal(await route('GET','/workspaces/one/instance/api/session/ses_existing'),'continued')
  assert.equal(await route('POST','/workspaces/one/instance/api/session/ses_existing/prompt',{body:{text:'forbidden'}}),'aborted')
   assert.equal(await route('POST','/api/workspaces/one/session-history/window',{body:{sessionID:'ses_existing'}}),'continued')
  assert.equal(await route('GET','/api/workspaces/one/missions/v3/summaries'),'aborted')
  assert.equal(await route('POST','/api/workspaces/one/creation/release',{body:{requestId:'owned'}}),'continued')
  assert.equal(await route('DELETE','/api/workspaces/one'),'continued')
  assert.equal(await route('POST','/api/workspaces/one/creation/release',{body:{requestId:'foreign'}}),'aborted')
  if(file==='web-smoke.mjs'){
    const offline=await handler(file,assets,{connected:false})
    assert.equal(await offline('GET','/api/meta'),'aborted')
    assert.equal(await offline('GET','/boot.js'),'continued')
  }
})
test('mobile search reaches an off-page session before the main continuation and background inventory',async()=>{
  const nextPage=Promise.withResolvers(),inventory=Promise.withResolvers()
  const route=await handler('web-smoke.mjs',new Set(),{nextPage,inventory})
  const sessions='/workspaces/one/instance/api/session?'
  const projectWide=sessions+'project=fixture_project'
  const delivered=[]
  const pending=[sessions+'cursor=main',projectWide].map(url=>route('GET',url).then(result=>delivered.push(result)))
  try{
    const linked=path.join(path.dirname(project),'linked')
    assert.equal(await route('GET',sessions+new URLSearchParams({cursor:'next',directory:linked})),'continued')
    assert.equal(await route('GET',sessions+new URLSearchParams({search:'Another session',directory:project})),'continued')
    assert.equal(await route('GET',projectWide+'&search=Another+session'),'continued')
    assert.deepEqual(delivered,[])
  }finally{nextPage.resolve();inventory.resolve()}
  await Promise.all(pending)
  assert.deepEqual(delivered,['continued','continued'])
})
test('static authority comes from exact safe paths in the owned bundle manifest',async()=>{
  const target=fileURLToPath(new URL('../../target/',import.meta.url));await mkdir(target,{recursive:true})
  const directory=await mkdtemp(path.join(target,'web-policy-manifest-')),file=path.join(directory,'bundle-manifest.json')
  const put=files=>writeFile(file,JSON.stringify({generator:'scripts/rune/bundle-web.mjs',files:files.map(file=>({file}))}))
  try{
    await put(['boot.js','nested/bridge.js','Inter-Regular.ttf'])
    assert.deepEqual([...await bundleAssetPaths(directory)],['/','/boot.js','/nested/bridge.js','/Inter-Regular.ttf'])
    for(const files of [[],['../sidecars/action'],['/api/meta'],['api/meta'],['nested\\escape.js'],['boot.js','boot.js']]){await put(files);await assert.rejects(bundleAssetPaths(directory))}
  }finally{assert.equal(path.dirname(directory),path.resolve(target));await rm(directory,{recursive:true,force:true})}
})
