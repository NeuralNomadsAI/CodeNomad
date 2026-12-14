// Provision only the owned Rune benchmark daemon, using the production installer and RPC contract.
import assert from 'node:assert/strict'
import {mkdir, readFile, writeFile} from 'node:fs/promises'
import path from 'node:path'
import {fileURLToPath, pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import {fixtureChildPid, spawnFixtureChild, stopFixtureChild} from '../native-fixture-guards.mjs'
import {fixtureFetch,fixtureTarget,resolveWorktreePackage,withoutFixtureProxy} from '../native-fixture-http.mjs'
import { registerFixtureChild } from '../../packages/rune-app/fixtures/fixture-host.mjs'
import { fixtureSystemEnvironment } from '../../packages/rune-app/fixtures/private-profile.mjs'
import { resolveOpencodeBun } from '../../packages/opencode-plugins/scripts/opencode-bun.mjs'
import { privatePath } from './isolation.mjs'

export async function preparePruning(root, config, buildEnv, { onBuilderSpawn, spawnBuilder = spawnFixtureChild } = {}) {
  const bun = resolveOpencodeBun()
  const { OpenCode } = await import(resolveWorktreePackage('@opencode/client'))
  root=privatePath(root);config=privatePath(config)
  const folder=privatePath(path.join(root,'pruning-build'))
  await mkdir(folder,{recursive:true})
  const pluginBuildPath = fileURLToPath(new URL('./pruning-build.mjs', import.meta.url))
  const group = process.platform !== 'win32'
  const isolatedBuildEnv = withoutFixtureProxy({ ...(buildEnv ?? fixtureSystemEnvironment()), ...bun.env })
  const builder = spawnBuilder(bun.command, [pluginBuildPath, folder], {
    cwd: root, env: isolatedBuildEnv, detached: group, gate: true, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'],
  })
  const startedBy = new Date()
  let buildStderr = ''
  builder.stderr.on('data', chunk => { buildStderr = (buildStderr + chunk).slice(-32768) })
  builder.stdout.resume()
  const buildClosed = new Promise(resolve => {
    builder.once('close', code => resolve(code))
    builder.once('error', () => resolve(1))
  })
  const untrackBuilder = registerFixtureChild(() => stopFixtureChild(builder, buildClosed, 1000, 2000, { group, startedBy }))
  void buildClosed.finally(untrackBuilder)
  try {
    if (typeof onBuilderSpawn === 'function') {
      await onBuilderSpawn({ supervisorPid: builder.pid, childPid: fixtureChildPid(builder), closed: buildClosed })
    }
  } catch (error) {
    builder.abortGate?.()
    await stopFixtureChild(builder, buildClosed, 1000, 2000, { group, startedBy }).catch(() => {})
    throw error
  }
  builder.releaseGate?.()
  const buildCode = await Promise.race([
    buildClosed,
    new Promise(resolve => setTimeout(() => resolve(124), 60_000).unref()),
  ])
  if (buildCode === 124) await stopFixtureChild(builder, buildClosed, 1000, 2000, { group, startedBy })
  assert.equal(buildCode, 0, `Isolated pruning plugin build failed (${buildCode}): ${buildStderr}`)
  const { installPruningPresence, awaitNativePlugin, navigationWindowResultSchema } =
    await import(pathToFileURL(path.join(folder, 'runtime.mjs')).href)
  const bundle=await readFile(path.join(folder,'plugin.mjs'))
  const presence=await installPruningPresence(bundle,{config,data:privatePath(path.join(root,'pruning-data'))})
  const proof={bundleSha256:createHash('sha256').update(bundle).digest('hex'),installedBeforeDaemon:true,activation:null,windows:[],closed:false}
  const save=()=>writeFile(path.join(root,'pruning-proof.json'),JSON.stringify(proof,null,2)+'\n')
  let client,directory,current=()=>{}
  return {
    async activate(daemon,assertCurrent){
      current=assertCurrent;directory=privatePath(daemon.project)
      const transport=daemon.send??(async(input,init={})=>{
        const request=input instanceof Request?input:new Request(input,init)
        const target=fixtureTarget(request.url,daemon.url)
        assert(target,'Pruning client cannot address a foreign OpenCode origin')
        const headers=new Headers(request.headers)
        if(daemon.authorization)headers.set('authorization',daemon.authorization)
        return fixtureFetch(request,{headers})
      })
      client=OpenCode.make({baseUrl:daemon.url,fetch:(url,init)=>transport(new Request(url,init))})
      const location={directory},signal=AbortSignal.timeout(15_000)
      const entry=record=>record.data.map(item=>({id:item.id,status:item.state.status}))
      try{
        await client.location.get({location},{signal})
        const before=await client.plugin.list({location},{signal})
        proof.activation={directory,before:entry(before)}
        await save()
        await awaitNativePlugin(client,'codenomad',location,signal,current)
        const readiness=await presence.prepare(directory,signal,current)
        const after=await client.plugin.list({location},{signal})
        assert.equal(after.location.directory,directory)
        assert(after.data.some(item=>item.id==='codenomad'&&item.state.status==='active'))
        proof.activation={...proof.activation,after:entry(after),freshPresencePrepared:true,incarnation:readiness.incarnation}
      }finally{await save()}
    },
    async window(sessionID){
      current()
      const evidence={sessionID,method:'window'}
      proof.windows.push(evidence)
      try{
        const response=await client.rpc.call({rpcID:'codenomad.session-pruning',method:'window',input:{sessionID,target:{kind:'latest'}},location:{directory}},
          {signal:AbortSignal.timeout(15_000)})
        current()
        const parsed=navigationWindowResultSchema.safeParse(response.output)
        evidence.schemaValid=parsed.success
        evidence.status=typeof response.output?.status==='string'?response.output.status:'invalid'
        if(response.output?.status==='blocked')evidence.reason=response.output.reason
        assert(parsed.success&&parsed.data.status==='window','Native pruning window unavailable; inspect pruning-proof.json')
        Object.assign(evidence,{messages:parsed.data.messages.length,older:parsed.data.older!==null,newer:parsed.data.newer!==null})
      }catch(error){evidence.failed=true;throw error}
      finally{await save()}
    },
    async close(){await presence();proof.closed=true;await save()},
  }
}
