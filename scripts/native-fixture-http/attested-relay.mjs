import assert from 'node:assert/strict'
import {createServer,request as httpRequest} from 'node:http'
import net from 'node:net'
import {pipeline} from 'node:stream'
import {
  attestPeerWithRetry,
  createClientPidGate,
  probeProcessIdentity,
  verifyLoopbackConnectionPeer,
  verifyLoopbackListenerOwner,
} from '../native-fixture-process.mjs'
import {fixtureEndpoint} from '../native-fixture-proof.mjs'
import {startFixtureSocketAttestation} from '../native-fixture-windows-attestation.mjs'
import {assertTargetIncarnation,createAttestedHttpAgent} from './attested-transport.mjs'
import {relayTarget} from './isolation.mjs'
import {
  RELAY_PLACEHOLDER_PASSWORD,
  maskSetCookieHeaders,
  substitutePlaceholderCookies,
} from './redaction.mjs'

export async function createAttestedTcpRelay(port,pid,optionsOrVerifyOwner,verifyPeerArg){
  const opts=typeof optionsOrVerifyOwner==='function'
    ?{verifyOwner:optionsOrVerifyOwner,verifyPeer:verifyPeerArg}
    :(optionsOrVerifyOwner??{})
  const {
    verifyOwner=verifyLoopbackListenerOwner,
    verifyPeer=verifyLoopbackConnectionPeer,
    requireClientAttestation=false,
    allowedClientPids=[],
    targetStartId:initialStartId=null,
    probeIdentity=probeProcessIdentity,
  }=opts
  assert(Number.isSafeInteger(port)&&port>0&&port<=65535,'Invalid loopback port for TCP relay')
  assert(Number.isSafeInteger(pid)&&pid>0,'Invalid fixture PID for TCP relay')
  const enforceIncarnation=verifyOwner===verifyLoopbackListenerOwner||initialStartId!=null||opts.probeIdentity!=null
  let closed=false,relayPort=0,currentPid=pid,currentStartId=initialStartId,generation=0,closePromise=null
  if(enforceIncarnation&&!currentStartId){
    currentStartId=await assertTargetIncarnation(currentPid,null,probeIdentity)
  }
  const sockets=new Set()
  const clientGate=createClientPidGate(()=>relayPort,verifyPeer)
  for(const clientPid of allowedClientPids)clientGate.allow(clientPid)
  const server=net.createServer(client=>{
    let upstream
    const teardown=()=>{client.destroy();upstream?.destroy()}
    client.once('error',teardown)
    client.once('close',()=>{sockets.delete(client);upstream?.destroy()})
    if(closed){client.destroy();return}
    client.pause()
    sockets.add(client)
    const gate=requireClientAttestation?clientGate.verify(client):Promise.resolve(true)
    gate.then(allowed=>{
      if(!allowed||closed||client.destroyed){client.destroy();return}
      const targetPid=currentPid
      const expectedStartId=currentStartId
      const reqGen=generation
      return verifyOwner(port,targetPid).then(()=>{
        if(closed||client.destroyed||reqGen!==generation||currentPid!==targetPid){client.destroy();return}
        upstream=net.createConnection({host:'127.0.0.1',port})
        sockets.add(upstream)
        upstream.once('close',()=>{sockets.delete(upstream);client.destroy()})
        upstream.once('error',teardown)
        upstream.once('connect',()=>{
          if(closed||client.destroyed||upstream.destroyed||!upstream.localPort||reqGen!==generation||currentPid!==targetPid){
            teardown();return
          }
          attestPeerWithRetry(upstream.localPort,port,targetPid,verifyPeer,()=>closed||client.destroyed||upstream.destroyed||reqGen!==generation||currentPid!==targetPid)
            .then(()=>enforceIncarnation?assertTargetIncarnation(targetPid,expectedStartId,probeIdentity):null)
            .then(()=>{
              if(closed||client.destroyed||upstream.destroyed||reqGen!==generation||currentPid!==targetPid){teardown();return}
              client.pipe(upstream)
              upstream.pipe(client)
              client.resume()
            })
            .catch(teardown)
        })
      })
    },teardown).catch(teardown)
  })
  await new Promise((resolve,reject)=>{server.once('error',reject);server.listen(0,'127.0.0.1',resolve)})
  relayPort=server.address().port
  return {
    port:relayPort,
    allowClientPid:clientGate.allow,
    setTargetPid(nextPid,nextStartId=null){
      assert(Number.isSafeInteger(nextPid)&&nextPid>0,'Invalid fixture target PID')
      generation++
      currentPid=nextPid
      currentStartId=nextStartId
      for(const s of [...sockets]){try{s.destroy()}catch{}}
      sockets.clear()
    },
    close:()=>{
      if(closePromise)return closePromise
      closed=true
      clientGate.close()
      for(const s of [...sockets]){try{s.destroy()}catch{}}
      sockets.clear()
      closePromise=new Promise((resolve,reject)=>server.close(err=>{
        if(err&&err.code!=='ERR_SERVER_NOT_RUNNING')reject(err)
        else resolve()
      }))
      return closePromise
    },
  }
}

export async function createAttestedRelay(targetOrigin,pid,options){
  const opts=typeof options==='function'?{onRequest:options}:(options??{})
  const {onRequest,beforeEventChunk,expectAuthorization,injectAuthorization,requireClientAttestation=false,substitutePassword,isolateSessionCookie=false,socketAttestation,acceptUpgrade}=opts
  const base=new URL(targetOrigin)
  assert(base.protocol==='http:'&&base.hostname==='127.0.0.1'&&base.port,'Expected a loopback HTTP target for attested relay')
  const ownedAttestation=socketAttestation?undefined:startFixtureSocketAttestation()
  const attestation=socketAttestation??ownedAttestation
  const agent=createAttestedHttpAgent(Number(base.port),pid,attestation)
  let relayPort=0,closePromise=null
  const relayCookieMap=new Map()
  const clientGate=createClientPidGate(()=>relayPort,attestation?.verifyPeer,{probeIdentity:attestation?.probeIdentity})
  const server=(requireClientAttestation ? fixtureEndpoint : createServer)(async(req,res)=>{
    const url=relayTarget(req,res,base.origin)
    if(!url)return
    const trace=process.env.CN_MISSION_STOP_TRACE==="1" && requireClientAttestation
    const started=Date.now()
    let phase="client attestation"
    let authorized,dialed
    if(trace)res.once('close',()=>{
      if(url.pathname==='/api/event')return
      console.error(`relay at ${Date.now()} ${req.method} ${url.pathname}${url.pathname==='/api/session'?url.search:''} ${Date.now()-started}ms ${res.writableFinished?res.statusCode:`closed during ${phase}`} client=${authorized-started}ms dial=${dialed-started}ms`)
    })
    if(requireClientAttestation){
      req.pause()
      const ok=await clientGate.verify(req.socket)
      if(res.destroyed||req.socket.destroyed)return
      if(!ok){
        req.resume()
        res.writeHead(403,{connection:'close'})
        res.end('Attested client PID required')
        return
      }
    }
    if(expectAuthorization&&req.headers.authorization!==expectAuthorization){
      res.writeHead(401)
      res.end('Attested relay token required')
      return
    }
    if(trace)authorized=Date.now()
    let inspectResponse
    if(onRequest){
      phase="fixture interception"
      try{
        inspectResponse=await onRequest(req,res,url)
        if(inspectResponse===false||res.destroyed||req.socket.destroyed)return
      }catch{res.destroy();return}
    }
    const headers={...req.headers,host:url.host}
    if(injectAuthorization)headers.authorization=injectAuthorization
    if(isolateSessionCookie&&typeof headers.cookie==='string'){
      headers.cookie=substitutePlaceholderCookies(headers.cookie,relayCookieMap)
    }
    const handleResponse=response=>{
      phase="upstream body"
      if(response.statusCode>=300&&response.statusCode<400){
        response.destroy()
        if(!res.headersSent)res.writeHead(502)
        res.end('Upstream redirect forbidden in attested relay')
        return
      }
      const outHeaders={...response.headers}
      if(isolateSessionCookie&&outHeaders['set-cookie']){
        outHeaders['set-cookie']=maskSetCookieHeaders(outHeaders['set-cookie'],relayCookieMap)
      }
      if(typeof inspectResponse==='function'){
        // Inspect before forwarding headers: a caller may discard an error body.
        void (async()=>{
          const chunks=[]
          let bytes=0
          for await(const chunk of response){
            bytes+=chunk.length
            assert(bytes<=16*1024,'Fixture response exceeds inspection limit')
            chunks.push(chunk)
          }
          const body=Buffer.concat(chunks)
          await inspectResponse(response.statusCode,body)
          res.writeHead(response.statusCode,outHeaders).end(body)
        })().catch(()=>res.destroy())
        return
      }
      res.writeHead(response.statusCode,outHeaders)
      response.on('close',()=>{if(!response.complete)res.destroy()})
      response.on('error',()=>res.destroy())
      if(beforeEventChunk&&url.pathname==='/api/event'&&outHeaders['content-type']?.startsWith('text/event-stream')){
        pipeline(response,async function*(chunks){
          for await(const chunk of chunks){
            await beforeEventChunk()
            yield chunk
          }
        },res,()=>{})
        return
      }
      response.pipe(res)
    }
    if(substitutePassword&&req.method==='POST'&&url.pathname==='/api/auth/login'){
      try{
        const chunks=[];let total=0
        req.resume()
        for await(const chunk of req){total+=chunk.length;if(total>=65536){res.writeHead(413);res.end();return}chunks.push(chunk)}
        const payload=JSON.parse(Buffer.concat(chunks).toString('utf8'))
        if(payload?.password===RELAY_PLACEHOLDER_PASSWORD)payload.password=substitutePassword
        const body=Buffer.from(JSON.stringify(payload))
        headers['content-length']=String(body.length)
        delete headers['transfer-encoding']
        const upstream=httpRequest(url,{agent,method:req.method,headers},handleResponse)
        upstream.on('error',()=>{if(!res.headersSent)res.writeHead(502);res.end()})
        req.on('aborted',()=>upstream.destroy())
        res.on('close',()=>upstream.destroy())
        upstream.end(body)
        return
      }catch{
        if(!res.headersSent)res.writeHead(400)
        res.end()
        return
      }
    }
    phase="upstream attestation"
    const upstream=httpRequest(url,{agent,method:req.method,headers},handleResponse)
    if(trace)upstream.once('socket',()=>{phase="upstream response";dialed=Date.now()})
    upstream.on('error',error=>{
      if(trace&&!res.destroyed)console.error(`relay at ${Date.now()} ${req.method} ${url.pathname} ${phase}: ${error.message}`)
      if(!res.headersSent)res.writeHead(502);res.end()
    })
    req.on('aborted',()=>upstream.destroy())
    res.on('close',()=>upstream.destroy())
    if(req.readableEnded)upstream.end()
    else req.pipe(upstream)
  })
  const tunnels=new Set()
  // WebSocket paths the caller accepts, behind the same client and target attestation as requests.
  if(acceptUpgrade)server.on('upgrade',async(req,client,head)=>{
    let upstream
    const teardown=()=>{client.destroy();upstream?.destroy()}
    client.on('error',teardown)
    client.once('close',()=>{tunnels.delete(teardown);teardown()})
    tunnels.add(teardown)
    try{
      const url=new URL(req.url,base.origin)
      if(req.method!=='GET'||url.origin!==base.origin||!acceptUpgrade(url)
        ||expectAuthorization&&req.headers.authorization!==expectAuthorization||requireClientAttestation&&!await clientGate.verify(client)){teardown();return}
      upstream=await new Promise((resolve,reject)=>agent.createConnection({host:base.hostname,port:base.port},
        (error,socket)=>error?reject(error):resolve(socket)))
      upstream.on('error',teardown)
      upstream.once('close',teardown)
      if(client.destroyed||closePromise){teardown();return}
      const headers={...req.headers,host:base.host}
      if(injectAuthorization)headers.authorization=injectAuthorization
      const lines=Object.entries(headers).map(([name,value])=>`${name}: ${value}\r\n`).join('')
      upstream.write(`GET ${url.pathname}${url.search} HTTP/1.1\r\n${lines}\r\n`)
      // A refused upgrade must not leave a raw connection to every other path.
      upstream.once('data',first=>{
        client.write(first)
        if(!first.toString('latin1').startsWith('HTTP/1.1 101 ')){client.end();upstream.destroy();return}
        if(head?.length)upstream.write(head)
        upstream.pipe(client)
        client.pipe(upstream)
      })
    }catch{teardown()}
  })
  try{
    await new Promise((resolve,reject)=>{server.once('error',reject);server.listen(0,'127.0.0.1',resolve)})
  }catch(error){
    clientGate.close()
    agent.destroy()
    await ownedAttestation?.close()
    throw error
  }
  relayPort=server.address().port
  return {
    origin:`http://127.0.0.1:${relayPort}`,
    allowClientPid:clientGate.allow,
    close:()=>{
      if(closePromise)return closePromise
      clientGate.close()
      agent.destroy()
      for(const teardown of [...tunnels])teardown()
      server.closeAllConnections()
      const serverClosed=new Promise((resolve,reject)=>server.close(err=>{
        if(err&&err.code!=='ERR_SERVER_NOT_RUNNING')reject(err)
        else resolve()
      }))
      closePromise=serverClosed.finally(()=>ownedAttestation?.close())
      return closePromise
    },
  }
}
