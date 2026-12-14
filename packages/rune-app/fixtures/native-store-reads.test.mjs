import assert from 'node:assert/strict'
import test from 'node:test'
import {targetedReads} from './native-store-reads.mjs'

const project='/trial/project', id='ses_long'
const path='/workspaces/long/instance/api/session'
const first={lane:'rune-rust',method:'GET',path,status:200,query:`?directory=${project}&parentID=null&limit=200&order=desc`}
const placement={...first,path:`${path}/${id}`,query:'',placement:true}
const more={...first,query:'?cursor=page2&limit=200'}
const other={...more,path:'/workspaces/empty/instance/api/session'}
const stage=(stage,...reads)=>reads.map(row=>({...row,stage}))
const resume=stage('resume',first,placement)
const verify=stage('verify',first,placement)

test('automatic paging may follow direct restoration in either occurrence',()=>{
  const requests=[...resume,{...more,stage:'resume'},...stage('verify',other,first,placement,more)]
  assert.deepEqual(targetedReads(requests,id,project),{resume:1,verify:1})
})

test('a late lookup cannot hide a cursor traversal used to restore the saved session',()=>{
  assert.throws(()=>targetedReads([...resume,...stage('verify',first,more,placement)],id,project))
})

test('both stages require successful placement after the first page of the same workspace',()=>{
  for(const row of [{placement:false},{status:404},{lane:'rust-native'},{path:`${other.path}/${id}`}]){
    assert.throws(()=>targetedReads([...stage('resume',first,{...placement,...row}),...verify],id,project))
  }
  assert.throws(()=>targetedReads([...resume,...stage('verify',placement,first)],id,project))
  assert.throws(()=>targetedReads(resume,id,project))
})
