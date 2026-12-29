import {createConnection} from 'node:net'
import {homedir} from 'node:os'
import {join, basename} from 'node:path'

export function allowed(file:string):boolean {
  return !/^(\.env($|\.)|id_(ed25519|rsa)|credentials|secrets?)|\.(pem|key|p12|pfx|kdbx)$/i.test(basename(file))
}
export function context(before:string,after:string) {
  return {prefix:before.slice(-4096).replace(/^[\uDC00-\uDFFF]/,''),suffix:after.slice(0,1024).replace(/[\uD800-\uDBFF]$/,'')}
}
export function request(data:object, signal:AbortSignal,timeoutMs=1100):Promise<string> {
  if(signal.aborted)return Promise.resolve('')
  const path=join(process.env.TSUGU_HOME || join(homedir(),'.tsugu'),'tsugu.sock')
  return new Promise(resolve=>{
    let body=''
    const socket=createConnection(path)
    const cancel=()=>finish('')
    const finish=(value:string)=>{
      signal.removeEventListener('abort',cancel)
      socket.destroy()
      resolve(value)
    }
    signal.addEventListener('abort',cancel,{once:true})
    socket.setTimeout(timeoutMs,cancel)
    socket.setEncoding('utf8')
    socket.on('connect',()=>socket.write(JSON.stringify(data)+'\n'))
    socket.on('error',cancel).on('end',cancel)
    socket.on('data',chunk=>{
      body+=chunk
      if(body.length>65536)return cancel()
      if(body.includes('\n')){
        try{
          const value=JSON.parse(body)
          finish(typeof value==='string'?value:'')
        }catch{cancel()}
      }
    })
  })
}
