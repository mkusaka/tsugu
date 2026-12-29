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
