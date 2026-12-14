import assert from 'node:assert/strict'
import {EventEmitter} from 'node:events'
import test from 'node:test'
import {controlsFixture} from './controls-fixture.mjs'
import {waitForRustOrigin} from './fixture-origin.mjs'
import {suspendedFormResponse} from './fixture-response.mjs'
import {FixtureStore} from './fixture-store.mjs'
import {historyPreview,historyResponse,seedHistory} from './launcher-history.mjs'

test('Rust startup waits for a complete stdout line across port digits',async()=>{
  const server=Object.assign(new EventEmitter(),{stdout:new EventEmitter(),stderr:new EventEmitter()})
  const origin=waitForRustOrigin(server)
  server.stdout.emit('data','starting\nhttp://127.0.0.1:543')
  server.stderr.emit('data','\nhttp://127.0.0.1:12345\n')
  server.stdout.emit('data','21\r')
  server.stdout.emit('data','\n')
  server.emit('close')
  assert.equal(await origin,'http://127.0.0.1:54321')
})

const session='ses_existing'
function history(){
  const records=new Map([session,'ses_another'].map(id=>[id,{title:id}]))
  const stores=new Map([...records.keys()].map(id=>[id,new FixtureStore(0)]))
  const context={stores,records,project:'main',linked:'linked',webSearch:true}
  seedHistory(context)
  const query=(method,directory,input)=>historyResponse(`/api/rpc/codenomad.session-pruning/${method}`,
    JSON.stringify({input}),{...context,directory}).output
  const ranked=(directory,cursor,includeTechnical=true)=>query('historyRanked',directory,
    {version:1,query:'Existing',limit:40,cursor,includeTechnical})
  const literal=()=>query('history','main',{sessionID:session,query:'Existing',purpose:'search',includeTechnical:true})
  const preview=hit=>historyPreview(stores.get(hit.sessionID),`message/${hit.messageID}`).data
  return {ranked,literal,preview,stores}
}

test('literal and ranked results keep their targets when the conversation grows',()=>{
  const {ranked,literal,preview,stores}=history()
  stores.get(session).append('assistant','Later reply')
  const {hits}=literal()
  assert.equal(hits[0].messageID,ranked('main').hits[0].messageID)
  assert.deepEqual(hits.map(hit=>hit.excerpt),[
    'Existing answer','Existing technical tool match','Existing reasoning match','Existing arguments only',
  ])
  for(const hit of hits){
    const part=preview(hit).content[hit.partIndex]
    assert.equal(part.type,hit.kind)
    assert(JSON.stringify(part).includes(hit.excerpt))
  }
})

test('linked results describe the actual user preview and optional tool part',()=>{
  const {ranked,preview}=history()
  const {hits,cursor}=ranked('linked')
  assert.equal(cursor,null)
  assert.deepEqual(hits.map(hit=>[hit.messageID,hit.excerpt]),[
    ['message-00000','Existing ranked destination'],['message-00001','Existing remote tool match'],
  ])
  assert.deepEqual(ranked('linked',undefined,false).hits,[hits[0]])
  for(const hit of hits){
    const row=preview(hit)
    assert.equal(hit.role,row.type)
    assert.equal(hit.createdAt,row.time.created)
    const part=row.content?.[hit.partIndex]
    assert.equal(hit.kind,part?.type??'text')
    assert((row.text??part.state.content[0].text).includes(hit.excerpt))
  }
})

test('ranked continuation opens a distinct, older stored answer',()=>{
  const {ranked,preview}=history()
  const first=ranked('main')
  assert(first.cursor)
  const next=ranked('main',first.cursor)
  const [recent]=first.hits,[older]=next.hits
  assert.equal(next.cursor,null)
  assert.deepEqual([recent.excerpt,older.excerpt],['Existing answer','Existing older result'])
  assert.notEqual(older.messageID,recent.messageID)
  assert(preview(older).time.created<preview(recent).time.created)
  for(const hit of [recent,older])assert.equal(preview(hit).content[hit.partIndex].text,hit.excerpt)
})

test('the suspended question has pending detail only once listed in its session',()=>{
  const form={id:'form-suspended',sessionID:session,fields:[{key:'hidden-answer',type:'string'}]}
  const list=`/api/session/${session}/form`
  const read=(path,pending)=>suspendedFormResponse(path,form,pending)
  assert.deepEqual(read(list,false),{data:[]})
  assert.equal(read(`${list}/${form.id}`,false),undefined)
  const [listed]=read(list,true).data
  assert.deepEqual(read(`${list}/${listed.id}`,true),{data:{...listed,state:{status:'pending'}}})
  assert.equal(read(`/api/session/ses_another/form/${listed.id}`,true),undefined)
})

const prompt={id:'msg_12345678901234567890123456',text:'Hello'}
async function withControls(check){
  const store=new FixtureStore(0)
  const mock=controlsFixture({records:new Map([[session,{time:{}}]]),stores:new Map([[session,store]]),
    streams:new Set(),project:'main',stats:{prompts:0}})
  const request=async(action,method='GET',body)=>{
    const url=new URL(`http://127.0.0.1/api/session/${session}/${action}`)
    const res={statusCode:200}
    let response
    assert(await mock.route({method},url,JSON.stringify(body),value=>{response=value},res))
    assert.equal(res.statusCode,200,action)
    return response.data
  }
  try{await check(request,store)}finally{mock.close()}
}

test('the prompt receipt identifies the committed user message',()=>withControls(async(request,store)=>{
  const receipt=await request('prompt','POST',prompt)
  const user=store.window({kind:'latest'}).messages.find(row=>row.type==='user')
  assert.deepEqual([receipt.id,user.id,user.text],[prompt.id,prompt.id,prompt.text])
}))

for(const method of ['POST','DELETE'])test(`live form can be read and settled via ${method}`,()=>withControls(async request=>{
  await request('prompt','POST',prompt)
  const live=(await request('form')).find(form=>form.id==='form_live')
  const route=`form/${live.id}`
  assert.deepEqual(await request(route),{...live,state:{status:'pending'}})
  const answer={value:'Live response'}
  await request(route,method,method==='POST'?{answer}:undefined)
  assert.deepEqual((await request(route)).state,method==='POST'?{status:'answered',answer}:{status:'cancelled'})
  assert.deepEqual((await request('form')).map(form=>form.id),['form_answer','form_cancel'])
}))
