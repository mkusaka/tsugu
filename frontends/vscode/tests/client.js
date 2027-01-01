const test=require('node:test')
const assert=require('node:assert/strict')
const {allowed,context,request}=require('../out/client')
test('deny known secret file names',()=>{
  for(const p of ['.env.local','id_rsa','tls.pem','secrets.json'])assert.equal(allowed(p),false)
  assert.equal(allowed('main.rs'),true)
})
test('do not split surrogate pairs',()=>{
  const prefix='x'.repeat(4095),suffix='x'.repeat(1023)
  assert.deepEqual(context('🙂'+prefix,suffix+'🙂'),{prefix,suffix})
})
test('cancel before connection',async()=>{
  assert.equal(await request({},AbortSignal.abort()),'')
})

function simulatedSocket(t,opening=()=>{}){
  const net=require('node:net')
  const {EventEmitter}=require('node:events')
  const sockets=[]
  t.mock.method(net,'createConnection',()=>{
    opening()
    const socket=new EventEmitter()
    socket.write=frame=>{socket.frame=frame}
    socket.destroy=()=>{socket.destroyed=true}
    sockets.push(socket)
    return socket
  })
  return sockets
}
test('transport preserves UTF-8 split at every byte and rejects invalid replies',async t=>{
  const sockets=simulatedSocket(t)
  const signal=new AbortController().signal
  const bytes=Buffer.from('"続き🙂"\n')
  for(let i=1;i<bytes.length;i++){
    const result=request({},signal)
    const socket=sockets.at(-1)
    socket.emit('connect')
    socket.emit('data',bytes.subarray(0,i))
    socket.emit('data',bytes.subarray(i))
    assert.equal(await result,'続き🙂')
    assert.equal(socket.destroyed,true)
  }
  for(const input of ['false\n','"a"\n"b"\n','"unfinished','"' +'字'.repeat(22000)+'"\n',Buffer.from([34,255,34,10])]){
    const result=request({},signal)
    const socket=sockets.at(-1)
    socket.emit('data',Buffer.from(input))
    socket.emit('close')
    assert.equal(await result,'')
  }
})
test('reject oversized requests before opening a socket',async t=>{
  const sockets=simulatedSocket(t)
  assert.equal(await request({prefix:'字'.repeat(22000)},new AbortController().signal),'')
  assert.equal(sockets.length,0)
})
test('partial replies expire and late connections never write cancelled context', {timeout:2000},async t=>{
  const sockets=simulatedSocket(t)
  const controller=new AbortController()
  const pending=request({},controller.signal,25)
  const socket=sockets[0]
  socket.emit('data',Buffer.from('"partial'))
  assert.equal(await pending,'')
  assert.equal(socket.destroyed,true)
  const late=request({},controller.signal)
  controller.abort()
  sockets[1].emit('connect')
  assert.equal(await late,'')
  assert.equal(sockets[1].frame,undefined)
})
test('packaged extension license matches the project',()=>{
  const {readFileSync}=require('node:fs')
  const {resolve}=require('node:path')
  assert.equal(readFileSync(resolve(__dirname,'../LICENSE'),'utf8'),
    readFileSync(resolve(__dirname,'../../../LICENSE'),'utf8'))
})
test('exclude credential directories and configuration files',()=>{
  for(const name of ['.ssh/config','.aws/config','user/.kube/config','user/.gnupg/keyring',
    '.npmrc','.netrc','.pypirc','.git-credentials'])assert.equal(allowed(name),false)
  assert.equal(allowed('src/ssh/config.rs'),true)
})
test('expired connections never write or accept context before the timer callback',async t=>{
  const sockets=simulatedSocket(t)
  const signal=new AbortController().signal
  const pause=()=>Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,15)
  const connect=request({},signal,5)
  pause()
  sockets[0].emit('connect')
  assert.equal(sockets[0].frame,undefined)
  assert.equal(await connect,'')
  const response=request({},signal,5)
  sockets[1].emit('connect')
  pause()
  sockets[1].emit('data',Buffer.from('"late"\n'))
  assert.equal(await response,'')
})
test('drop only a short leading fragment of a clipped multiline prefix',()=>{
  const body='x'.repeat(3840)
  const line='x'.repeat(255)+'\n'
  assert.equal(context(line+body,'').prefix,line+body)
  assert.equal(context('!'+line+body,'').prefix,body)
  assert.equal(context('!'+line+body.slice(1),'',4097).prefix,'!'+line+body.slice(1))
  assert.equal(context('!\n'+body,'').prefix,'!\n'+body)
  assert.equal(context('!'.repeat(5000),'').prefix,'!'.repeat(4096))
})

test('framing and socket startup consume the transport deadline',async t=>{
  let clock=100
  t.mock.method(performance,'now',()=>clock)
  const signal=new AbortController().signal
  const sockets=simulatedSocket(t,()=>{clock+=20})
  const slow={toJSON(){clock+=20;return {prefix:'slow'}}}
  const framing=request(slow,signal,15)
  assert.equal(sockets.length,0)
  assert.equal(await framing,'')
  const opening=request({},signal,15)
  const socket=sockets.at(-1)
  socket.emit('connect')
  assert.equal(socket.frame,undefined)
  assert.equal(await opening,'')
  assert.equal(socket.destroyed,true)
})
test('a synchronous socket write failure closes the request',async t=>{
  const sockets=simulatedSocket(t)
  const reply=request({},new AbortController().signal)
  sockets[0].write=()=>{throw Error('disconnected')}
  sockets[0].emit('connect')
  assert.equal(await reply,'')
  assert.equal(sockets[0].destroyed,true)
})

test('single-line clipping keeps a stable word or clause boundary for partial acceptance',()=>{
  for(const unit of ['Check the report and deploy. ', '明日の予定です。資料をお送りします、', 'e.g. 🧰　詳細は別紙にあります。']){
    const text=unit.repeat(400)
    let prior='',stable=0
    for(let i=4500;i<=5500;i++){
      const {prefix,suffix}=context(text.slice(i-4096,i),'。',i)
      const start=i-prefix.length
      assert.ok(prefix.length>=3841&&prefix.length<=4096)
      assert.ok(/[ 	\u3000。！？、]/.test(text[start-1]))
      assert.ok(prefix===text.slice(start,i))
      assert.equal(suffix,'。')
      if(i>4500&&prefix===prior+text[i-1])stable++
      prior=prefix
    }
    assert.ok(stable>=992)
  }
  // An unbroken identifier and a complete document both stay intact.
  const token='identifier'.repeat(600)
  assert.equal(context(token,'').prefix,token.slice(-4096))
  const full='long word '.repeat(400)
  assert.equal(context(full,'').prefix,full)
})

test('clipping keeps complete graphemes and line endings on either side of the caret',()=>{
  for(const cluster of ['か\u3099','e\u0301','👩🏽‍💻','🇯🇵','✈️','\r\n']){
    for(let split=1;split<cluster.length;split++){
      const left='x'.repeat(4096-(cluster.length-split))
      const right='y'.repeat(1024-split)
      const result=context(cluster+left,right+cluster)
      assert.ok(result.prefix===left,'left edge split '+cluster+' at '+split)
      assert.ok(result.suffix===right,'right edge split '+cluster+' at '+split)
    }
    const prefix=cluster+'x'.repeat(4096-cluster.length)
    const suffix='x'.repeat(1024-cluster.length)+cluster
    assert.ok(context('!'+prefix,suffix+'!').prefix===(cluster==='\r\n'?prefix.slice(2):prefix))
    assert.ok(context('!'+prefix,suffix+'!').suffix===suffix)
  }
})
