const test=require('node:test')
const assert=require('node:assert/strict')
const Module=require('node:module')
const client=require('../out/client')
const events={}
const commands={}
const on=name=>fn=>{events[name]=fn; return {dispose(){}}}
const config={enabled:true}
const pos={isEqual:p=>pos===p}
const doc={fileName:'example.rs',languageId:'rust',uri:{scheme:'file',toString:()=> 'private-name'},version:1,
  getText:range=>range.end===pos?'fn demo() {':'\n}',positionAt:x=>x,offsetAt:()=>11}
const editor={document:doc,selection:{active:pos,isEmpty:true},selections:[{}]}
let provider
const v={
  InlineCompletionTriggerKind:{Invoke:0,Automatic:1},
  workspace:{isTrusted:true,onDidChangeWorkspaceFolders:on('folders'),getConfiguration:()=>({get:key=>config[key]}),getWorkspaceFolder:()=>undefined,
    onDidChangeTextDocument:on('edit'),onDidChangeConfiguration:on('config')},
  window:{state:{focused:true},onDidChangeWindowState:on('window'),activeTextEditor:editor,onDidChangeActiveTextEditor:on('focus'),onDidChangeTextEditorSelection:on('caret'),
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
  for(const change of ['cancel','edit','focus','caret','config','revision','window','folders']){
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
  assert.match(commands['tsugu.stats'](),/p50 [0-9]+ ms, p95 [0-9]+ ms, p99 [0-9]+ ms/)
  commands['tsugu.resetStats']()
  assert.match(commands['tsugu.stats'](),/p50 n\/a, p95 n\/a, p99 n\/a/)
  assert.match(commands['tsugu.stats'](),/0\/0/)
})
test('two open documents never share the same completion scope',async()=>{
  const scopes=[]
  const other={...doc}
  client.request=async req=>{scopes.push(req.scope);return 'result'}
  const folder={uri:{toString:()=> 'same-folder'}}
  const getFolder=v.workspace.getWorkspaceFolder
  v.workspace.getWorkspaceFolder=()=>folder
  try{
    await trigger()
    editor.document=other
    await provider.provideInlineCompletionItems(other,pos,{},{
      isCancellationRequested:false,onCancellationRequested:on('cancel')
    })
    editor.document=doc
    await trigger()
    assert.equal(scopes.length,3)
    assert.notEqual(scopes[0],scopes[1])
    assert.equal(scopes[0],scopes[2])
    assert.ok(scopes.every(s=>/^editor\.[0-9a-f-]{36}$/.test(s)))
  }finally{
    editor.document=doc
    v.workspace.getWorkspaceFolder=getFolder
  }
})
test('revalidate document identity, trust and selections before returning',async()=>{
  for(const change of [
    ()=>{editor.document={...doc}},
    ()=>{v.workspace.isTrusted=false},
    ()=>{editor.selection.isEmpty=false},
    ()=>{editor.selections.push({})},
    ()=>{doc.isClosed=true},
    ()=>{doc.languageId='typescript'},
    ()=>{doc.fileName='.env.local'},
    ()=>{doc.uri.scheme='untitled'},
    ()=>{doc.uri.authority='server'},
    ()=>{config.enabled=false},
    ()=>{v.window.state.focused=false}
  ]){
    client.request=async()=>{change();return 'late'}
    try{
      assert.deepEqual(await trigger(),[])
    }finally{
      editor.document=doc
      v.workspace.isTrusted=true
      editor.selection.isEmpty=true
      editor.selections=[{}]
      doc.isClosed=false
      doc.languageId='rust'
      doc.fileName='example.rs'
      doc.uri.scheme='file'
      delete doc.uri.authority
      config.enabled=true
      v.window.state.focused=true
    }
  }
})
test('unfocused windows cannot start context collection',async()=>{
  let reads=0
  const original=doc.getText
  doc.getText=()=>{reads++;return 'content'}
  v.window.state.focused=false
  try{
    assert.deepEqual(await trigger(),[])
    assert.equal(reads,0)
  }finally{
    v.window.state.focused=true
    doc.getText=original
  }
})
test('symbol providers cannot include paths, string literals or line breaks',async()=>{
  config.symbols=true
  let payload
  v.commands.executeCommand=async()=>['validName','private/path','"value"','break\nline','a'.repeat(65)].map(name=>({name}))
  client.request=async req=>{payload=req;return 'ok'}
  try{
    await trigger()
    assert.equal(payload.symbols,'validName')
  }finally{
    config.symbols=false
    delete v.commands.executeCommand
  }
})
test('late or cancelled definition lookups do not read related files',async()=>{
  const folder={}
  const original=v.workspace.getWorkspaceFolder
  const uri={scheme:'file',fsPath:'related.rs',toString:()=> 'fixture'}
  const hits=[{uri,range:{start:pos}}]
  let reads=0, requests=0
  v.workspace.getWorkspaceFolder=()=>folder
  v.workspace.textDocuments=[{uri,fileName:'related.rs',getWordRangeAtPosition:()=>({}),
    getText:()=>{reads++;return 'related'}}]
  config.definitions=true
  client.request=async()=>{requests++;return 'ok'}
  try{
    v.commands.executeCommand=async()=>{events.window();return hits}
    assert.deepEqual(await trigger(),[])
    assert.equal(requests,0)
    assert.equal(reads,0)
    let resolve
    const pending=new Promise(r=>{resolve=r})
    v.commands.executeCommand=()=>pending
    await trigger()
    assert.equal(requests,1)
    resolve(hits)
    await new Promise(r=>setImmediate(r))
    assert.equal(reads,0)
  }finally{
    config.definitions=false
    v.workspace.getWorkspaceFolder=original
    delete v.workspace.textDocuments
    delete v.commands.executeCommand
  }
})
test('explicit requests bypass burst delay and cancel waiting automatic work',async()=>{
  const calls=[]
  client.request=async req=>{ calls.push(req.prefix);return 'fresh' }
  const manual={triggerKind:v.InlineCompletionTriggerKind.Invoke}
  await trigger(manual)
  const automatic=trigger({triggerKind:v.InlineCompletionTriggerKind.Automatic})
  const now=trigger(manual)
  assert.equal(calls.length,2)
  assert.deepEqual(await automatic,[])
  assert.equal((await now)[0].text,'fresh')
  assert.equal(calls.length,2)
})

test('slow symbols and rejected definitions do not block plain completion',async()=>{
  const original=v.workspace.getWorkspaceFolder
  const folder={}
  const queries=[]
  let payload
  v.workspace.getWorkspaceFolder=()=>folder
  config.symbols=config.definitions=true
  client.request=async req=>{payload=req;return 'ok'}
  v.commands.executeCommand=async name=>{
    queries.push(name)
    if(name==='vscode.executeDocumentSymbolProvider')return new Promise(()=>{})
    throw new Error('unavailable')
  }
  try{
    const result=trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
    assert.equal(queries.length,3)
    assert.equal((await result)[0].text,'ok')
    assert.equal(payload.symbols,'')
  }finally{
    v.workspace.getWorkspaceFolder=original
    config.symbols=config.definitions=false
    delete v.commands.executeCommand
  }
})

test('short preview is opt-in and never replaces explicit completion',async()=>{
  const ops=[]
  client.request=async req=>{ops.push(req.op);return 'value'}
  const auto={triggerKind:v.InlineCompletionTriggerKind.Automatic}
  try{
    await trigger(auto)
    config.fastPreview=true
    await trigger(auto)
    await trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
    assert.deepEqual(ops,['complete','preview','complete'])
  }finally{delete config.fastPreview}
})

test('a stalled provider cannot discard identifiers from its sibling',async()=>{
  const original=v.workspace.getWorkspaceFolder
  const folder={}
  const uri={scheme:'file',fsPath:'related.rs',toString:()=> 'fixture'}
  const hits=[{uri,range:{start:pos}}]
  let payload
  v.workspace.getWorkspaceFolder=()=>folder
  v.workspace.textDocuments=[{uri,fileName:'related.rs',getWordRangeAtPosition:()=>({}),
    getText:()=> 'NearSymbol'}]
  config.definitions=true
  client.request=async req=>{payload=req;return 'ok'}
  try{
    for(const fast of ['vscode.executeDefinitionProvider','vscode.executeTypeDefinitionProvider']){
      payload=undefined
      v.commands.executeCommand=cmd=>cmd===fast?Promise.resolve(hits):new Promise(()=>{})
      await trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
      assert.equal(payload.symbols,'NearSymbol')
    }
  }finally{
    config.definitions=false
    v.workspace.getWorkspaceFolder=original
    delete v.workspace.textDocuments
    delete v.commands.executeCommand
  }
})
