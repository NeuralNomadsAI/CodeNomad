import assert from 'node:assert/strict'
import {createWriteStream} from 'node:fs'
import {writeFile} from 'node:fs/promises'
import path from 'node:path'
import {pipeline} from 'node:stream/promises'
import {setTimeout as delay} from 'node:timers/promises'
import {fixtureChildPid,hardKillFixtureChild,spawnFixtureChild,stopFixtureChild} from '../../../scripts/native-fixture-guards.mjs'
import {createAttestedFetch,createStreamRedactor,fixtureTarget,redactSecrets,withoutFixtureProxy} from '../../../scripts/native-fixture-http.mjs'
import {prepareRustFixtureLaunch} from '../../../scripts/native-fixture-environment.mjs'

const activeChildren=new Set()
const signalAborts=new Set()
const signalPreCleanups=new Set()
const signalCleanups=new Set()
const signalFinalizers=new Set()
let cleaningSignals=false,signalHooked=false
function updateSignalHooks(){
  const active=activeChildren.size+signalAborts.size+signalPreCleanups.size+signalCleanups.size+signalFinalizers.size>0
  if(active&&!signalHooked){signalHooked=true;process.on('SIGINT',onSignal);process.on('SIGTERM',onSignal)}
  else if(!active&&signalHooked){signalHooked=false;process.off('SIGINT',onSignal);process.off('SIGTERM',onSignal)}
}
function onSignal(signal){
  if(cleaningSignals)return
  cleaningSignals=true
  for(const abort of [...signalAborts])try{abort()}catch{}
  const finalizers=[...signalFinalizers]
  const teardown=(async()=>{
    await Promise.allSettled([...signalPreCleanups].map(cleanup=>cleanup()))
    while(activeChildren.size>0){
      const batch=[...activeChildren]
      for(const stop of batch)activeChildren.delete(stop)
      await Promise.allSettled(batch.map(stop=>stop()))
    }
    await Promise.allSettled([...signalCleanups].map(cleanup=>cleanup()))
  })()
  Promise.race([teardown,delay(10000,undefined,{ref:false})])
    .catch(()=>{})
    .then(()=>Promise.allSettled(finalizers.map(cleanup=>Promise.resolve().then(cleanup))))
    .then(results=>{
      for(const result of results){
        if(result.status==='rejected')console.error('Fixture cleanup failed:',result.reason)
        else if(typeof result.value==='function')try{result.value()}catch(error){console.error('Fixture cleanup failed:',error)}
      }
      process.exit(signal==='SIGINT'?130:143)
    })
}
export function fixtureShuttingDown(){return cleaningSignals}
export function registerFixtureChild(stop){
  if(cleaningSignals){
    void Promise.resolve().then(stop).catch(()=>{})
    throw Error('Fixture shutting down')
  }
  activeChildren.add(stop)
  updateSignalHooks()
  return ()=>{activeChildren.delete(stop);updateSignalHooks()}
}
export function onFixtureSignal(cleanup,abort,{beforeChildren=false,untilSettled=false}={}){
  if(abort)signalAborts.add(abort)
  const target=untilSettled?signalFinalizers:beforeChildren?signalPreCleanups:signalCleanups
  target.add(cleanup)
  updateSignalHooks()
  return ()=>{if(abort)signalAborts.delete(abort);target.delete(cleanup);updateSignalHooks()}
}

export async function until(check,label,ms=20000,signal){
  const end=Date.now()+ms
  do{
    signal?.throwIfAborted()
    const value=await check()
    if(value)return value
    await delay(50,undefined,{signal})
  }while(Date.now()<end)
  throw Error(`Timed out: ${label}`)
}

// Keep the full, separate child streams in the private profile for post-shutdown audits.
export function captureFixtureOutput(child,root,name){
  const files=['stdout','stderr'].map(stream=>path.join(root,`${name}.${stream}.log`))
  const done=Promise.allSettled([child.stdout,child.stderr].map((stream,index)=>
    pipeline(stream,createWriteStream(files[index],{flags:'wx',mode:0o600}))
  )).then(results=>{
    const errors=results.filter(result=>result.status==='rejected').map(result=>result.reason)
    if(errors.length)throw new AggregateError(errors,'Capturing fixture output failed')
  })
  void done.catch(()=>{})
  return {files,done}
}

export function launchFixture(binary,args,{cwd,env,shutdown,graceMs=3000,redact=[],gate=false,fixtureRoot}){
  assert(env,'An explicit fixture environment is required')
  assert(!cleaningSignals,'Fixture shutting down')
  assert(!(gate&&shutdown),'Fixture gate cannot be combined with stdin shutdown')
  const group=process.platform!=='win32'
  const child=spawnFixtureChild(binary,args,{cwd,env:withoutFixtureProxy(env),fixtureRoot,detached:group,graceMs,gate,windowsHide:true,stdio:[shutdown||gate?'pipe':'ignore','pipe','pipe']})
  const startedBy=new Date()
  let output='',stdout='',error,stopping
  const sanitize=text=>redactSecrets(text,redact)
  const outRedactor=createStreamRedactor(redact)
  const errRedactor=createStreamRedactor(redact)
  const appendOut=chunk=>{if(chunk){stdout=(stdout+chunk).slice(-1048576);output=(output+chunk).slice(-1048576)}}
  const appendErr=chunk=>{if(chunk){output=(output+chunk).slice(-1048576)}}
  const closed=new Promise(resolve=>{
    child.once('close',code=>{
      appendOut(outRedactor.flush())
      appendErr(errRedactor.flush())
      resolve(code)
    })
    child.once('error',cause=>{error=cause;resolve(1)})
  })
  const stop=close=>{
    stopping??=(async()=>{
      if(child.pid)await stopFixtureChild(child,closed,graceMs,2000,{
        group,startedBy,close:close??(shutdown?()=>child.stdin.end(shutdown):undefined),
      })
    })()
    return stopping
  }
  const untrack=registerFixtureChild(()=>stop())
  void closed.finally(untrack)
  child.stdout.on('data',data=>{appendOut(outRedactor.push(data))})
  child.stderr.on('data',data=>{appendErr(errRedactor.push(data))})
  child.stdin?.on('error',()=>{})
  const currentStdout=()=>stdout+outRedactor.peek()
  const currentOutput=()=>output+outRedactor.peek()+errRedactor.peek()
  return {child,pid:()=>fixtureChildPid(child),kill:()=>hardKillFixtureChild(child,closed),releaseGate:()=>child.releaseGate?.(),abortGate:()=>child.abortGate?.(),closed,redact:sanitize,output:currentOutput,stdout:currentStdout,ready:(match,ms)=>until(()=>{
    if(error)throw error
    assert(child.exitCode===null&&child.signalCode===null,`Fixture child exited: ${currentOutput().slice(-2000)}`)
    return match(currentStdout())
  },'owned listener',ms),async stop(close){
    try{await stop(close)}finally{untrack()}
  }}
}

export {rustOrigin} from './fixture-origin.mjs'

export function launchRustFixture(binary,args,options){
  const launch=prepareRustFixtureLaunch(args,options.env,options)
  return launchFixture(binary,launch.args,{...options,env:launch.env})
}

export async function signInFixture(origin,password,targetPid,{connections}={}){
  assert.match(origin,/^http:\/\/127\.0\.0\.1:\d+$/)
  assert(Number.isSafeInteger(targetPid)&&targetPid>0,'Attested target PID is required for signInFixture')
  const port=Number(new URL(origin).port)
  const attested=createAttestedFetch(origin,port,targetPid,{connections})
  try{
    const unauth=await attested(`${origin}/api/workspaces`,{signal:AbortSignal.timeout(15000)})
    assert.equal(unauth.status,401,'Workspace inventory requires authentication')
    const login=await attested(`${origin}/api/auth/login`,{
      method:'POST',headers:{'content-type':'application/json'},
      body:JSON.stringify({username:'codenomad',password}),signal:AbortSignal.timeout(15000),
    })
    assert.equal(login.status,200)
    const setCookie=login.headers.get('set-cookie')
    assert(setCookie,'Expected authenticated session cookie')
    const [pair]=setCookie.split(';')
    const eq=pair.indexOf('=')
    assert(eq>0,'Expected valid cookie pair')
    const cookieName=pair.slice(0,eq).trim()
    const cookieValue=pair.slice(eq+1).trim()
    const cookieHeader=`${cookieName}=${cookieValue}`
    const state={cookies:[{name:cookieName,value:cookieValue,domain:'127.0.0.1',path:'/',expires:-1,httpOnly:true,secure:false,sameSite:'Lax'}],origins:[]}
    const fetch=(pathname,{authenticated=true,...init}={})=>{
      const url=fixtureTarget(pathname,origin)
      assert(url,'Expected a path on the owned CodeNomad origin')
      const headers=new Headers(init.headers)
      if(authenticated)headers.set('cookie',cookieHeader)
      else headers.delete('cookie')
      return attested(url,{...init,headers,redirect:'error',signal:init.signal??AbortSignal.timeout(15000)})
    }
    const call=async(method,pathname,options={})=>{
      const headers=new Headers(options.headers)
      let body
      if(options.data!==undefined){
        headers.set('content-type','application/json')
        body=JSON.stringify(options.data)
      }
      const res=await fetch(pathname,{method,headers,body,signal:AbortSignal.timeout(options.timeout??15000)})
      const rawBody=Buffer.from(await res.arrayBuffer())
      return {
        status:()=>res.status,
        ok:()=>res.ok,
        headers:()=>Object.fromEntries(res.headers.entries()),
        text:async()=>rawBody.toString('utf8'),
        json:async()=>JSON.parse(rawBody.toString('utf8')),
        body:async()=>rawBody,
      }
    }
    return {
      fetch,
      get:(pathname,options)=>call('GET',pathname,options),
      post:(pathname,options)=>call('POST',pathname,options),
      put:(pathname,options)=>call('PUT',pathname,options),
      patch:(pathname,options)=>call('PATCH',pathname,options),
      delete:(pathname,options)=>call('DELETE',pathname,options),
      storageState:async(options={})=>{
        if(options?.path)await writeFile(options.path,JSON.stringify(state,null,2))
        return state
      },
      dispose:async()=>{await attested.close()},
    }
  }catch(error){
    await attested.close().catch(()=>{})
    throw error
  }
}
