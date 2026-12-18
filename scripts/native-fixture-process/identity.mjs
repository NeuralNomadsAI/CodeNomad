import {execFile} from 'node:child_process'
import {readFile} from 'node:fs/promises'
import {promisify} from 'node:util'
import {fixtureJobBin,powershellBin,psSystemBin} from './binaries.mjs'

const execFileAsync=promisify(execFile)

const identityCache=new Map()
const identityCacheGen=new Map()
const inFlightCachedIdentity=new Map()
let identityGen=0
let inFlightTable=null
let selfIdentityPromise=null

export function evictCachedIdentity(pid){
  identityCache.delete(pid)
}

export function pidAlive(pid){
  if(!Number.isSafeInteger(pid)||pid<=0)return false
  try{process.kill(pid,0);return true}catch(error){return error.code==='EPERM'}
}

export async function probeViaNativeHelper(pid){
  const jobBin=fixtureJobBin()
  if(!jobBin)return null
  try{
    const {stdout}=await execFileAsync(jobBin,['--probe-pid',String(pid)],{timeout:5000,windowsHide:true,maxBuffer:4*1024*1024})
    const parsed=JSON.parse(stdout.trim())
    if(parsed?.status==='dead')return {status:'dead',identity:null}
    if(parsed?.status==='ok'&&typeof parsed.startId==='string'&&parsed.startId.length>0){
      return {
        status:'ok',
        identity:{
          ppid:Number.isSafeInteger(parsed.ppid)?parsed.ppid:(pid===process.pid?process.ppid:null),
          startId:parsed.startId,
          createdAt:BigInt(parsed.createdAt??parsed.startId),
          exe:typeof parsed.exe==='string'?parsed.exe:null,
          cwd:typeof parsed.cwd==='string'?parsed.cwd:null,
          argv:Array.isArray(parsed.argv)?parsed.argv:null,
        },
      }
    }
    return {status:'unknown',identity:null}
  }catch{
    return {status:pidAlive(pid)?'unknown':'dead',identity:null}
  }
}

async function queryOsIdentity(pid){
  if(process.platform==='linux'){
    try{
      const statText=await readFile(`/proc/${pid}/stat`,'utf8')
      const closeParen=statText.lastIndexOf(')')
      if(closeParen<0)return {status:pidAlive(pid)?'unknown':'dead',identity:null}
      const fields=statText.slice(closeParen+2).trim().split(/\s+/)
      const ppid=Number(fields[1])
      const startId=fields[19]
      if(!Number.isSafeInteger(ppid)||ppid<=0||!startId||!/^\d+$/.test(startId)){
        return {status:pidAlive(pid)?'unknown':'dead',identity:null}
      }
      return {status:'ok',identity:{ppid,startId,createdAt:BigInt(startId)}}
    }catch(error){
      if(error?.code==='ENOENT'||!pidAlive(pid))return {status:'dead',identity:null}
      return {status:'unknown',identity:null}
    }
  }
  if(process.platform==='win32'){
    // Native Win32 OpenProcess + GetExitCodeProcess + GetProcessTimes + QueryFullProcessImageNameW
    // via codenomad-fixture-job (~2 ms, zero PowerShell/WMI on the admission path).
    const native=await probeViaNativeHelper(pid)
    if(native)return native
    return {status:pidAlive(pid)?'unknown':'dead',identity:null}
  }
  if(process.platform==='darwin'){
    const native=await probeViaNativeHelper(pid)
    if(native)return native
  }
  const psBin=psSystemBin()
  if(!psBin)return {status:'unknown',identity:null}
  try{
    const {stdout}=await execFileAsync(psBin,['-o','ppid=,lstart=','-p',String(pid)],{env:{LC_ALL:'C'},timeout:15000})
    const trimmed=stdout.trim()
    const match=/^(\d+)\s+(.+)$/.exec(trimmed)
    if(!match)return {status:pidAlive(pid)?'unknown':'dead',identity:null}
    const ppid=Number(match[1])
    const startId=match[2].trim()
    const parsed=Date.parse(startId)
    if(!Number.isSafeInteger(ppid)||ppid<=0||!startId||!Number.isFinite(parsed)){
      return {status:pidAlive(pid)?'unknown':'dead',identity:null}
    }
    return {status:'ok',identity:{ppid,startId,createdAt:BigInt(parsed)}}
  }catch{
    return {status:pidAlive(pid)?'unknown':'dead',identity:null}
  }
}

export async function probeProcessIdentity(pid,{refresh=false}={}){
  if(!Number.isSafeInteger(pid)||pid<=0||!pidAlive(pid)){
    const gen=++identityGen
    identityCache.delete(pid)
    identityCacheGen.set(pid,gen)
    return {status:'dead',identity:null}
  }
  if(pid===process.pid){
    if(!selfIdentityPromise){
      selfIdentityPromise=queryOsIdentity(process.pid).then(res=>{
        if(res.status==='ok')return res
        selfIdentityPromise=null
        return res
      })
    }
    return selfIdentityPromise
  }
  if(!refresh&&identityCache.has(pid)){
    return {status:'ok',identity:identityCache.get(pid)}
  }
  if(!refresh&&inFlightCachedIdentity.has(pid)){
    return inFlightCachedIdentity.get(pid)
  }
  // Always start a fresh OS observation on refresh=true so admission probes never coalesce
  // with an earlier probe that began before the socket was observed.
  const gen=++identityGen
  const task=(async()=>{
    const res=await queryOsIdentity(pid)
    const latestGen=identityCacheGen.get(pid)??0
    if(gen>=latestGen){
      identityCacheGen.set(pid,gen)
      if(res.status==='ok'){
        if(identityCache.size>512){identityCache.clear();identityCacheGen.clear()}
        identityCache.set(pid,res.identity)
        identityCacheGen.set(pid,gen)
      }else if(res.status==='dead'){
        identityCache.delete(pid)
      }
    }
    return res
  })()
  if(!refresh){
    inFlightCachedIdentity.set(pid,task)
    try{return await task}finally{if(inFlightCachedIdentity.get(pid)===task)inFlightCachedIdentity.delete(pid)}
  }
  return task
}

export async function processIdentityOf(pid,{refresh=false}={}){
  const res=await probeProcessIdentity(pid,{refresh})
  return res.status==='ok'?res.identity:null
}

export async function processTableSnapshot(){
  if(inFlightTable)return inFlightTable
  const task=(async()=>{
    if(process.platform==='win32'){
      const powershell=powershellBin()
      if(!powershell)return null
      try{
        const {stdout}=await execFileAsync(powershell,['-NoProfile','-NonInteractive','-Command','[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);Get-CimInstance Win32_Process | ForEach-Object { if ($_.CreationDate) { "$($_.ProcessId)|$($_.ParentProcessId)|$([int64]($_.CreationDate.ToUniversalTime().Ticks/10000))|$($_.ExecutablePath)|$($_.CommandLine -replace \'[\\r\\n]+\',\' \')" } }'],{timeout:15000,windowsHide:true,maxBuffer:16*1024*1024})
        const table=new Map()
        for(const line of stdout.split(/\r?\n/)){
          const p1=line.indexOf('|');if(p1<0)continue
          const p2=line.indexOf('|',p1+1);if(p2<0)continue
          const p3=line.indexOf('|',p2+1);if(p3<0)continue
          const p4=line.indexOf('|',p3+1);if(p4<0)continue
          const pid=Number(line.slice(0,p1).trim())
          const ppid=Number(line.slice(p1+1,p2).trim())
          const startId=line.slice(p2+1,p3).trim()
          const exe=line.slice(p3+1,p4).trim()||null
          const commandLine=line.slice(p4+1)
          if(Number.isSafeInteger(pid)&&pid>0&&Number.isSafeInteger(ppid)&&ppid>=0&&startId&&/^\d+$/.test(startId)){
            table.set(pid,{ppid,startId,createdAt:BigInt(startId),exe,commandLine})
          }
        }
        return table.size>0?table:null
      }catch{return null}
    }
    const psBin=psSystemBin()
    if(!psBin)return null
    try{
      const {stdout}=await execFileAsync(psBin,['-ax','-o','pid=,ppid=,lstart='],{env:{LC_ALL:'C'},timeout:8000,maxBuffer:8*1024*1024})
      const table=new Map()
      for(const line of stdout.split(/\r?\n/)){
        const match=/^\s*(\d+)\s+(\d+)\s+(.+?)\s*$/.exec(line)
        if(!match)continue
        const pid=Number(match[1]),ppid=Number(match[2]),startId=match[3].trim()
        const parsed=Date.parse(startId)
        if(Number.isSafeInteger(pid)&&pid>0&&Number.isSafeInteger(ppid)&&ppid>=0&&startId&&Number.isFinite(parsed)){
          table.set(pid,{ppid,startId,createdAt:BigInt(parsed)})
        }
      }
      return table.size>0?table:null
    }catch{return null}
  })()
  inFlightTable=task
  try{return await task}finally{if(inFlightTable===task)inFlightTable=null}
}

export async function isPidInOwnedTree(peerPid,rootPid,expectedRootStartId,maxDepth=8){
  if(!Number.isSafeInteger(peerPid)||peerPid<=0||!Number.isSafeInteger(rootPid)||rootPid<=0)return null
  const lookup=pid=>processIdentityOf(pid,{refresh:true})
  const peerInfo=await lookup(peerPid)
  if(!peerInfo)return null
  if(peerPid===rootPid){
    if(expectedRootStartId&&peerInfo.startId!==expectedRootStartId)return null
    return peerInfo.startId
  }
  const visited=new Set([peerPid])
  let childInfo=peerInfo
  for(let depth=0;depth<maxDepth;depth++){
    const parentPid=childInfo.ppid
    if(!Number.isSafeInteger(parentPid)||parentPid<=1||visited.has(parentPid))return null
    const parentInfo=await lookup(parentPid)
    if(!parentInfo)return null
    if(parentInfo.createdAt>childInfo.createdAt)return null
    if(parentPid===rootPid){
      if(expectedRootStartId&&parentInfo.startId!==expectedRootStartId)return null
      return peerInfo.startId
    }
    visited.add(parentPid)
    childInfo=parentInfo
  }
  return null
}
