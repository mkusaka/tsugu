// Real editor transport on hosts where Unix sockets are available.
const {test}=require('node:test')
const assert=require('node:assert/strict')
const {spawn}=require('node:child_process')
const fs=require('node:fs')
const os=require('node:os')
const path=require('node:path')
const {once}=require('node:events')
const {setTimeout:delay}=require('node:timers/promises')
const {request}=require('../out/client')

test('editor to daemon: UTF-8, isolation, suffix, recovery and cancellation',
  {skip:process.env.TSUGU_SOCKET_TEST!=='1',timeout:15000},async t=>{
    const dir=fs.mkdtempSync(path.join(os.tmpdir(),'tg-'))
    const bin=path.resolve(__dirname,'../../../target/release/tsugud')
    process.env.TSUGU_HOME=dir
    let daemon
    async function start(){
      daemon=spawn(bin,[],{stdio:'ignore',env:{...process.env,TSUGU_LAZY_MODELS:'1'}})
      await once(daemon,'spawn')
      for(let n=0;n<100;n++){
        if(await call('status'))return
        await delay(20)
      }
      assert.fail('daemon unavailable')
    }
    async function stop(){
      if(daemon?.pid&&daemon.exitCode===null&&!daemon.signalCode){
        const exit=once(daemon,'exit')
        daemon.kill()
        await exit
      }
    }
    t.after(async()=>{await stop();fs.rmSync(dir,{force:true,recursive:true})})
    const base={scope:'fixture',language:'rust',prefix:'let input = '}
    function call(op,extra={}){
      return request({...base,op,...extra},new AbortController().signal)
    }
    await start()
    const value='"日本語";'
    await call('learn',{value})
    assert.equal(await call('complete',{suffix:';'}),'"日本語"')
    assert.equal(await call('complete',{scope:'other'}),'')
    const pending=new AbortController()
    const result=request({...base,op:'complete'},pending.signal)
    pending.abort()
    assert.equal(await result,'')
    await stop()
    assert.equal(await call('complete'),'')
    await start()
    assert.equal(await call('complete'),value)
    await call('reset')
    assert.equal(await call('complete'),'')
  })
