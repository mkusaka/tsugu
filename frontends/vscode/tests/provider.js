const test=require('node:test')
const assert=require('node:assert/strict')
const Module=require('node:module')
const client=require('../out/client')
const events={}
const commands={}
const on=name=>fn=>{events[name]=fn; return {dispose(){}}}
const config={enabled:true}
const pos={isEqual:p=>pos===p}
const doc={fileName:'example.rs',languageId:'rust',uri:{toString:()=> 'private-name'},version:1,
  getText:range=>range.end===pos?'fn demo() {':'\n}',positionAt:x=>x,offsetAt:()=>11}
const editor={document:doc,selection:{active:pos,isEmpty:true},selections:[{}]}
let provider
const v={
  workspace:{isTrusted:true,getConfiguration:()=>({get:key=>config[key]}),getWorkspaceFolder:()=>undefined,
    onDidChangeTextDocument:on('edit'),onDidChangeConfiguration:on('config')},
  window:{activeTextEditor:editor,onDidChangeActiveTextEditor:on('focus'),onDidChangeTextEditorSelection:on('caret'),
    showInformationMessage:msg=>msg},
  commands:{registerCommand:(id,fn)=>{commands[id]=fn}},
  languages:{registerInlineCompletionItemProvider:(_,p)=>{provider=p}},
  Range:class{constructor(start,end){Object.assign(this,{start,end})}},
  InlineCompletionItem:class{constructor(text,range,command){Object.assign(this,{text,range,command})}}
}
const orig=Module._load
Module._load=function(name,...args){return name==='vscode'?v:orig.call(this,name,...args)}
require('../out/extension').activate({subscriptions:[]})
Module._load=orig
const trigger=(info={})=>provider.provideInlineCompletionItems(doc,pos,info,{
  isCancellationRequested:false,onCancellationRequested:on('cancel')
})
test('provider suppresses untrusted, secret and conflicting inputs',async()=>{
  client.request=()=>assert.fail('unexpected request')
  v.workspace.isTrusted=false
  assert.deepEqual(await trigger(),[])
  v.workspace.isTrusted=true
  doc.fileName='.env'
  assert.deepEqual(await trigger(),[])
  doc.fileName='example.rs'
  assert.deepEqual(await trigger({selectedCompletionInfo:{}}),[])
})
test('discard results on cancellation, revision, focus, caret or config change',async()=>{
  for(const change of ['cancel','edit','focus','caret','config','revision']){
    let called=false
    client.request=async()=>{
      called=true
      if(change==='revision')doc.version++
      else events[change]()
      return 'stale'
    }
    assert.deepEqual(await trigger(),[])
    assert.equal(called,true)
  }
})
test('send bounded context and count acceptance once',async()=>{
  let payload
  client.request=async req=>{payload=req;return 'true'}
  const [item]=await trigger()
  assert.equal(item.text,'true')
  assert.equal(payload.suffix,'\n}')
  assert.equal(payload.prefix,'fn demo() {')
  assert.equal(JSON.stringify(payload).includes('private-name'),false)
  for(let i=0;i<2;i++)commands[item.command.command](...item.command.arguments)
  assert.match(commands['tsugu.stats'](),/1\/1/)
  commands['tsugu.resetStats']()
  assert.match(commands['tsugu.stats'](),/0\/0/)
})
