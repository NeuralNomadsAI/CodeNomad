import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {existsSync,lstatSync,realpathSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

const repoRoot=path.resolve(fileURLToPath(new URL('../..',import.meta.url)))

let cachedSystem32Dir=null

export const isUnc=value=>typeof value==='string'&&(/^[\\/]{2}/.test(value)||/^[\\/]{2}/.test(path.normalize(value)))

const envValue=(source,name)=>{
  if(!source)return undefined
  if(source===process.env)return source[name]
  const target=name.toLowerCase()
  for(const [k,v] of Object.entries(source)){
    if(k.toLowerCase()===target)return v
  }
  return undefined
}

export function resolveFixtureJobBinary(sourceEnv=process.env){
  const suffix=process.platform==='win32'?'.exe':''
  const expectedName=`codenomad-fixture-job${suffix}`
  const explicit=envValue(sourceEnv,'CODENOMAD_FIXTURE_JOB_EXE')
  const cargoTarget=envValue(sourceEnv,'CARGO_TARGET_DIR')
  const cargoCandidate=typeof cargoTarget==='string'&&cargoTarget.length>0&&!isUnc(cargoTarget)
    ?path.resolve(repoRoot,cargoTarget,'debug',expectedName)
    :null
  const candidates=[
    explicit,
    cargoCandidate,
    path.join(repoRoot,'target','debug',expectedName),
  ].filter(v=>typeof v==='string'&&v.length>0&&path.isAbsolute(v)&&!isUnc(v))
  for(const candidate of candidates){
    try{
      if(!existsSync(candidate))continue
      const info=lstatSync(candidate)
      if(info.isSymbolicLink()||!info.isFile())continue
      const resolved=realpathSync.native(candidate)
      if(path.basename(resolved).toLowerCase()!==expectedName.toLowerCase())continue
      return resolved
    }catch{}
  }
  return null
}

export function fixtureAttestationEnv(sourceEnv=process.env,{includeServerRoots=false}={}){
  const out={}
  const jobBin=resolveFixtureJobBinary(sourceEnv)
  if(jobBin)out.CODENOMAD_FIXTURE_JOB_EXE=jobBin
  if(includeServerRoots){
    const cargoTarget=envValue(sourceEnv,'CARGO_TARGET_DIR')
    if(typeof cargoTarget==='string'&&cargoTarget.length>0&&!isUnc(cargoTarget)){
      const abs=path.resolve(repoRoot,cargoTarget)
      if(path.isAbsolute(abs)&&!isUnc(abs))out.CARGO_TARGET_DIR=abs
    }
    const serverExe=envValue(sourceEnv,'RUNE_SERVER_EXE')
    if(typeof serverExe==='string'&&serverExe.length>0&&path.isAbsolute(serverExe)&&!isUnc(serverExe)){
      out.RUNE_SERVER_EXE=serverExe
    }
  }
  return out
}

export function fixtureJobBin(){
  return resolveFixtureJobBinary(process.env)
}

const system32Dir=()=>{
  if(cachedSystem32Dir)return cachedSystem32Dir
  const jobBin=fixtureJobBin()
  if(jobBin){
    try{
      const resolved=execFileSync(jobBin,['--system-dir'],{windowsHide:true,encoding:'utf8',timeout:5000}).trim()
      if(resolved&&/^[A-Za-z]:\\Windows\\System32$/i.test(resolved)&&existsSync(resolved)&&!lstatSync(resolved).isSymbolicLink()){
        const parent=path.win32.dirname(resolved)
        if(!lstatSync(parent).isSymbolicLink()){
          cachedSystem32Dir=resolved
          return cachedSystem32Dir
        }
      }
    }catch{}
  }
  const systemRoot='C:\\Windows'
  assert(existsSync(systemRoot)&&!lstatSync(systemRoot).isSymbolicLink(),`Expected non-symlink OS Windows directory at ${systemRoot}`)
  const system32=path.win32.join(systemRoot,'System32')
  assert(existsSync(system32)&&!lstatSync(system32).isSymbolicLink(),`Expected non-symlink System32 directory at ${system32}`)
  cachedSystem32Dir=system32
  return cachedSystem32Dir
}

export const netstatBin=()=>{
  const candidate=path.win32.join(system32Dir(),'netstat.exe')
  assert(existsSync(candidate)&&!lstatSync(candidate).isSymbolicLink(),`Expected system netstat executable at ${candidate}`)
  return candidate
}

export const powershellBin=()=>{
  try{
    const dir=system32Dir()
    const psDir=path.win32.join(dir,'WindowsPowerShell')
    const v1Dir=path.win32.join(psDir,'v1.0')
    const candidate=path.win32.join(v1Dir,'powershell.exe')
    for(const segment of [psDir,v1Dir,candidate]){
      if(!existsSync(segment)||lstatSync(segment).isSymbolicLink())return null
    }
    return candidate
  }catch{return null}
}

export const lsofBin=()=>{
  for(const candidate of ['/usr/sbin/lsof','/usr/bin/lsof']){
    if(existsSync(candidate))return candidate
  }
  throw Error('Expected system lsof executable at /usr/sbin/lsof or /usr/bin/lsof')
}

export const psSystemBin=()=>['/bin/ps','/usr/bin/ps'].find(candidate=>existsSync(candidate))
