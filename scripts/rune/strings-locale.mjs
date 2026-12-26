// Headless qualification of the actual Rust/WASM UI locale resolution; product sources stay untouched.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {spawnFixtureChild as spawn} from '../native-fixture-guards.mjs'
import {createServer} from 'node:http'
import {copyFile, mkdir, mkdtemp, readFile, realpath, stat, writeFile} from 'node:fs/promises'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {parseArgs} from 'node:util'
import {chromium} from 'playwright'

const root=fileURLToPath(new URL('../../',import.meta.url))
const {values}=parseArgs({options:{bindgen:{type:'string'},out:{type:'string'}}})
const target=process.env.CARGO_TARGET_DIR
assert(target&&path.isAbsolute(target),'Set CARGO_TARGET_DIR to an existing absolute build cache')
assert((await stat(target)).isDirectory(),'CARGO_TARGET_DIR must already exist')
assert(values.bindgen&&path.isAbsolute(values.bindgen),'--bindgen must name an installed absolute wasm-bindgen executable')
assert((await stat(values.bindgen)).isFile(),'wasm-bindgen must already exist')
const ownedRoot=path.join(root,'target')
await mkdir(ownedRoot,{recursive:true})
let out
if(values.out){
  assert(path.isAbsolute(values.out),'--out must be absolute')
  const relative=path.relative(ownedRoot,values.out)
  assert(relative&&!relative.startsWith('..')&&!path.isAbsolute(relative),'--out must be a new directory under this worktree target')
  const parent=await realpath(path.dirname(values.out)),base=await realpath(ownedRoot)
  assert(parent===base||parent.startsWith(base+path.sep),'--out parent must stay inside target')
  await mkdir(values.out);out=values.out
}else out=await mkdtemp(path.join(ownedRoot,'rune-strings-locale-'))
const bundle=path.join(out,'bundle'),probe=path.join(root,'packages/rune-app/tests/probes/strings_web.rs')
await mkdir(bundle)
await writeFile(path.join(out,'owner.json'),JSON.stringify({runner:fileURLToPath(import.meta.url),target},null,2))
async function run(command,args,label){
  let stdout='',tail='',log=''
  const started=Date.now()
  await new Promise((resolve,reject)=>{
    const child=spawn(command,args,{cwd:root,windowsHide:true,env:{...process.env,CARGO_INCREMENTAL:'0'}})
    // The probe links the wasm32 theme catalogue tree, beyond the collation probe's budget.
    const timer=setTimeout(()=>{child.kill();reject(new Error(`${label} timed out`))},600000)
    const consume=chunk=>{tail=(tail+chunk).slice(-16000);if(log.length<524288)log=(log+chunk).slice(0,524288)}
    child.stdout.on('data',chunk=>{stdout+=chunk;consume(chunk)});child.stderr.on('data',consume)
    child.once('error',error=>{clearTimeout(timer);reject(error)})
    child.once('close',code=>{clearTimeout(timer);code===0?resolve():reject(new Error(`${label} exited ${code}:\n${tail}`))})
  }).finally(()=>writeFile(path.join(out,`${label}.log`),log))
  return {milliseconds:Date.now()-started,stdout,tail}
}
const lock=await readFile(path.join(root,'Cargo.lock'),'utf8')
const version=name=>{const match=lock.match(new RegExp(`name = "${name}"\\r?\\nversion = "([^"]+)"`));assert(match,`${name} missing in lock`);return match[1]}
const bindgenVersion=version('wasm-bindgen')
const bindgen=await run(values.bindgen,['--version'],'bindgen-version')
assert(bindgen.stdout.trim()===`wasm-bindgen ${bindgenVersion}`,'Installed bindgen must match Cargo.lock')
const quote=value=>JSON.stringify(value.replaceAll('\\','/'))
await writeFile(path.join(out,'Cargo.toml'),`[package]
name = "rune-strings-locale-probe"
version = "0.0.0"
edition = "2024"
[lib]
path = ${quote(probe)}
crate-type = ["cdylib"]
[workspace]
[dependencies]
rune-theme-codenomad = { path = ${quote(path.join(root,'crates/rune-theme-codenomad'))} }
js-sys = "=${version('js-sys')}"
wasm-bindgen = "=${bindgenVersion}"
web-sys = { version = "=${version('web-sys')}", features = ["Window", "Location", "UrlSearchParams", "Storage", "Navigator"] }
[profile.dev]
debug = 0
`)
await copyFile(path.join(root,'Cargo.lock'),path.join(out,'Cargo.lock'))
const cargo=['+1.99.1','build','--offline','--manifest-path',path.join(out,'Cargo.toml'),'--target','wasm32-unknown-unknown']
const first=await run('cargo',cargo,'cargo-offline')
const locked=await run('cargo',[...cargo,'--locked'],'cargo-locked')
await run(values.bindgen,[path.join(target,'wasm32-unknown-unknown/debug/rune_strings_locale_probe.wasm'),'--target','web','--out-dir',bundle,'--out-name','app'],'bindgen')
const csp="default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'"
const server=createServer(async(request,response)=>{
  response.setHeader('content-security-policy',csp)
  try{
    const pathname=new URL(request.url,'http://localhost').pathname
    if(pathname==='/'){response.setHeader('content-type','text/html');response.end('<html lang="fr"><script type="module" src="/boot.js"></script></html>');return}
    if(pathname==='/boot.js'){response.setHeader('content-type','text/javascript');response.end('import init,{ui_locale} from "/app.js";await init();globalThis.uiLocale=ui_locale;globalThis.ready=true');return}
    const file=path.resolve(bundle,`.${decodeURIComponent(pathname)}`)
    assert(file.startsWith(bundle+path.sep))
    response.setHeader('content-type',file.endsWith('.wasm')?'application/wasm':'text/javascript');response.end(await readFile(file))
  }catch{response.statusCode=404;response.end('missing')}
})
let browser
const records=[]
// Each scenario boots a fresh page because the product locale caches in a OnceLock; the
// document stays lang="fr" so a passing zh-Hans case proves navigator, not document, resolution.
const scenarios=[
  {name:'query-overrides',query:'?locale=he',saved:'de',expected:'he'},
  {name:'saved-choice-beats-browser',query:'',contextLocale:'fr-FR',saved:'de',expected:'de'},
  {name:'browser-zh-Hans',query:'',contextLocale:'zh-CN',expected:'zh-Hans'},
  {name:'browser-pt-BR',query:'',contextLocale:'pt-BR',expected:'pt-BR'},
  {name:'unmatched-falls-back-to-en',query:'',contextLocale:'xx-YY',expectedBrowserLanguage:'xx-YY',expected:'en'},
]
const hash=async file=>createHash('sha256').update(await readFile(file)).digest('hex')
try{
  await new Promise((resolve,reject)=>{server.once('error',reject);server.listen(0,'127.0.0.1',resolve)})
  const origin=`http://127.0.0.1:${server.address().port}`
  browser=await chromium.launch({headless:true})
  for(const scenario of scenarios){
    const context=await browser.newContext(scenario.contextLocale?{locale:scenario.contextLocale}:{})
    try{
      // The saved choice is written before any page script, like the picker writing it before a reload.
      if(scenario.saved)await context.addInitScript(saved=>localStorage.setItem('codenomad.locale',saved),scenario.saved)
      const page=await context.newPage(),record={scenario:scenario.name,errors:[]};records.push(record)
      page.on('pageerror',error=>record.errors.push(error.message.slice(0,2000)))
      await page.route('**/*',route=>{assert.equal(new URL(route.request().url()).origin,origin);return route.continue()})
      const response=await page.goto(origin+scenario.query);assert.equal(response.headers()['content-security-policy'],csp)
      await page.waitForFunction(()=>globalThis.ready)
      record.resolved=await page.evaluate(()=>globalThis.uiLocale())
      record.browserLanguage=await page.evaluate(()=>navigator.language)
      record.savedChoice=await page.evaluate(()=>localStorage.getItem('codenomad.locale'))
      if(scenario.expectedBrowserLanguage)assert.equal(record.browserLanguage,scenario.expectedBrowserLanguage,`${scenario.name} must keep ${scenario.expectedBrowserLanguage}`)
      assert.equal(record.resolved,scenario.expected,`${scenario.name} must resolve ${scenario.expected}`)
      assert.deepEqual(record.errors,[])
      record.pass=true
    }finally{await context.close()}
  }
}finally{
  const browserVersion=browser?.version()
  await browser?.close()
  if(server.listening)await new Promise(resolve=>{server.close(resolve);server.closeAllConnections()})
  await writeFile(path.join(out,'js-proof.json'),JSON.stringify({browserVersion,records},null,2))
  await writeFile(path.join(out,'proof.json'),JSON.stringify({browser:browserVersion,csp,bindgenVersion,
    builds:{offlineMs:first.milliseconds,lockedMs:locked.milliseconds},
    provenance:{driver:await hash(fileURLToPath(import.meta.url)),rust:await hash(probe),adapter:await hash(path.join(root,'packages/rune-app/src/strings.rs')),wasm:await hash(path.join(bundle,'app_bg.wasm'))},records},null,2))
}
console.log(JSON.stringify({pass:true,scenarios:records.length,out}))
