export const rustOrigin=stdout=>stdout.match(/^(http:\/\/127\.0\.0\.1:\d+)\r?\n/m)?.[1]

export function waitForRustOrigin(server){
  return new Promise((resolve,reject)=>{
    let stdout=''
    const timer=setTimeout(()=>fail(Error('Rust startup timed out')),20000)
    const cleanup=()=>{
      clearTimeout(timer)
      server.stdout.off('data',read)
      server.off('error',fail)
      server.off('close',closed)
    }
    const fail=error=>{cleanup();reject(error)}
    const closed=()=>fail(Error('Rust server closed before startup'))
    const read=chunk=>{
      stdout=(stdout+chunk).slice(-1048576)
      const origin=rustOrigin(stdout)
      if(origin){cleanup();resolve(origin)}
    }
    server.once('error',fail)
    server.once('close',closed)
    server.stdout.on('data',read)
  })
}
