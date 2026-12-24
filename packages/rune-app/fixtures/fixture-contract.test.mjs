import assert from 'node:assert/strict'
import {EventEmitter} from 'node:events'
import test from 'node:test'
import {controlsFixture} from './controls-fixture.mjs'
import {waitForRustOrigin} from './fixture-origin.mjs'
import {suspendedFormResponse} from './fixture-response.mjs'
import {FixtureStore} from './fixture-store.mjs'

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
