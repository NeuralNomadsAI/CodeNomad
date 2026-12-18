import {Agent as HttpAgent} from 'node:http'
import net,{isIP} from 'node:net'
import tls from 'node:tls'
import {
  attestPeerWithRetry,
  probeProcessIdentity,
  verifyLoopbackConnectionPeer,
  verifyLoopbackListenerOwner,
} from '../native-fixture-process.mjs'
import {resolveWorktreePackage} from './isolation.mjs'

const {Agent,Pool,buildConnector,fetch:undiciFetch}=await import(resolveWorktreePackage('undici'))

const dispatcher=new Agent()
export const fixtureHttpAgent=new HttpAgent({keepAlive:true,proxyEnv:{}})

export async function assertTargetIncarnation(pid,expectedStartId,probeIdentity=probeProcessIdentity){
  const res=await probeIdentity(pid,{refresh:true}).catch(()=>({status:'unknown',identity:null}))
  if(res.status!=='ok'||!res.identity?.startId){
    throw Error(`Unable to attest target PID ${pid} OS incarnation (status=${res.status})`)
  }
  if(expectedStartId&&res.identity.startId!==expectedStartId){
    throw Error(`Target PID ${pid} incarnation changed (expected ${expectedStartId}, got ${res.identity.startId})`)
  }
  return res.identity.startId
}

let attestedConnectDepth=0
export function isInsideAttestedConnect(){return attestedConnectDepth>0}

export function createAttestedPool(origin,port,pid,verifyOwnerOrOptions=verifyLoopbackListenerOwner,verifyPeerArg){
  const opts=typeof verifyOwnerOrOptions==='function'
    ?{verifyOwner:verifyOwnerOrOptions,verifyPeer:verifyPeerArg}
    :(verifyOwnerOrOptions??{})
  const verifyOwner=opts.verifyOwner??verifyLoopbackListenerOwner
  const checkPeer=opts.verifyPeer??(verifyOwner===verifyLoopbackListenerOwner?verifyLoopbackConnectionPeer:(_local,remote,expectedPid)=>verifyOwner(remote,expectedPid))
  const allowSelfSigned=opts.allowSelfSigned===true
  const ca=opts.ca
  const probeIdentity=opts.probeIdentity??probeProcessIdentity
  const onAttested=typeof opts.onAttested==='function'?opts.onAttested:null
  const enforceIncarnation=verifyOwner===verifyLoopbackListenerOwner||opts.targetStartId!=null||opts.probeIdentity!=null
  let expectedStartId=opts.targetStartId??null
  const checkIncarnation=async()=>{
    if(!enforceIncarnation)return
    expectedStartId=await assertTargetIncarnation(pid,expectedStartId,probeIdentity)
  }
  const isHttps=new URL(origin).protocol==='https:'
  const connector=isHttps?null:buildConnector({})
  let closed=false
  const pendingSockets=new Set()
  const pool=new Pool(origin,{
    connections:opts.connections??8,
    keepAliveTimeout:60_000,
    connect(opts,cb){
      if(closed){cb(Error('Attested pool is closed'),null);return}
      verifyOwner(port,pid).then(()=>{
        if(closed){cb(Error('Attested pool is closed'),null);return}
        attestedConnectDepth++
        try{
          if(isHttps){
            const tcpSocket=net.createConnection({host:'127.0.0.1',port})
            let tlsSocket=null
            let settled=false
            const done=(err,sock)=>{
              if(settled)return
              settled=true
              tcpSocket.off('close',onEarlyClose)
              tcpSocket.off('error',onEarlyError)
              if(tlsSocket){
                tlsSocket.off('close',onEarlyClose)
                tlsSocket.off('error',onEarlyError)
                tlsSocket.off('secureConnect',onSecureConnect)
              }
              pendingSockets.delete(entry)
              if(err){
                try{tlsSocket?.destroy()}catch{}
                try{tcpSocket.destroy()}catch{}
              }
              cb(err,sock)
            }
            const onEarlyClose=()=>done(Error('Socket closed during peer attestation'),null)
            const onEarlyError=err=>done(err,null)
            const onSecureConnect=()=>{try{onAttested?.()}catch(err){done(err,null);return}done(null,tlsSocket)}
            const entry={socket:tcpSocket,fail:err=>done(err,null)}
            pendingSockets.add(entry)
            tcpSocket.once('close',onEarlyClose)
            tcpSocket.once('error',onEarlyError)
            tcpSocket.once('connect',()=>{
              if(closed||tcpSocket.destroyed||!tcpSocket.localPort){
                done(Error('Socket connection closed before peer attestation'),null)
                return
              }
              attestPeerWithRetry(tcpSocket.localPort,port,pid,checkPeer,()=>closed||tcpSocket.destroyed)
                .then(()=>checkIncarnation())
                .then(()=>{
                  if(closed||tcpSocket.destroyed){done(Error('Socket closed during peer attestation'),null);return}
                  const rawHost=new URL(origin).hostname
                  const unbracketedHost=rawHost.startsWith('[')&&rawHost.endsWith(']')?rawHost.slice(1,-1):rawHost
                  const servername=isIP(unbracketedHost)===0?rawHost:undefined
                  tlsSocket=tls.connect({
                    socket:tcpSocket,
                    host:unbracketedHost,
                    ...(servername?{servername}:{}),
                    ...(ca?{ca,rejectUnauthorized:true}:{rejectUnauthorized:!allowSelfSigned}),
                  })
                  tlsSocket.once('close',onEarlyClose)
                  tlsSocket.once('error',onEarlyError)
                  tlsSocket.once('secureConnect',onSecureConnect)
                })
                .catch(postError=>done(postError,null))
            })
            return
          }
          connector(opts,(error,socket)=>{
            if(closed||error||!socket||socket.destroyed||!socket.localPort){
              try{socket?.destroy()}catch{}
              cb(error??Error('Socket connection closed before peer attestation'),null)
              return
            }
            let settled=false
            const done=(err,sock)=>{
              if(settled)return
              settled=true
              socket.off('close',onEarlyClose)
              socket.off('error',onEarlyError)
              pendingSockets.delete(entry)
              if(err){try{socket.destroy()}catch{}}
              cb(err,sock)
            }
            const onEarlyClose=()=>done(Error('Socket closed during peer attestation'),null)
            const onEarlyError=err=>done(err,null)
            const entry={socket,fail:err=>done(err,null)}
            pendingSockets.add(entry)
            socket.once('close',onEarlyClose)
            socket.once('error',onEarlyError)
            attestPeerWithRetry(socket.localPort,port,pid,checkPeer,()=>closed||socket.destroyed)
              .then(()=>checkIncarnation())
              .then(()=>{
                if(closed||socket.destroyed){done(Error('Socket closed during peer attestation'),null);return}
                try{onAttested?.()}catch(err){done(err,null);return}
                done(null,socket)
              })
              .catch(postError=>done(postError,null))
          })
        }finally{attestedConnectDepth--}
      },error=>cb(error,null))
    },
  })
  let closePromise=null
  const close=()=>{
    if(closePromise)return closePromise
    closed=true
    for(const entry of [...pendingSockets])entry.fail(Error('Attested pool is closed'))
    pendingSockets.clear()
    closePromise=pool.destroy()
    return closePromise
  }
  return {pool,close}
}

export function createAttestedFetch(origin,port,pid,verifyOwnerOrOptions=verifyLoopbackListenerOwner,verifyPeerArg){
  const {pool,close}=createAttestedPool(origin,port,pid,verifyOwnerOrOptions,verifyPeerArg)
  const fetchBound=(input,init={})=>{
    if(input instanceof Request){
      const {url,method,headers,body,signal}=input
      return fetchBound(url,{method,headers,body,signal,...init})
    }
    return undiciFetch(input,{...init,duplex:'half',dispatcher:pool,redirect:init.redirect??'error'})
  }
  fetchBound.request=options=>pool.request(options)
  fetchBound.close=close
  return fetchBound
}

export function createAttestedHttpAgent(port,pid,verifyOwnerOrOptions=verifyLoopbackListenerOwner,verifyPeerArg){
  const opts=typeof verifyOwnerOrOptions==='function'
    ?{verifyOwner:verifyOwnerOrOptions,verifyPeer:verifyPeerArg}
    :(verifyOwnerOrOptions??{})
  const verifyOwner=opts.verifyOwner??verifyLoopbackListenerOwner
  const checkPeer=opts.verifyPeer??(verifyOwner===verifyLoopbackListenerOwner?verifyLoopbackConnectionPeer:(_local,remote,expectedPid)=>verifyOwner(remote,expectedPid))
  const probeIdentity=opts.probeIdentity??probeProcessIdentity
  const enforceIncarnation=verifyOwner===verifyLoopbackListenerOwner||opts.targetStartId!=null||opts.probeIdentity!=null
  let expectedStartId=opts.targetStartId??null
  const checkIncarnation=async()=>{
    if(!enforceIncarnation)return
    expectedStartId=await assertTargetIncarnation(pid,expectedStartId,probeIdentity)
  }
  let closed=false
  const pending=new Set()
  const agent=new HttpAgent({keepAlive:true,proxyEnv:{}})
  const originalDestroy=agent.destroy.bind(agent)
  agent.createConnection=(options,callback)=>{
    const host=options.host??options.hostname
    const targetPort=Number(options.port)
    if(closed||host!=='127.0.0.1'||targetPort!==port){
      const err=Error(`Attested HTTP agent refused connection to ${host}:${targetPort}`)
      if(callback){queueMicrotask(()=>callback(err));return undefined}
      throw err
    }
    let settled=false
    let socket
    const finish=(err,sock)=>{
      if(settled)return
      settled=true
      if(socket){
        socket.off('error',onError)
        socket.off('close',onClose)
      }
      pending.delete(entry)
      if(err&&socket){try{socket.destroy()}catch{}}
      callback?.(err,sock)
    }
    const onError=err=>finish(err)
    const onClose=()=>finish(Error('Socket closed during peer attestation'))
    const entry={fail:err=>finish(err)}
    pending.add(entry)
    // Concurrent dials can share the listener scan; each socket still proves its peer and incarnation.
    const listener=verifyOwner===verifyLoopbackListenerOwner
      ?verifyLoopbackListenerOwner(port,pid,undefined,{coalesce:true})
      :verifyOwner(port,pid)
    listener.then(()=>{
      if(closed||settled){finish(Error('Attested HTTP agent is closed'));return}
      socket=net.createConnection({host:'127.0.0.1',port})
      socket.once('error',onError)
      socket.once('close',onClose)
      socket.once('connect',()=>{
        if(closed||settled||socket.destroyed||!socket.localPort){finish(Error('Socket closed before peer attestation'));return}
        attestPeerWithRetry(socket.localPort,port,pid,checkPeer,()=>closed||settled||socket.destroyed)
          .then(()=>checkIncarnation())
          .then(()=>{
            if(closed||settled||socket.destroyed){finish(Error('Socket closed during peer attestation'));return}
            finish(null,socket)
          })
          .catch(finish)
      })
    }).catch(finish)
    return undefined
  }
  agent.destroy=()=>{
    closed=true
    for(const entry of [...pending])entry.fail(Error('Attested HTTP agent is closed'))
    pending.clear()
    originalDestroy()
  }
  return agent
}

// Use our own dispatcher: neither Node's global fetch nor environment proxy rules apply.
export function fixtureFetch(input,init={}){
  if(input instanceof Request){
    const {url,method,headers,body,signal}=input
    return fixtureFetch(url,{method,headers,body,signal,...init})
  }
  return undiciFetch(input,{...init,duplex:'half',dispatcher,redirect:'error'})
}
