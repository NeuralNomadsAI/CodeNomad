import assert from 'node:assert/strict'
import {readFile,readlink,realpath} from 'node:fs/promises'
import path from 'node:path'
import {isUnc} from './binaries.mjs'
import {
  isPidInOwnedTree,
  probeProcessIdentity,
  probeViaNativeHelper,
  processTableSnapshot,
} from './identity.mjs'

// Parse a Windows process command line according to the Microsoft C Runtime (CRT)
// CommandLineToArgvW grammar: argv[0] treats double quotes as simple delimiters without
// backslash escaping, whereas argv[1..] apply standard 2n/2n+1 backslash-quote rules.
export function parseWindowsCommandLine(raw){
  if(typeof raw!=='string')return []
  const args=[]
  let i=0
  const len=raw.length
  while(i<len&&(raw[i]===' '||raw[i]==='\t'))i++
  if(i>=len)return args
  // argv[0]: CRT program name rules (quotes toggle quoting; backslashes are literal).
  let first='',inQuotes=false
  while(i<len){
    const ch=raw[i]
    if(!inQuotes&&(ch===' '||ch==='\t'))break
    if(ch==='"'){inQuotes=!inQuotes;i++;continue}
    first+=ch
    i++
  }
  args.push(first)
  // argv[1..]: CRT argument rules.
  while(i<len){
    while(i<len&&(raw[i]===' '||raw[i]==='\t'))i++
    if(i>=len)break
    let current=''
    inQuotes=false
    while(i<len){
      if(!inQuotes&&(raw[i]===' '||raw[i]==='\t'))break
      let backslashes=0
      while(i<len&&raw[i]==='\\'){backslashes++;i++}
      if(i<len&&raw[i]==='"'){
        current+='\\'.repeat(Math.floor(backslashes/2))
        if(backslashes%2===1){
          current+='"'
          i++
        }else if(inQuotes&&i+1<len&&raw[i+1]==='"'){
          current+='"'
          i+=2
        }else{
          inQuotes=!inQuotes
          i++
        }
      }else{
        current+='\\'.repeat(backslashes)
        if(i<len){
          if(!inQuotes&&(raw[i]===' '||raw[i]==='\t'))break
          current+=raw[i]
          i++
        }
      }
    }
    args.push(current)
  }
  return args
}

const NODE_VALUE_FLAGS=new Set([
  '-e','--eval','-p','--print','-r','--require','--import','--loader','--experimental-loader',
  '-C','--conditions','--env-file','--env-file-if-exists','--input-type','--redirect-warnings',
  '--diagnostic-dir','--heapsnapshot-signal','--max-old-space-size','--v8-pool-size',
  '--cpu-prof-dir','--cpu-prof-name','--cpu-prof-interval','--heap-prof-dir','--heap-prof-name',
  '--heap-prof-interval','--test-name-pattern','--test-reporter','--test-reporter-destination',
  '--test-shard','--test-concurrency','--test-timeout','--title','--openssl-config',
  '--tls-cipher-list','--icu-data-dir','--report-directory','--report-filename',
  '--report-signal','--watch-path',
])

export function extractNodeEntryScript(args){
  if(!Array.isArray(args)||args.length<2)return null
  for(let i=1;i<args.length;i++){
    const token=args[i]
    if(token==='--')return args[i+1]??null
    if(!token.startsWith('-'))return token
    if(token==='-e'||token==='--eval'||token==='-p'||token==='--print'
      ||token.startsWith('--eval=')||token.startsWith('-e=')
      ||token.startsWith('--print=')||token.startsWith('-p=')){
      return null
    }
    if(token.includes('='))continue
    if(NODE_VALUE_FLAGS.has(token)){i++;continue}
  }
  return null
}

async function processDetailsOf(pid,table){
  if(process.platform==='linux'){
    try{
      const [rawCmd,exe,cwd]=await Promise.all([
        readFile(`/proc/${pid}/cmdline`,'utf8'),
        readlink(`/proc/${pid}/exe`).catch(()=>null),
        readlink(`/proc/${pid}/cwd`).catch(()=>null),
      ])
      const args=rawCmd.split('\0')
      while(args.length&&args.at(-1)==='')args.pop()
      return {args:args.length?args:null,exe,cwd}
    }catch{return {args:null,exe:null,cwd:null}}
  }
  if(process.platform==='win32'){
    const probed=await probeViaNativeHelper(pid)
    const snap=table??await processTableSnapshot()
    const entry=snap?.get(pid)
    const args=typeof entry?.commandLine==='string'&&entry.commandLine.trim()
      ?parseWindowsCommandLine(entry.commandLine)
      :null
    const exe=(probed?.status==='ok'?probed.identity.exe:null)??entry?.exe??null
    return {args,exe,cwd:null}
  }
  // macOS: structured KERN_PROCARGS2 via codenomad-fixture-job --probe-pid (preserves spaces, quotes, backslashes).
  const probed=await probeViaNativeHelper(pid)
  if(probed?.status==='ok'&&Array.isArray(probed.identity.argv)){
    return {args:probed.identity.argv,exe:probed.identity.exe??null,cwd:probed.identity.cwd??null}
  }
  return {args:null,exe:null,cwd:null}
}

async function resolveCanonicalMaybeMissing(candidate,baseDir=null){
  if(typeof candidate!=='string'||!candidate)return null
  const abs=path.isAbsolute(candidate)?candidate:(baseDir?path.resolve(baseDir,candidate):null)
  if(!abs)return null
  try{return await realpath(abs)}catch{}
  const pending=[]
  let current=path.resolve(abs)
  while(true){
    const parent=path.dirname(current)
    if(parent===current)return null
    pending.unshift(path.basename(current))
    current=parent
    try{
      const base=await realpath(current)
      return path.join(base,...pending)
    }catch{}
  }
}

const normPath=value=>process.platform==='win32'?path.win32.normalize(value).toLowerCase():path.posix.normalize(value)

function isPathStrictlyInside(parentReal,childReal){
  const parent=normPath(parentReal),child=normPath(childReal)
  const rel=path.relative(parent,child)
  return Boolean(rel)&&rel!=='.'&&rel!=='..'&&!rel.startsWith(`..${path.sep}`)&&!path.isAbsolute(rel)
}

function uniqueFlagValue(args,flag){
  let found=null
  let count=0
  for(let i=1;i<args.length;i++){
    if(args[i]==='--')break
    if(args[i]===flag){
      if(i+1>=args.length)return {ok:false,value:null}
      found=args[++i]
      count++
    }else if(args[i].startsWith(`${flag}=`)){
      found=args[i].slice(flag.length+1)
      count++
    }
  }
  return {ok:count===1,value:count===1?found:null}
}

export async function verifyExecutableMatches(pid,expectedPath){
  assert(Number.isSafeInteger(pid)&&pid>0,'Process PID required for executable attestation')
  assert(typeof expectedPath==='string'&&path.isAbsolute(expectedPath),'Absolute expected executable path required')
  const expectedReal=await realpath(expectedPath)
  const probed=await probeProcessIdentity(pid,{refresh:true})
  let exe=probed.status==='ok'?probed.identity.exe:null
  if(!exe&&process.platform==='linux'){
    exe=await readlink(`/proc/${pid}/exe`).catch(()=>null)
  }
  const actualReal=exe?await resolveCanonicalMaybeMissing(exe):null
  assert(actualReal&&normPath(actualReal)===normPath(expectedReal),
    `Process PID ${pid} executable (${exe??'unknown'}) does not match expected ${expectedReal}`)
}

export async function verifyPrivateFixtureServer({targetPid,launcherPid,profile,root,maxDepth=2,allowedLaunchers,allowedServerExecutables}){
  assert(Number.isSafeInteger(targetPid)&&targetPid>0,'Private fixture target PID required')
  assert(Number.isSafeInteger(launcherPid)&&launcherPid>0,'Private fixture launcher PID required')
  assert(typeof profile==='string'&&profile.length>0,'Private fixture profile path required')
  assert(root||Array.isArray(allowedLaunchers),'Private fixture verification requires worktree root or allowedLaunchers')
  const profileReal=await realpath(profile)
  const rootReal=root?await realpath(root):null
  const launcherIdentity=await probeProcessIdentity(launcherPid,{refresh:true})
  assert(launcherIdentity.status==='ok'&&launcherIdentity.identity?.startId,`Unable to attest private fixture launcher PID ${launcherPid}`)
  const launcherStartId=launcherIdentity.identity.startId
  assert(await isPidInOwnedTree(process.pid,launcherPid,launcherStartId,maxDepth),
    `Fixture runner PID ${process.pid} is not a direct descendant of launcher PID ${launcherPid}`)
  const targetStartId=await isPidInOwnedTree(targetPid,launcherPid,launcherStartId,maxDepth)
  assert(targetStartId,`Target server PID ${targetPid} was not launched by private fixture launcher PID ${launcherPid}`)

  // Attest launcher OS executable image (never falling back to spoofable argv[0]) and exact Node entry script operand.
  const table=process.platform==='win32'?await processTableSnapshot():null
  const launcherDetails=await processDetailsOf(launcherPid,table)
  assert(launcherDetails.args&&launcherDetails.args.length>=2,`Unable to inspect launcher PID ${launcherPid} arguments`)
  const nodeExecReal=await realpath(process.execPath)
  assert(launcherDetails.exe,`Unable to attest OS executable image of launcher PID ${launcherPid}`)
  const launcherExeReal=await resolveCanonicalMaybeMissing(launcherDetails.exe)
  assert(launcherExeReal&&normPath(launcherExeReal)===normPath(nodeExecReal),`Launcher PID ${launcherPid} is not the expected Node runtime`)
  const expectedScripts=new Set()
  if(Array.isArray(allowedLaunchers)){
    for(const script of allowedLaunchers){
      const resolved=await resolveCanonicalMaybeMissing(script)
      if(resolved)expectedScripts.add(normPath(resolved))
    }
  }else{
    for(const rel of ['packages/rune-app/fixtures/launcher-fixture.mjs','scripts/rune/web-fixture.mjs']){
      const resolved=await resolveCanonicalMaybeMissing(path.join(rootReal,rel))
      if(resolved)expectedScripts.add(normPath(resolved))
    }
  }
  const entryOperand=extractNodeEntryScript(launcherDetails.args)
  assert(entryOperand,`Launcher PID ${launcherPid} has no verifiable Node entry script operand`)
  const launcherBaseDir=launcherDetails.cwd??rootReal
  assert(path.isAbsolute(entryOperand)||launcherBaseDir,
    `Launcher PID ${launcherPid} relative entry script (${entryOperand}) cannot be verified without an attested working directory`)
  const entryReal=await resolveCanonicalMaybeMissing(entryOperand,launcherBaseDir)
  assert(entryReal&&expectedScripts.has(normPath(entryReal)),
    `Launcher PID ${launcherPid} entry script (${entryOperand}) is not an authorized private fixture launcher`)

  // Attest target server OS executable image (never argv[0]) and closed, canonically confined arguments.
  const targetDetails=await processDetailsOf(targetPid,table)
  const targetArgs=targetDetails.args
  assert(targetArgs&&targetArgs.length>=2,`Unable to inspect OS arguments of target server PID ${targetPid}`)
  assert(targetDetails.exe,`Unable to attest OS executable image of target server PID ${targetPid}`)
  const targetExeReal=await resolveCanonicalMaybeMissing(targetDetails.exe)
  assert(targetExeReal,`Unable to resolve OS executable image of target server PID ${targetPid}`)
  let isRustServer=false
  if(Array.isArray(allowedServerExecutables)){
    const allowedSet=new Set()
    for(const candidate of allowedServerExecutables){
      const resolved=await resolveCanonicalMaybeMissing(candidate)
      if(resolved)allowedSet.add(normPath(resolved))
    }
    assert(allowedSet.has(normPath(targetExeReal)),`Target server PID ${targetPid} executable (${targetExeReal}) is not allowed`)
  }else{
    const exeName=path.basename(targetExeReal).toLowerCase()
    const rustNameMatch=/^codenomad-(?:rs|server)(?:\.exe)?$/.test(exeName)
    if(rustNameMatch){
      const trustedRoots=[]
      if(rootReal)trustedRoots.push(rootReal)
      if(process.env.CARGO_TARGET_DIR&&path.isAbsolute(process.env.CARGO_TARGET_DIR)&&!isUnc(process.env.CARGO_TARGET_DIR)){
        const cargoReal=await resolveCanonicalMaybeMissing(process.env.CARGO_TARGET_DIR)
        if(cargoReal)trustedRoots.push(cargoReal)
      }
      const explicitServer=process.env.RUNE_SERVER_EXE&&path.isAbsolute(process.env.RUNE_SERVER_EXE)&&!isUnc(process.env.RUNE_SERVER_EXE)
        ?await resolveCanonicalMaybeMissing(process.env.RUNE_SERVER_EXE)
        :null
      const inTrustedRoot=trustedRoots.some(base=>isPathStrictlyInside(base,targetExeReal))
      const matchesExplicit=Boolean(explicitServer&&normPath(targetExeReal)===normPath(explicitServer))
      assert(inTrustedRoot||matchesExplicit,
        `Rust server PID ${targetPid} executable (${targetExeReal}) is outside trusted build roots`)
      isRustServer=true
    }else{
      assert.fail(`Target server PID ${targetPid} executable (${targetExeReal}) is not an authorized CodeNomad server`)
    }
  }

  // The positional contract may end with the same canonical private profile.
  let confined=false
  if((targetArgs.length===5||targetArgs.length===6)&&!targetArgs[1].startsWith('-')&&!targetArgs[2].startsWith('-')&&/^\d+$/.test(targetArgs[3])){
    const arg1=await resolveCanonicalMaybeMissing(targetArgs[1])
    const arg2=await resolveCanonicalMaybeMissing(targetArgs[2])
    const arg4=await resolveCanonicalMaybeMissing(targetArgs[4])
    const privateRoot=targetArgs.length===6?await resolveCanonicalMaybeMissing(targetArgs[5]):profileReal
    const expectedProjects=normPath(path.join(profileReal,'projects'))
    const expectedIdentity=normPath(path.join(profileReal,'identity.json'))
    if(arg1&&arg2&&arg4&&privateRoot
      &&normPath(arg1)===expectedProjects
      &&normPath(arg2)===expectedIdentity
      &&normPath(privateRoot)===normPath(profileReal)
      &&isPathStrictlyInside(profileReal,arg4)){
      confined=true
    }
  }
  // Contract 2: Rust `serve` or TS server with unique --config and --workspace-root strictly inside profileReal (before `--`).
  if(!confined){
    const subcommandOk=!isRustServer||targetArgs[1]==='serve'
    const cfg=uniqueFlagValue(targetArgs,'--config')
    const ws=uniqueFlagValue(targetArgs,'--workspace-root')
    if(subcommandOk&&cfg.ok&&ws.ok&&cfg.value&&ws.value){
      const cfgReal=await resolveCanonicalMaybeMissing(cfg.value,targetDetails.cwd)
      const wsReal=await resolveCanonicalMaybeMissing(ws.value,targetDetails.cwd)
      if(cfgReal&&wsReal&&isPathStrictlyInside(profileReal,cfgReal)&&isPathStrictlyInside(profileReal,wsReal)){
        confined=true
      }
    }
  }
  assert(confined,`Target server PID ${targetPid} arguments are not canonically confined to private fixture profile ${profileReal}`)
  return {targetPid,targetStartId}
}
