import {createConnection} from 'node:net'
import {homedir} from 'node:os'
import {join, basename} from 'node:path'

export function allowed(file:string):boolean {
  if(/(^|[/\\])\.(ssh|aws|gnupg|kube)([/\\]|$)/i.test(file))return false
  return !/^(\.(npmrc|netrc|pypirc|git-credentials)$|\.env($|\.)|id_(ed25519|rsa)|credentials|secrets?)|\.(pem|key|p12|pfx|kdbx)$/i.test(basename(file))
}
const graphemes=new Intl.Segmenter('und',{granularity:'grapheme'})
function splitCluster(text:string,offset:number){
  if(offset<=0||offset>=text.length)return
  // ASCII only joins across a CRLF pair.
  if(text.charCodeAt(offset-1)<128&&text.charCodeAt(offset)<128&&text[offset-1]!=='\r')return
  const cluster=graphemes.segment(text).containing(offset)
  return cluster&&cluster.index<offset?cluster:undefined
}

export function validCaret(before:string,after:string){
  if(/[\uD800-\uDBFF]$/.test(before)||/^[\uDC00-\uDFFF]/.test(after))return false
  return !splitCluster(before+after,before.length)
}

export function context(before:string,after:string,offset=before.length) {
  // Anchor clipped context to a nearby line boundary. Typing can then
  // extend the same prefix instead of evicting its first character each time.
  let left=Math.max(0,before.length-4096)
  const prefix=before.slice(left)
  if(offset>4096){
    const boundary=prefix.slice(0,256).indexOf('\n')
    if(boundary>=0)left+=boundary+1
    else{
      // Long paragraphs may contain no newline. Start the word search
      // at a fixed document offset so crossing a space doesn't shift the
      // prompt on each word. Discard at most 255 leading UTF-16 units.
      const start=(128-(offset-prefix.length)%128)%128
      const split=prefix.slice(start,start+128).search(/[ \t\u3000。！？、]/)
      if(split>=0)left+=start+split+1
    }
  }
  const leading=splitCluster(before,left)
  if(leading)left=leading.index+leading.segment.length
  const right=splitCluster(after,1024)?.index??1024
  return {prefix:before.slice(left).replace(/^[\uDC00-\uDFFF]/,''),suffix:after.slice(0,right).replace(/[\uD800-\uDBFF]$/,'')}
}
export function request(data:object, signal:AbortSignal,timeoutMs=1100):Promise<string> {
  if(signal.aborted)return Promise.resolve('')
  // Serialization, socket setup and all reply fragments share one budget.
  const expires=performance.now()+timeoutMs
  const path=join(process.env.TSUGU_HOME || join(homedir(),'.tsugu'),'tsugu.sock')
  let frame:string
  try{frame=JSON.stringify(data)+'\n'}catch{return Promise.resolve('')}
  if(Buffer.byteLength(frame)>65536||signal.aborted||performance.now()>=expires)return Promise.resolve('')
  return new Promise(resolve=>{
    let socket:ReturnType<typeof createConnection>
    try{socket=createConnection(path)}catch{resolve('');return}
    const decoder=new TextDecoder('utf-8',{fatal:true})
    let done=false, bytes=0, body=''
    const cancel=()=>finish('')
    const deadline=setTimeout(cancel,Math.max(0,Math.ceil(expires-performance.now())))
    const finish=(value:string)=>{
      if(done)return
      done=true
      clearTimeout(deadline)
      signal.removeEventListener('abort',cancel)
      socket.destroy()
      resolve(value)
    }
    signal.addEventListener('abort',cancel,{once:true})
    socket.once('connect',()=>{
      if(done)return
      if(signal.aborted||performance.now()>=expires)return cancel()
      try{socket.write(frame)}catch{cancel()}
    })
    socket.on('error',cancel).once('end',cancel).once('close',cancel)
    socket.on('data',(chunk:Buffer)=>{
      if(done)return
      bytes+=chunk.length
      if(bytes>65536)return cancel()
      const end=chunk.indexOf(10)
      if(end!==-1&&end!==chunk.length-1)return cancel()
      try{
        body+=decoder.decode(chunk,{stream:end===-1})
        if(end!==-1){
          const value=JSON.parse(body)
          finish(typeof value==='string'&&!value.includes('\0')&&performance.now()<expires?value:'')
        }
      }catch{cancel()}
    })
    if(signal.aborted||performance.now()>=expires)cancel()
  })
}
