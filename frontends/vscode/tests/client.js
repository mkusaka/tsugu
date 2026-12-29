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

function simulatedSocket(t){
  const net=require('node:net')
  const {EventEmitter}=require('node:events')
  const sockets=[]
  t.mock.method(net,'createConnection',()=>{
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
