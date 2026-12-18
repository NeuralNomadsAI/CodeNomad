import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {existsSync,lstatSync,readFileSync,realpathSync} from 'node:fs'
import {createRequire} from 'node:module'
import path from 'node:path'
import {fileURLToPath,pathToFileURL} from 'node:url'

const repoRoot=path.resolve(fileURLToPath(new URL('../..',import.meta.url)))
const repoRootReal=realpathSync.native(repoRoot)
const worktreesDir=path.dirname(repoRootReal)
const worktreeNodeModules=path.join(repoRoot,'node_modules')

function isWithin(root,target){
  const rel=path.relative(root,target)
  return rel===''||(Boolean(rel)&&!path.isAbsolute(rel)&&rel.split(path.sep)[0]!=='..')
}

function packageNameOf(specifier){
  const parts=specifier.split('/')
  return specifier.startsWith('@')?parts.slice(0,2).join('/'):parts[0]
}

export function sameWorktreeRepoAndManifests(dirA,dirB){
  const hash=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
  for(const rel of ['bun.lock','bunfig.toml','package.json',path.join('packages','opencode-plugins','package.json')]){
    const fileA=path.join(dirA,rel),fileB=path.join(dirB,rel)
    if(!existsSync(fileA)||!existsSync(fileB)||hash(fileA)!==hash(fileB))return false
  }
  const verifiedCommonGitDir=dir=>{
    const dirReal=realpathSync.native(dir)
    const dotGit=path.join(dirReal,'.git')
    if(!existsSync(dotGit)||lstatSync(dotGit).isDirectory())return null
    const raw=readFileSync(dotGit,'utf8').trim()
    const match=/^gitdir:\s*(.+)$/i.exec(raw)
    if(!match)return null
    const gitDir=realpathSync.native(path.resolve(dirReal,match[1].trim()))
    const commonFile=path.join(gitDir,'commondir')
    const backlinkFile=path.join(gitDir,'gitdir')
    if(!existsSync(commonFile)||!existsSync(backlinkFile))return null
    const commonDir=realpathSync.native(path.resolve(gitDir,readFileSync(commonFile,'utf8').trim()))
    const worktreesRoot=path.join(commonDir,'worktrees')
    if(!isWithin(worktreesRoot,gitDir)||gitDir===worktreesRoot)return null
    const backlinkDotGit=realpathSync.native(path.resolve(gitDir,readFileSync(backlinkFile,'utf8').trim()))
    if(backlinkDotGit!==dotGit)return null
    return commonDir
  }
  try{
    const gitA=verifiedCommonGitDir(dirA),gitB=verifiedCommonGitDir(dirB)
    return Boolean(gitA&&gitB&&gitA===gitB)
  }catch{return false}
}

export function stripFixtureServerSecrets(env){
  return Object.fromEntries(Object.entries(env??{}).filter(([key])=>
    !/^(CNRS_|CODENOMAD_SERVER_PASSWORD$|OPENCODE_SERVER_PASSWORD$)/i.test(key)
    &&!/(?:^|_)(PASSWORD|SECRET|TOKEN|API_KEY)$/i.test(key)))
}

export function worktreeDependencyRoots(nodeModulesDir=worktreeNodeModules){
  assert(existsSync(nodeModulesDir),'Worktree node_modules is required; parent checkout dependencies are forbidden')
  const rootReal=realpathSync.native(nodeModulesDir)
  const inWorktree=isWithin(repoRootReal,rootReal)
  // Worktrees created under .codenomad/worktrees may mount node_modules as a read-only junction/symlink
  // to a lockfile-identical sibling worktree (never the parent checkout).
  const inLockMatchedSibling=nodeModulesDir===worktreeNodeModules
    && lstatSync(worktreeNodeModules).isSymbolicLink()
    && path.basename(worktreesDir)==='worktrees'
    && path.basename(path.dirname(worktreesDir))==='.codenomad'
    && path.basename(rootReal)==='node_modules'
    && path.dirname(path.dirname(rootReal))===worktreesDir
    && sameWorktreeRepoAndManifests(repoRootReal,path.dirname(rootReal))
  assert(inWorktree||inLockMatchedSibling,
    `node_modules resolved outside repository boundary: ${rootReal}`)
  return {repoRootReal,nodeModulesReal:rootReal}
}

export function assertWorktreeModuleResolution(specifier,fromFile,nodeModulesDir=worktreeNodeModules){
  const {nodeModulesReal}=worktreeDependencyRoots(nodeModulesDir)
  const scopedRequire=createRequire(fromFile)
  const cjsResolved=realpathSync.native(scopedRequire.resolve(specifier))
  assert(isWithin(nodeModulesReal,cjsResolved)&&cjsResolved!==nodeModulesReal,
    `Dependency ${specifier} (CJS) from ${fromFile} resolved outside worktree node_modules: ${cjsResolved}`)
  const pkg=packageNameOf(specifier)
  const pkgJsonPath=realpathSync.native(scopedRequire.resolve(`${pkg}/package.json`))
  assert(isWithin(nodeModulesReal,pkgJsonPath)&&pkgJsonPath!==nodeModulesReal,
    `Package metadata for ${specifier} from ${fromFile} resolved outside worktree node_modules: ${pkgJsonPath}`)
  const pkgDir=path.dirname(pkgJsonPath)
  const manifest=JSON.parse(readFileSync(pkgJsonPath,'utf8'))
  const collectTargets=(value,out=[])=>{
    if(typeof value==='string'){out.push(value);return out}
    if(value&&typeof value==='object')for(const child of Object.values(value))collectTargets(child,out)
    return out
  }
  const subpath=specifier===pkg?'.':`./${specifier.slice(pkg.length+1)}`
  const exportEntry=manifest.exports&&typeof manifest.exports==='object'
    ?(Object.hasOwn(manifest.exports,subpath)?manifest.exports[subpath]:manifest.exports['.'])
    :manifest.exports
  const candidateTargets=[...collectTargets(exportEntry),manifest.module,manifest.main].filter(t=>typeof t==='string'&&!t.includes('*'))
  for(const target of candidateTargets){
    const abs=path.resolve(pkgDir,target)
    if(!existsSync(abs))continue
    const real=realpathSync.native(abs)
    assert(isWithin(nodeModulesReal,real)&&real!==nodeModulesReal,
      `Dependency ${specifier} entry ${target} from ${fromFile} resolved outside worktree node_modules: ${real}`)
  }
  return pathToFileURL(cjsResolved).href
}

export function resolveWorktreePackage(specifier,nodeModulesDir=worktreeNodeModules){
  const {nodeModulesReal:rootReal}=worktreeDependencyRoots(nodeModulesDir)
  const pkg=packageNameOf(specifier)
  const pkgDir=path.join(nodeModulesDir,...pkg.split('/'))
  assert(existsSync(path.join(pkgDir,'package.json')),
    `Worktree node_modules is missing ${pkg}; parent checkout dependencies are forbidden`)
  let resolvedPath
  const resolveLocalEntry=()=>{
    const subpath=specifier===pkg?'.':`./${specifier.slice(pkg.length+1)}`
    const scopedRequire=createRequire(path.join(pkgDir,'package.json'))
    return realpathSync.native(scopedRequire.resolve(subpath))
  }
  if(nodeModulesDir===worktreeNodeModules){
    const resolvedUrl=import.meta.resolve(specifier)
    if(resolvedUrl.startsWith('file://')){
      resolvedPath=realpathSync.native(fileURLToPath(resolvedUrl))
    }else if(resolvedUrl===specifier){
      resolvedPath=resolveLocalEntry()
    }else{
      assert.fail(`Dependency ${specifier} must resolve to a local file`)
    }
  }else{
    const scopedRequire=createRequire(path.join(path.dirname(nodeModulesDir),'package.json'))
    const raw=scopedRequire.resolve(specifier)
    resolvedPath=raw===specifier?resolveLocalEntry():realpathSync.native(raw)
  }
  assert(isWithin(rootReal,resolvedPath)&&resolvedPath!==rootReal,
    `Dependency ${specifier} resolved outside worktree node_modules: ${resolvedPath}`)
  return pathToFileURL(resolvedPath).href
}

const isUnc=value=>typeof value==='string'&&(/^[\\/]{2}/.test(value)||/^[\\/]{2}/.test(path.normalize(value)))
export const isLocalAbsolutePath=value=>typeof value==='string'&&value.length>0&&path.isAbsolute(value)&&!isUnc(value)

export function resolveLocalExecutable(raw,label='executable'){
  assert(isLocalAbsolutePath(raw),`Pass an absolute local ${label}`)
  const resolved=realpathSync.native(raw)
  assert(isLocalAbsolutePath(resolved),`Resolved ${label} must stay on a local filesystem`)
  return resolved
}

export function withoutFixtureProxy(env){
  return Object.fromEntries(Object.entries(env).filter(([key])=>
    !/^(https?_proxy|all_proxy|no_proxy|node_use_env_proxy)$/i.test(key)))
}

export function fixtureTarget(raw,origin){
  try{
    const base=new URL(origin),target=new URL(raw,base)
    if(['http:','https:'].includes(base.protocol)&&target.protocol===base.protocol&&
      target.origin===base.origin&&!target.username&&!target.password&&!target.hash)return target
  }catch{}
  return null
}

export function relayTarget(req,res,origin){
  const target=fixtureTarget(req.url,origin)
  if(!target){res.writeHead(403);res.end('Foreign fixture origin or protocol forbidden')}
  return target
}
