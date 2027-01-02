const test=require('node:test')
const assert=require('node:assert/strict')
const Module=require('node:module')
const client=require('../out/client')
const transport=client.request
const events={}
const commands={}
const on=name=>fn=>{events[name]=fn; return {dispose(){}}}
const config={enabled:true}
const pos={isEqual:p=>pos===p}
const doc={eol:1,fileName:'example.rs',languageId:'rust',uri:{scheme:'file',toString:()=> 'private-name'},version:1,
  getText:range=>range.end===pos?'fn demo() {':'\n}',positionAt:x=>x,offsetAt:()=>11}
const editor={document:doc,selection:{active:pos,isEmpty:true},selections:[{}]}
let provider
const v={
  EndOfLine:{LF:1,CRLF:2},
  InlineCompletionTriggerKind:{Invoke:0,Automatic:1},
  workspace:{isTrusted:true,onDidChangeWorkspaceFolders:on('folders'),getConfiguration:()=>({get:key=>config[key]}),getWorkspaceFolder:()=>undefined,
    onDidOpenTextDocument:on('open'),onDidCloseTextDocument:on('close'),
    onDidChangeTextDocument:on('edit'),onDidChangeConfiguration:on('config')},
  window:{state:{focused:true},onDidChangeWindowState:on('window'),activeTextEditor:editor,onDidChangeActiveTextEditor:on('focus'),onDidChangeTextEditorSelection:on('caret'),
    showInformationMessage:msg=>msg},
  commands:{registerCommand:(id,fn)=>{commands[id]=fn}},
  languages:{registerInlineCompletionItemProvider:(_,p)=>{provider=p}},
  Range:class{constructor(start,end){Object.assign(this,{start,end})}},
  InlineCompletionItem:class{constructor(text,range,command){Object.assign(this,{text,insertText:text,range,command})}}
}
const orig=Module._load
Module._load=function(name,...args){return name==='vscode'?v:orig.call(this,name,...args)}
v.ExtensionMode={Production:1,Development:2,Test:3}
const activate=require('../out/extension').activate
assert.equal(activate({subscriptions:[],extensionMode:v.ExtensionMode.Production}),undefined)
assert.equal(activate({subscriptions:[],extensionMode:v.ExtensionMode.Development}),undefined)
const api=activate({subscriptions:[],extensionMode:v.ExtensionMode.Test})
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
      else if(change==='window')events.window({focused:false,active:true})
      else if(change==='edit')events.edit({document:doc,contentChanges:[{text:'x'}]})
      else if(change==='caret')events.caret({textEditor:editor})
      else if(change==='config')events.config({affectsConfiguration:section=>section==='tsugu'})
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
  const stats=api.providerStats()
  assert.deepEqual(stats,{returned:1,confirmed:1,provider_ms:stats.provider_ms})
  assert.ok(Number.isSafeInteger(stats.provider_ms) && stats.provider_ms>=0)
  stats.confirmed=10
  assert.equal(api.providerStats().confirmed,1)
  assert.match(commands['tsugu.stats'](),/1\/1/)
  assert.match(commands['tsugu.stats'](),/p50 [0-9]+ ms, p95 [0-9]+ ms, p99 [0-9]+ ms/)
  commands['tsugu.resetStats']()
  assert.match(commands['tsugu.stats'](),/p50 n\/a, p95 n\/a, p99 n\/a/)
  assert.deepEqual(api.providerStats(),{returned:0,confirmed:0,provider_ms:0})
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
    ()=>{doc.eol=v.EndOfLine.CRLF},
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
      doc.eol=v.EndOfLine.LF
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
    v.commands.executeCommand=async()=>{events.window({focused:false,active:true});return hits}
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

test('slow symbols and rejected definitions do not block plain completion',async t=>{
  // Let all three lookups start even if the process is descheduled during
  // dispatch. The still-pending symbol lookup must yield to the real timer.
  t.mock.method(performance,'now',()=>1000)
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

test('a stalled provider cannot discard identifiers from its sibling',async t=>{
  // Leave the stalled provider's timeout active, but don't let scheduling
  // delays turn the immediately resolved sibling into another late result.
  t.mock.method(performance,'now',()=>0)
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

test('a stale invocation cannot cancel a live follow-up after a partial answer',async()=>{
  const manual={triggerKind:v.InlineCompletionTriggerKind.Invoke}
  const other={...doc}
  const original=doc.getText
  const calls=[]
  let finish
  client.request=async (req,signal)=>{
    calls.push(req)
    if(calls.length===1)return 'a +'
    return new Promise(resolve=>{
      finish=()=>resolve(signal.aborted?'':' b')
    })
  }
  try{
    const [partial]=await trigger(manual)
    assert.equal(partial.text,'a +')
    events.edit({document:doc,contentChanges:[{text:'x'}]})
    doc.version++
    doc.getText=range=>range.end===pos?'fn demo() {a +':'\n}'
    const followUp=trigger(manual)
    for(const [document,cancelled] of [[other,false],[doc,true]]){
      const stale=await provider.provideInlineCompletionItems(document,pos,manual,{
        isCancellationRequested:cancelled,onCancellationRequested:on('cancel')
      })
      assert.deepEqual(stale,[])
    }
    finish()
    const [rest]=await followUp
    assert.equal(rest?.text,' b')
    assert.equal(calls.length,2)
    assert.equal(calls[1].scope,calls[0].scope)
    assert.equal(calls[1].prefix,calls[0].prefix+partial.text)
    assert.equal(calls[1].suffix,calls[0].suffix)
  }finally{
    doc.getText=original
    doc.version++
  }
})

test('a late partial answer cannot displace a newer reply or selected item',async()=>{
  const manual={triggerKind:v.InlineCompletionTriggerKind.Invoke}
  for(const conflict of [false,true]){
    let finish, signal
    client.request=(_req,active)=>{
      signal=active
      return new Promise(resolve=>{finish=resolve})
    }
    const old=trigger(manual)
    client.request=async()=>'a + b'
    const current=await trigger(conflict?{...manual,selectedCompletionInfo:{}}:manual)
    assert.equal(signal.aborted,true)
    finish('a +')
    assert.deepEqual(await old,[])
    if(conflict)assert.deepEqual(current,[])
    else assert.equal(current[0].text,'a + b')
  }
})

test('background editor activity leaves the current suggestion live',async()=>{
  const manual={triggerKind:v.InlineCompletionTriggerKind.Invoke}
  for(const notify of [
    ()=>events.edit({document:{...doc},contentChanges:[{text:'x'}]}),
    ()=>events.caret({textEditor:{...editor}}),
    ()=>events.config({affectsConfiguration:section=>section==='other'})
  ]){
    client.request=async()=>{notify();return 'live'}
    assert.equal((await trigger(manual))[0]?.text,'live')
  }
})

test('edits to a definition invalidate its identifier and any pending result',async()=>{
  const folder={}
  const original=v.workspace.getWorkspaceFolder
  const uri={scheme:'file',fsPath:'types.rs',toString:()=> 'types'}
  const related={uri,fileName:'types.rs',getWordRangeAtPosition:()=>({}),getText:()=> 'Thing'}
  const manual={triggerKind:v.InlineCompletionTriggerKind.Invoke}
  v.workspace.getWorkspaceFolder=()=>folder
  v.workspace.textDocuments=[related]
  config.definitions=true
  try{
    for(const early of [true,false]){
      let payload
      v.commands.executeCommand=async()=>{
        if(early)events.edit({document:related,contentChanges:[{text:'x'}]})
        return [{uri,range:{start:pos}}]
      }
      client.request=async req=>{
        payload=req
        if(!early)events.edit({document:related,contentChanges:[{text:'x'}]})
        return 'live'
      }
      const result=await trigger(manual)
      assert.equal(payload?.symbols,early?'':'Thing')
      assert.deepEqual(result.map(item=>item.text),early?['live']:[])
    }
  }finally{
    config.definitions=false
    v.workspace.getWorkspaceFolder=original
    delete v.workspace.textDocuments
    delete v.commands.executeCommand
  }
})

test('finishing a superseded request preserves the current edit listener',async()=>{
  const manual={triggerKind:v.InlineCompletionTriggerKind.Invoke}
  const pending=[]
  client.request=(_req,signal)=>new Promise(resolve=>pending.push({resolve,signal}))
  const old=trigger(manual)
  const current=trigger(manual)
  pending[0].resolve('old')
  assert.deepEqual(await old,[])
  assert.equal(pending[1].signal.aborted,false)
  events.edit({document:doc,contentChanges:[{text:'x'}]})
  assert.equal(pending[1].signal.aborted,true)
  pending[1].resolve('obsolete')
  assert.deepEqual(await current,[])
})

test('saving unchanged text does not cancel a suggestion',async()=>{
  client.request=async()=>{
    events.edit({document:doc,contentChanges:[]})
    return 'live'
  }
  const items=await trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
  assert.equal(items[0]?.text,'live')
})

test('activity changes in a focused window preserve a suggestion',async()=>{
  client.request=async()=>{
    events.window({focused:true,active:false})
    events.window({focused:true,active:true})
    return 'live'
  }
  const items=await trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
  assert.equal(items[0]?.text,'live')
})

test('closed and reopened definition sources invalidate only affected suggestions',async()=>{
  const folder={}
  const original=v.workspace.getWorkspaceFolder
  const uri={scheme:'file',fsPath:'other.rs',toString:()=> 'related'}
  const related={uri,fileName:'other.rs',getWordRangeAtPosition:()=>({}),getText:()=> 'Current'}
  const manual={triggerKind:v.InlineCompletionTriggerKind.Invoke}
  v.workspace.getWorkspaceFolder=()=>folder
  config.definitions=true
  try{
    for(const action of ['close','reopen','save','unrelated']){
      v.workspace.textDocuments=[related]
      let symbols
      v.commands.executeCommand=async()=>{
        if(action==='reopen'){
          events.close(related)
          const replacement={...related,getText:()=> 'Different'}
          v.workspace.textDocuments=[replacement]
          events.open(replacement)
        }
        return [{uri,range:{start:pos}}]
      }
      client.request=async req=>{
        symbols=req.symbols
        if(action==='save')events.edit({document:related,contentChanges:[]})
        if(action==='close')events.close(related)
        if(action==='unrelated')events.close({...related})
        return 'live'
      }
      const items=await trigger(manual)
      assert.equal(symbols,action==='reopen'?'':'Current')
      assert.deepEqual(items.map(item=>item.text),action==='close'?[]:['live'])
    }
  }finally{
    config.definitions=false
    v.workspace.getWorkspaceFolder=original
    delete v.workspace.textDocuments
    delete v.commands.executeCommand
  }
})

test('closing the active document cancels its reply and retires its scope',async()=>{
  const scopes=[]
  const manual={triggerKind:v.InlineCompletionTriggerKind.Invoke}
  client.request=async req=>{
    scopes.push(req.scope)
    if(scopes.length===1)events.close(doc)
    return 'live'
  }
  assert.deepEqual(await trigger(manual),[])
  events.open(doc)
  assert.equal((await trigger(manual))[0]?.text,'live')
  assert.notEqual(scopes[0],scopes[1])
})

test('symbol context keeps whole identifiers within both prompt limits',async()=>{
  config.symbols=true
  let payload
  const ask=async names=>{
    v.commands.executeCommand=async()=>names.map(name=>({name}))
    client.request=async req=>{payload=req;return 'ok'}
    await trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
    return payload.symbols.split(' ')
  }
  try{
    const long=Array.from({length:8},(_,i)=>'name'+i+'a'.repeat(59))
    assert.deepEqual(await ask([...long,'short']),[...long.slice(0,7),'short'])
    const short=Array.from({length:50},(_,i)=>'symbol'+i)
    assert.deepEqual(await ask(['bad/path','symbol0',...short]),short.slice(0,32).sort())
  }finally{
    config.symbols=false
    delete v.commands.executeCommand
  }
})

test('prefer nested symbols at the caret without descending into unrelated classes',async()=>{
  config.symbols=true
  let payload
  const local={name:'Current',range:{contains:p=>p===pos},children:[
    {name:'work',range:{contains:()=>true},children:[{name:'member'}]},
    {name:'helper'},{name:'private/path'}]}
  const other={name:'Elsewhere',range:{contains:()=>false},children:[{name:'notHere'}]}
  v.commands.executeCommand=async()=>[other,local]
  client.request=async req=>{payload=req;return 'ok'}
  try{
    await trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
    assert.equal(payload.symbols,'Current Elsewhere helper member work')
    // Lexicographically early outer names cannot crowd out local ones.
    const outer=Array.from({length:50},(_,i)=>({name:'A'+i}))
    v.commands.executeCommand=async()=>[...outer,local]
    await trigger({triggerKind:0})
    const names=payload.symbols.split(' ')
    assert.deepEqual(names,['member','work','helper','Current',...outer.slice(0,28).map(s=>s.name)].sort())
  }finally{
    config.symbols=false
    delete v.commands.executeCommand
  }
})

test('a burst in another document cannot delay the first automatic request',async t=>{
  t.mock.method(performance,'now',()=>1000)
  const calls=[]
  const other={...doc,fileName:'other.rs'}
  client.request=async req=>{calls.push(req.scope);return 'fresh'}
  try{
    await trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
    editor.document=other
    const pending=provider.provideInlineCompletionItems(other,pos,
      {triggerKind:v.InlineCompletionTriggerKind.Automatic},
      {isCancellationRequested:false,onCancellationRequested:on('cancel')})
    const immediate=calls.length
    await pending
    assert.equal(immediate,2)
    assert.notEqual(calls[0],calls[1])
  }finally{editor.document=doc}
})

test('provider startup consumes the same deadline as waiting for replies',async t=>{
  let clock=1000
  t.mock.method(performance,'now',()=>clock)
  const scheduled=[]
  const realTimer=setTimeout
  t.mock.method(global,'setTimeout',(fn,ms,...args)=>{
    scheduled.push(ms)
    return realTimer(fn,ms,...args)
  })
  config.symbols=true
  client.request=async()=> 'live'
  try{
    v.commands.executeCommand=()=>{
      clock+=22
      return new Promise(()=>{})
    }
    const [item]=await trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
    assert.equal(item.text,'live')
    assert.deepEqual(scheduled,[3])
  }finally{
    config.symbols=false
    delete v.commands.executeCommand
  }
})

test('cancellation releases a pending symbol wait without its timer',async t=>{
  t.mock.method(global,'setTimeout',()=>undefined)
  config.symbols=true
  client.request=()=>assert.fail('cancelled request reached the daemon')
  try{
    v.commands.executeCommand=()=>new Promise(()=>{})
    const pending=trigger({triggerKind:v.InlineCompletionTriggerKind.Invoke})
    events.cancel()
    const settled=await Promise.race([pending,new Promise(r=>setImmediate(()=>r('blocked')))])
    assert.deepEqual(settled,[])
  }finally{
    config.symbols=false
    delete v.commands.executeCommand
  }
})
test('long documents retain the same prefix while typing within a clipped line',async t=>{
  const retained='x'.repeat(4000)+'\nlet response = '
  const original='ignored'.repeat(24)+'\r\n'+retained
  let before
  t.mock.method(doc,'offsetAt',()=>before.length)
  t.mock.method(doc,'getText',({start,end})=>{
    if(end===pos){
      assert.equal(start,before.length-4096)
      return before.slice(start)
    }
    assert.equal(end,before.length+1024)
    return ';'
  })
  const sent=[]
  t.mock.method(client,'request',async payload=>{sent.push(payload);return ''})
  for(const typed of ['read','read_','read_data']){
    before=original+typed
    await trigger({triggerKind:0})
    assert.equal(sent.at(-1).prefix,retained+typed)
    assert.equal(sent.at(-1).suffix,';')
    assert.equal(sent.at(-1).scope,sent[0].scope)
  }
})

test('slow definition range lookup cannot read late text or cancel plain completion',async t=>{
  let clock=1000, lookups=0, reads=0, payload
  t.mock.method(performance,'now',()=>clock)
  const folder={}
  const uri={scheme:'file',fsPath:'slow.rs',toString:()=> 'slow'}
  const related={uri,fileName:'slow.rs',
    getWordRangeAtPosition:()=>{lookups++;clock+=26;return {}},
    getText:()=>{reads++;return 'Late'}}
  t.mock.method(v.workspace,'getWorkspaceFolder',()=>folder)
  v.workspace.textDocuments=[related]
  config.definitions=true
  v.commands.executeCommand=async()=>Array(4).fill({uri,range:{start:pos}})
  t.mock.method(client,'request',async req=>{
    payload=req
    events.edit({document:related,contentChanges:[{text:'x'}]})
    return 'live'
  })
  try{
    const items=await trigger({triggerKind:0})
    assert.equal(lookups,1)
    assert.equal(reads,0)
    assert.equal(payload.symbols,'')
    assert.equal(items[0]?.text,'live')
  }finally{
    config.definitions=false
    delete v.workspace.textDocuments
    delete v.commands.executeCommand
  }
})

test('document symbols that expire during traversal do not enter the prompt',async t=>{
  let clock=0, payload
  t.mock.method(performance,'now',()=>clock)
  config.symbols=true
  v.commands.executeCommand=async()=>[{name:'Late',range:{contains(){clock+=26;return true}}}]
  t.mock.method(client,'request',async req=>{payload=req;return 'live'})
  try{
    const [item]=await trigger({triggerKind:0})
    assert.equal(payload.symbols,'')
    assert.equal(item.text,'live')
  }finally{
    config.symbols=false
    delete v.commands.executeCommand
  }
})

test('plain text uses prose overlap and guards the original editor language',async t=>{
  const previous=doc.languageId
  const left='Reviewed the changes.\nReview', right='. Next.'
  let payload
  t.mock.method(doc,'offsetAt',()=>left.length)
  t.mock.method(doc,'getText',range=>range.end===pos?left:right)
  t.mock.method(client,'request',async req=>{payload=req;return 'ed the changes'})
  config.fastPreview=true
  try{
    doc.languageId='plaintext'
    const [item]=await trigger({triggerKind:v.InlineCompletionTriggerKind.Automatic})
    assert.equal(payload.op,'preview')
    assert.equal(payload.language,'text')
    assert.equal(left+item.text+right,'Reviewed the changes.\nReviewed the changes. Next.')
    await trigger({triggerKind:0})
    assert.equal(payload.language,'text')
    client.request=async()=>{doc.languageId='text';return 'obsolete'}
    assert.deepEqual(await trigger({triggerKind:0}),[])
  }finally{
    doc.languageId=previous
    delete config.fastPreview
  }
})

test('large ordered providers retain late nested symbols within the visit budget',async t=>{
  t.mock.method(performance,'now',()=>1000)
  let visits=0, payload
  const level=(tag,active,children=[])=>new Proxy(Array.from({length:4096},(_,i)=>({
    name:tag+i,
    range:{start:{isAfter:p=>p===pos&&i>active},contains:p=>p===pos&&i===active},
    children:i===active?children:[]
  })),{
    get(list,key){
      if(typeof key==='string'&&/^\d+$/.test(key))visits++
      return list[key]
    }
  })
  const items=level('Class',3800,level('Method',3456,[{name:'helper'}]))
  config.symbols=true
  v.commands.executeCommand=async()=>items
  t.mock.method(client,'request',async req=>{payload=req;return 'ok'})
  try{
    await trigger({triggerKind:0})
    const names=payload.symbols.split(' ')
    assert.ok(names.includes('helper') && names.includes('Method3456'))
    assert.ok(names.includes('Class3800'))
    assert.ok(!names.includes('Class0'))
    assert.ok(visits<=128)
  }finally{
    config.symbols=false
    delete v.commands.executeCommand
  }
})

test('flat symbol locations can also identify a late declaration',async t=>{
  t.mock.method(performance,'now',()=>1000)
  const items=Array.from({length:300},(_,i)=>({
    name:'Item'+i+'x'.repeat(57),
    location:{range:{start:{isAfter:()=>i>280},contains:()=>i===280}}
  }))
  let payload
  config.symbols=true
  v.commands.executeCommand=async()=>items
  t.mock.method(client,'request',async req=>{payload=req;return 'ok'})
  try{
    await trigger({triggerKind:0})
    // Only seven 64-character names fit. The enclosing declaration
    // follows twelve neighbors in the input, so it must be prioritized.
    const expected=[items[280],...items.slice(268,274)].map(s=>s.name).sort()
    assert.deepEqual(payload.symbols.split(' '),expected)
  }finally{
    config.symbols=false
    delete v.commands.executeCommand
  }
})

test('only a matching partial insertion skips the next burst delay',async t=>{
  t.mock.method(performance,'now',()=>1000)
  let prefix, calls=0
  t.mock.method(doc,'getText',range=>range.end===pos?prefix:';')
  t.mock.method(doc,'offsetAt',()=>prefix.length)
  t.mock.method(client,'request',async()=>{calls++;return 'format()'})
  for(const [fault,immediate] of [
    ['word',true],['letter',true],['changed',false],['replace',false],
    ['moved',false],['multi',false],['whole',false],['stale',false]
  ]){
    prefix='return '
    const [offered]=await trigger({triggerKind:0})
    const text=fault==='letter'?'f':fault==='whole'?offered.text:fault==='changed'?'foreign':'format'
    const edit={text,rangeOffset:prefix.length+(fault==='moved'?1:0),rangeLength:fault==='replace'?1:0}
    prefix+=text
    doc.version+=fault==='stale'?2:1
    events.edit({document:doc,contentChanges:fault==='multi'?[edit,edit]:[edit]})
    const before=calls
    const result=trigger({triggerKind:1})
    const started=calls>before
    if(!started)events.cancel()
    await result
    assert.equal(started,immediate,fault)
  }
})

test('equivalent provider orders send identical replay context while a changed set stays distinct',async t=>{
  t.mock.method(performance,'now',()=>1000)
  const requests=[]
  let names=['outer','helper','alpha']
  config.symbols=true
  v.commands.executeCommand=async()=>names.map(name=>({name}))
  t.mock.method(client,'request',async req=>{requests.push(req);return 'ok'})
  try{
    await trigger({triggerKind:0})
    names=['helper','alpha','outer','helper']
    await trigger({triggerKind:0})
    names=['helper','other','outer']
    await trigger({triggerKind:0})
    assert.equal(requests.length,3)
    assert.equal(requests[0].symbols,requests[1].symbols)
    assert.ok(requests[0].scope===requests[1].scope)
    assert.notEqual(requests[1].symbols,requests[2].symbols)
  }finally{
    config.symbols=false
    delete v.commands.executeCommand
  }
})

test('only a notification matching both the requested and live caret can keep a pending offer',async t=>{
  const current={active:pos,isEmpty:true}
  const moved={active:{isEqual:()=>false},isEmpty:true}
  const selected={active:pos,isEmpty:false}
  let call
  t.mock.method(client,'request',async (_,signal)=>{
    call()
    return signal.aborted?'':'kept'
  })
  for(const [label,reported,live,keep] of [
    ['duplicate',[current],current,true],
    ['reported move',[moved],current,false],
    ['reported selection',[selected],current,false],
    ['reported multicursor',[current,moved],current,false],
    ['live move',[current],moved,false],
    ['live selection',[current],selected,false],
    ['live multicursor',[current],current,false],
    ['revision',[current],current,false],
    ['empty notification',[],current,false]
  ]){
    call=()=>{
      const original=editor.selection
      const version=doc.version
      editor.selection=live
      if(label==='revision')doc.version++
      if(label==='live multicursor')editor.selections.push(moved)
      try{
        events.caret({textEditor:editor,selections:reported})
      }finally{
        // Even if the editor is back at the original point by delivery,
        // a real intervening selection change must have cancelled it.
        editor.selection=original
        doc.version=version
        if(label==='live multicursor')editor.selections.pop()
      }
    }
    const items=await trigger({triggerKind:0})
    assert.equal(items.length,keep?1:0,label)
  }
})

test('a thousand offers keep aggregate percentiles, outstanding IDs and resets separate',async t=>{
  let clock=0, latency=0, cancel=false
  t.mock.method(performance,'now',()=>clock)
  t.mock.method(client,'request',async()=>{
    clock+=latency
    if(cancel)events.cancel()
    return 'result'
  })
  const accept=command=>commands[command.command](...command.arguments)
  const reset=commands['tsugu.resetStats']
  const offers=[]
  reset()
  try{
    for(let i=0;i<1000;i++){
      if(i%10===0){
        cancel=true
        latency=5000
        assert.deepEqual(await trigger({triggerKind:0}),[])
        cancel=false
      }
      const bucket=i%100
      latency=bucket<70?3:bucket<95?80:bucket<99?370:12005
      const [item]=await trigger({triggerKind:0})
      offers.push(item.command)
    }
    // A late command must not count an item displaced by newer offers.
    for(const old of offers.slice(0,-128))accept(old)
    assert.deepEqual(api.providerStats(),{returned:1000,confirmed:0,provider_ms:156950})
    for(const recent of offers.slice(-128,-64)){
      accept(recent)
      accept(recent)
    }
    assert.match(commands['tsugu.stats'](),/64\/1000 .*Mean provider time 157 ms, p50 3 ms, p95 80 ms, p99 370 ms/)
    reset()
    const [fresh]=await trigger({triggerKind:0})
    for(const pending of offers.slice(-64))accept(pending)
    assert.deepEqual(api.providerStats(),{returned:1,confirmed:0,provider_ms:12005})
    accept(fresh.command)
    assert.match(commands['tsugu.stats'](),/1\/1 .*p50 ≥12000 ms, p95 ≥12000 ms, p99 ≥12000 ms/)
  }finally{
    reset()
  }
})

test('editing only the suffix disqualifies a late full or partially accepted reply',async t=>{
  let prefix, suffix, release, pending, prior
  t.mock.method(doc,'offsetAt',()=>prefix.length)
  t.mock.method(doc,'getText',range=>range.end===pos?prefix:suffix)
  t.mock.method(client,'request',async (payload,signal)=>{
    const lead=prefix.endsWith('counter')?'':'ter'
    if(pending){
      prior={payload,signal}
      await new Promise(resolve=>{release=resolve})
    }
    return lead+(payload.suffix===' // before'?' = 42;':' = 73;')
  })
  const edit=(rangeOffset,rangeLength,text)=>{
    doc.version++
    events.edit({document:doc,contentChanges:[{rangeOffset,rangeLength,text}]})
  }
  for(const partial of [false,true]){
    prefix='let counter = 42; // before\nlet counter = 73; // after\nlet coun'
    suffix=' // before'
    if(partial){
      const [item]=await trigger({triggerKind:0})
      assert.equal(item.text,'ter = 42;')
      prefix+=item.text.slice(0,3)
      edit(prefix.length-3,0,'ter')
    }
    const before=api.providerStats()
    pending=true
    const old=trigger({triggerKind:0})
    assert.equal(prior.signal.aborted,false)
    suffix=' // after'
    edit(prefix.length+4,6,'after')
    assert.equal(prior.signal.aborted,true)
    pending=false
    const [fresh]=await trigger({triggerKind:0})
    assert.equal(prior.payload.prefix,prefix)
    assert.equal(prior.payload.suffix,' // before')
    assert.equal(fresh.text,partial?' = 73;':'ter = 73;')
    release()
    assert.deepEqual(await old,[])
    commands[fresh.command.command](...fresh.command.arguments)
    assert.equal(api.providerStats().returned,before.returned+1)
    assert.equal(api.providerStats().confirmed,before.confirmed+1)
  }
})

test('burst delay accounts once for host scheduling since the most recent matching edit',async t=>{
  let clock=1000
  const waits=[]
  t.mock.method(performance,'now',()=>clock)
  t.mock.method(global,'setTimeout',(fn,ms)=>{waits.push(ms);queueMicrotask(fn)})
  t.mock.method(client,'request',async()=>'ready')
  const edit=()=>{
    doc.version++
    events.edit({document:doc,contentChanges:[{rangeOffset:11,rangeLength:0,text:'x'}]})
  }
  for(const [elapsed,delay] of [[0,55],[15,40],[54.5,1],[55,0],[85,0]]){
    await trigger({triggerKind:0})
    edit()
    clock+=elapsed
    await trigger({triggerKind:1})
    assert.deepEqual(waits.splice(0),delay?[delay]:[])
    await trigger({triggerKind:1})
    assert.deepEqual(waits.splice(0),[55])
  }
  edit()
  clock+=60
  edit()
  clock+=10
  await trigger({triggerKind:1})
  assert.deepEqual(waits.splice(0),[45])
  edit()
  clock+=60
  doc.version++
  await trigger({triggerKind:1})
  assert.deepEqual(waits.splice(0),[55])
})

test('bounded reads preserve UTF-16 offsets and immediate partial replies across long lines',async t=>{
  t.mock.method(performance,'now',()=>1000)
  const calls=[]
  let before,after,remaining
  t.mock.method(doc,'offsetAt',()=>before.length)
  t.mock.method(doc,'getText',range=>{
    const start=range.start===pos?before.length:range.start
    const end=range.end===pos?before.length:range.end
    assert.ok(start>=before.length-4128&&end<=before.length+1026)
    return (before+after).slice(start,end)
  })
  t.mock.method(client,'request',async req=>{calls.push(req);return remaining})
  remaining='続き'
  for(const cluster of ['か\u3099','🧑🏽‍💻','🇯🇵','\r\n']){
    for(let cut=1;cut<cluster.length;cut++){
      const head='x'.repeat(4096-cluster.length+cut)
      const tail='y'.repeat(1024-cut)
      before='x'.repeat(500)+cluster+head
      after=tail+cluster+'!'
      assert.equal((await trigger({triggerKind:0})).length,1)
      assert.equal(calls.at(-1).prefix,head)
      assert.equal(calls.at(-1).suffix,tail)
      before='x'.repeat(5000)+cluster.slice(0,cut)
      after=cluster.slice(cut)+'y'.repeat(2000)
      const count=calls.length
      assert.deepEqual(await trigger({triggerKind:0}),[])
      assert.equal(calls.length,count)
    }
  }
  let expected='x'.repeat(3990)+'\r\nlet value = '
  before='z'.repeat(500)+'\r\n'+expected
  after='y'.repeat(1023)+'か\u3099!'
  doc.eol=v.EndOfLine.CRLF
  t.after(()=>{doc.eol=v.EndOfLine.LF})
  const chunks=['か\u3099','🧑🏽‍💻','\r\n']
  remaining=chunks.join('')+'続き'
  let [item]=await trigger({triggerKind:0})
  const scope=calls.at(-1).scope
  for(const text of chunks){
    assert.equal(item.text,remaining)
    assert.equal(item.range.start,pos)
    assert.equal(item.range.end,pos)
    const edit={rangeOffset:before.length,rangeLength:0,text}
    before+=text
    expected+=text
    remaining=remaining.slice(text.length)
    doc.version++
    events.edit({document:doc,contentChanges:[edit]})
    const count=calls.length
    const result=trigger({triggerKind:1})
    assert.equal(calls.length,count+1)
    item=(await result)[0]
    assert.equal(calls.at(-1).scope,scope)
    assert.equal(calls.at(-1).prefix,expected.replaceAll('\r\n','\n'))
    assert.equal(calls.at(-1).suffix,'y'.repeat(1023))
  }
  assert.equal(item.text,'続き')
})

test('accepting part of a grapheme keeps the usual burst delay',async t=>{
  t.mock.method(performance,'now',()=>1000)
  let calls=0
  t.mock.method(client,'request',async()=>{calls++;return 'か\u3099続き'})
  const [offer]=await trigger({triggerKind:0})
  doc.version++
  events.edit({document:doc,contentChanges:[{rangeOffset:11,rangeLength:0,text:offer.text[0]}]})
  const pending=trigger({triggerKind:1})
  assert.equal(calls,1)
  events.cancel()
  assert.deepEqual(await pending,[])
})

test('LF suggestions neither duplicate a CRLF suffix nor lose replay on partial line acceptance',async t=>{
  t.mock.method(performance,'now',()=>1000)
  let before='fn main() {\r\n    ', after='\r\n}\r\n'
  let response='\n}'
  const calls=[]
  t.mock.method(doc,'getText',range=>range.end===pos?before:after)
  t.mock.method(doc,'offsetAt',()=>before.length)
  t.mock.method(client,'request',async req=>{calls.push(req);return response})
  doc.eol=v.EndOfLine.CRLF
  try{
    assert.deepEqual(await trigger({triggerKind:0}),[])
    response='let v = 1;\n    use_v(v);'
    const [item]=await trigger({triggerKind:0})
    const original=calls.at(-1)
    assert.equal(original.prefix,'fn main() {\n    ')
    assert.equal(original.suffix,'\n}\n')
    assert.equal(item.text,'let v = 1;\r\n    use_v(v);')
    const edit={rangeOffset:before.length,rangeLength:0,text:'let v = 1;\r\n'}
    before+=edit.text
    doc.version++
    events.edit({document:doc,contentChanges:[edit]})
    const count=calls.length
    response='    use_v(v);'
    const result=trigger({triggerKind:1})
    assert.equal(calls.length,count+1)
    assert.equal((await result)[0].text,response)
    assert.equal(calls.at(-1).prefix,original.prefix+'let v = 1;\n')
    assert.equal(calls.at(-1).suffix,original.suffix)
    assert.equal(calls.at(-1).scope,original.scope)
    response='\r\n}'
    assert.deepEqual(await trigger({triggerKind:0}),[])
    response='line1\r\nline2'
    assert.equal((await trigger({triggerKind:0}))[0].text,response)
    doc.eol=v.EndOfLine.LF
    before=before.replaceAll('\r\n','\n')
    after=after.replaceAll('\r\n','\n')
    assert.equal((await trigger({triggerKind:0}))[0].text,'line1\nline2')
  }finally{
    doc.eol=v.EndOfLine.LF
  }
})

test('split views sharing one document reject late replies after switching back and undoing',async t=>{
  const other={...editor,selection:{active:pos,isEmpty:true},selections:[{}]}
  const calls=[]
  t.mock.method(client,'request',(req,signal)=>new Promise(resolve=>calls.push({req,signal,resolve})))
  const focus=pane=>{
    v.window.activeTextEditor=pane
    events.focus(pane)
  }
  const change=(rangeLength,text,reason)=>{
    doc.version++
    events.edit({document:doc,reason,contentChanges:[{rangeOffset:11,rangeLength,text}]})
  }
  let prefix='fn demo() {'
  t.mock.method(doc,'getText',range=>range.end===pos?prefix:'\n}')
  t.mock.method(doc,'offsetAt',()=>prefix.length)
  const start=api.providerStats()
  try{
    const left=trigger({triggerKind:0})
    focus(other)
    assert.ok(calls[0].signal.aborted)
    prefix+='x'
    change(0,'x')
    const right=trigger({triggerKind:0})
    prefix=prefix.slice(0,-1)
    change(1,'',1)
    assert.ok(calls[1].signal.aborted)
    focus(editor)
    const current=trigger({triggerKind:0})
    events.caret({textEditor:other,selections:[{active:{},isEmpty:true}]})
    assert.equal(calls[2].signal.aborted,false)
    assert.equal(calls[1].req.prefix,prefix+'x')
    assert.deepEqual(calls[0].req,calls[2].req)
    calls[1].resolve('stale-right')
    calls[0].resolve('stale-left')
    assert.deepEqual(await right,[])
    assert.deepEqual(await left,[])
    calls[2].resolve('current')
    assert.equal((await current)[0]?.text,'current')
    assert.equal(api.providerStats().returned,start.returned+1)
    assert.equal(api.providerStats().confirmed,start.confirmed)
  }finally{focus(editor)}
})

test('a matching insertion in another pane or from undo/redo is not a partial acceptance',async t=>{
  const other={...editor,selection:{active:pos,isEmpty:true},selections:[{}]}
  const waits=[]
  t.mock.method(performance,'now',()=>1000)
  t.mock.method(global,'setTimeout',(fn,ms)=>{waits.push(ms);queueMicrotask(fn)})
  t.mock.method(client,'request',async()=>'format()')
  const focus=pane=>{
    v.window.activeTextEditor=pane
    events.focus(pane)
  }
  let prefix
  t.mock.method(doc,'getText',range=>range.end===pos?prefix:'\n}')
  t.mock.method(doc,'offsetAt',()=>prefix.length)
  for(const action of ['pane','roundtrip','live','window','undo','redo','background','normal']){
    try{
      prefix='return '
      const [item]=await trigger({triggerKind:0})
      if(action==='pane'||action==='roundtrip')focus(other)
      if(action==='roundtrip')focus(editor)
      if(action==='live')v.window.activeTextEditor=other
      if(action==='window'){
        events.window({focused:false})
        events.window({focused:true})
      }
      if(action==='background')events.edit({document:{...doc},contentChanges:[{text:'unrelated'}]})
      const reason=action==='undo'?1:action==='redo'?2:undefined
      const edit={rangeOffset:prefix.length,rangeLength:0,text:item.text.slice(0,3)}
      prefix+=edit.text
      doc.version++
      events.edit({document:doc,reason,contentChanges:[edit]})
      await trigger({triggerKind:1})
      assert.deepEqual(waits.splice(0),['normal','background'].includes(action)?[]:[55],action)
    }finally{focus(editor)}
  }
})

test('moving away and back invalidates the partial hint even when the next insertion matches',async t=>{
  const current={active:pos,isEmpty:true}
  const moved={active:{isEqual:()=>false},isEmpty:true}
  const selected={active:pos,isEmpty:false}
  const waits=[]
  const before=api.providerStats()
  t.mock.method(performance,'now',()=>1000)
  t.mock.method(global,'setTimeout',(fn,ms)=>{waits.push(ms);queueMicrotask(fn)})
  t.mock.method(client,'request',async()=>'format()')
  for(const [action,reported,live,keep] of [
    ['move',[moved],moved,false], ['selection',[selected],selected,false],
    ['reported move',[moved],current,false], ['live selection',[current],selected,false],
    ['multiple',[current,moved],current,false], ['duplicate',[current],current,true],
    ['background',[moved],current,true]
  ]){
    const [item]=await trigger({triggerKind:0})
    const original=editor.selection
    try{
      editor.selection=live
      events.caret({textEditor:action==='background'?{...editor}:editor,selections:reported})
      if(!live.isEmpty)assert.deepEqual(await trigger({triggerKind:0}),[])
    }finally{editor.selection=original}
    events.caret({textEditor:editor,selections:[current]})
    doc.version++
    events.edit({document:doc,contentChanges:[{rangeOffset:doc.offsetAt(pos),rangeLength:0,text:item.text[0]}]})
    await trigger({triggerKind:1})
    assert.deepEqual(waits.splice(0),keep?[]:[55],action)
  }
  assert.equal(api.providerStats().confirmed,before.confirmed)
})

test('rapid Japanese composition replacements cancel in-flight and queued replies without acceptance',async t=>{
  const before=api.providerStats()
  const requests=[]
  let value=''
  t.mock.method(performance,'now',()=>1000)
  t.mock.method(global,'setTimeout',(fn,ms)=>{assert.equal(ms,55);queueMicrotask(fn)})
  t.mock.method(doc,'getText',range=>range.end===pos?'入力: '+value:'。')
  t.mock.method(doc,'offsetAt',()=>4+value.length)
  t.mock.method(client,'request',(req,signal)=>new Promise(resolve=>requests.push({req,signal,resolve})))
  const replace=text=>{
    const edit={rangeOffset:4,rangeLength:value.length,text}
    value=text
    doc.version++
    events.edit({document:doc,contentChanges:[edit]})
  }
  const old=trigger({triggerKind:0})
  const pending=[]
  for(const text of ['k','か','か\u3099','が','がく','学']){
    replace(text)
    pending.push(trigger({triggerKind:1}))
  }
  assert.equal(requests.length,1)
  assert.ok(requests[0].signal.aborted)
  requests[0].resolve('old')
  assert.deepEqual(await old,[])
  const committed=pending.pop()
  for(const stale of pending)assert.deepEqual(await stale,[])
  assert.equal(requests.length,2)
  assert.equal(requests[1].req.prefix,'入力: 学')
  requests[1].resolve('習')
  assert.equal((await committed)[0].text,'習')
  assert.equal(api.providerStats().returned,before.returned+1)
  assert.equal(api.providerStats().confirmed,before.confirmed)
})

test('duplicate automatic triggers hand off one transport without extending its deadline',async t=>{
  const {EventEmitter,getEventListeners}=require('node:events')
  const sockets=[],timers=new Map()
  let clock=0,signal
  t.mock.method(performance,'now',()=>clock)
  t.mock.method(global,'setTimeout',(fn,ms)=>{timers.set(fn,clock+ms);return fn})
  t.mock.method(global,'clearTimeout',fn=>timers.delete(fn))
  t.mock.method(require('node:net'),'createConnection',()=>{
    const socket=new EventEmitter()
    socket.writes=socket.closed=0
    socket.write=()=>{socket.writes++}
    socket.destroy=()=>{socket.closed++}
    sockets.push(socket)
    return socket
  })
  t.mock.method(client,'request',(req,active,ms)=>{
    signal=active
    return transport(req,active,ms)
  })
  const call=()=>{
    const token={isCancellationRequested:false,listeners:new Set(),
      onCancellationRequested(fn){this.listeners.add(fn);return {dispose:()=>this.listeners.delete(fn)}},
      cancel(){this.isCancellationRequested=true;for(const fn of this.listeners)fn()}}
    const result=provider.provideInlineCompletionItems(doc,pos,{triggerKind:1},token)
    return {token,result}
  }
  config.timeoutMs=1000
  try{
    for(const mode of ['first','last','both','timeout','late','move','edit','triple']){
      events.close(doc)
      const before=api.providerStats()
      clock=0
      const old=call()
      const socket=sockets[0]
      socket.emit('connect')
      clock=40
      const current=call()
      assert.equal(sockets.length,1)
      assert.deepEqual([...timers.values()],[1000])
      if(mode==='first'||mode==='both')old.token.cancel()
      assert.equal(signal.aborted,false)
      assert.deepEqual(await old.result,[])
      assert.equal(old.token.listeners.size,0)
      assert.equal(current.token.listeners.size,1)
      let last=current
      if(mode==='triple'){
        last=call()
        assert.deepEqual(await current.result,[])
        assert.equal(current.token.listeners.size,0)
      }
      if(mode==='move')events.caret({textEditor:editor,selections:[]})
      if(mode==='edit')events.edit({document:doc,contentChanges:[{text:'x'}]})
      if(mode==='last'||mode==='both')last.token.cancel()
      if(mode==='timeout'||mode==='late')clock=1001
      if(mode==='timeout')timers.keys().next().value()
      socket.emit('data',Buffer.from('"value"\n'))
      const items=await last.result
      const expected=mode==='first'||mode==='triple'
      assert.deepEqual(items.map(item=>item.text),expected?['value']:[],mode)
      assert.equal(api.providerStats().returned,before.returned+Number(expected))
      assert.equal(api.providerStats().provider_ms,before.provider_ms+(expected?40:0))
      assert.equal(api.providerStats().confirmed,before.confirmed)
      assert.equal(last.token.listeners.size,0)
      assert.equal(getEventListeners(signal,'abort').length,0)
      assert.equal(socket.closed,1)
      assert.equal(socket.writes,1)
      assert.equal(timers.size,0)
      assert.equal(sockets.length,1)
      sockets.pop()
    }
  }finally{delete config.timeoutMs}
})

test('only live identical automatic requests without enrichment may share a response',async t=>{
  let clock=0
  t.mock.method(performance,'now',()=>clock)
  const auto={triggerKind:1}
  const calls=[]
  t.mock.method(client,'request',(req,signal)=>new Promise(resolve=>{
    calls.push({req,signal,resolve})
    signal.addEventListener('abort',()=>resolve(''))
  }))
  v.commands.executeCommand=async()=>[]
  try{
    for(const mode of ['manual','manual-first','preview','timeout','symbols','definitions','revision','done','cancelled']){
      events.close(doc)
      calls.length=0
      const first=trigger(mode==='manual-first'?{triggerKind:0}:auto)
      if(mode==='done'){
        calls[0].resolve('one')
        assert.equal((await first)[0].text,'one')
      }
      if(mode==='revision')doc.version++
      if(mode==='preview')config.fastPreview=true
      if(mode==='timeout')config.timeoutMs=950
      if(mode==='symbols')config.symbols=true
      if(mode==='definitions')config.definitions=true
      if(mode==='cancelled')events.cancel()
      clock+=200
      const second=trigger(mode==='manual'?{triggerKind:0}:auto)
      await new Promise(resolve=>setImmediate(resolve))
      assert.equal(calls.length,2,mode)
      if(mode!=='done'){
        assert.ok(calls[0].signal.aborted,mode)
        assert.deepEqual(await first,[])
      }
      calls[1].resolve('two')
      assert.equal((await second)[0].text,'two')
      for(const key of ['fastPreview','timeoutMs','symbols','definitions'])delete config[key]
    }
  }finally{
    for(const key of ['fastPreview','timeoutMs','symbols','definitions'])delete config[key]
    delete v.commands.executeCommand
  }
})

test('a synchronous burst keeps a single cancellation listener and returns only the final reply',async t=>{
  events.close(doc)
  const before=api.providerStats()
  let live=0,peak=0,checks=0,sends=0,finish
  t.mock.method(client,'request',()=>new Promise(resolve=>{sends++;finish=resolve}))
  const results=[]
  const size=4096
  for(let i=0;i<size;i++){
    const token={
      get isCancellationRequested(){checks++;return false},
      onCancellationRequested(){
        peak=Math.max(peak,++live)
        let disposed=false
        return {dispose(){
          assert.equal(disposed,false)
          disposed=true
          live--
        }}
      }
    }
    results.push(provider.provideInlineCompletionItems(doc,pos,{triggerKind:1},token))
  }
  finish('burst')
  const all=await Promise.all(results)
  assert.equal(peak,1)
  assert.equal(live,0)
  assert.equal(sends,1)
  assert.ok(checks<4*size)
  assert.equal(all.slice(0,-1).flat().length,0)
  assert.deepEqual(all.at(-1).map(item=>item.text),['burst'])
  assert.equal(api.providerStats().returned,before.returned+1)
  assert.equal(api.providerStats().confirmed,before.confirmed)
})

test('dismiss an already offered completion only after a real right-context change at the same caret',async t=>{
  const original={selection:editor.selection,selections:editor.selections}
  let prefix,suffix,calls,pending,resolve
  const position=offset=>({offset,isEqual:other=>other.offset===offset})
  const move=offset=>{
    editor.selection={isEmpty:true,active:position(offset)}
    editor.selections=[editor.selection]
    events.caret({textEditor:editor,selections:editor.selections})
  }
  t.mock.method(doc,'getText',range=>(prefix+suffix).slice(range.start.offset,range.end.offset))
  t.mock.method(doc,'offsetAt',p=>p.offset)
  t.mock.method(doc,'positionAt',position)
  t.mock.method(client,'request',async()=>pending?new Promise(done=>{resolve=done}):'ter = 42;')
  const offer=()=>provider.provideInlineCompletionItems(doc,editor.selection.active,{triggerKind:0},{
    isCancellationRequested:false,onCancellationRequested:on('cancel')
  })
  try{
    const batched=['edit-first','word-first','caret-updated','same-word','distant-word',
      'other-left','other-caret','other-pane','other-selection','full-word','wrong-word','undo-word']
    const repeated=['same-change','far-change','same-partial','far-partial','partial-same','partial-far']
    for(const mode of [...batched,'replace','delete','partial','pending','error','throw','multi',...repeated,
      'accepted','accepted-reset','accepted-partial','older-accepted',
      'same','beyond','selection','moved','pane','focus','closed','config','version','save','other','left','at']){
      events.close(doc)
      prefix='let coun'
      suffix=' // before'+((mode.includes('far')||mode==='distant-word')?'\n'+'x'.repeat(1100):'')
      move(prefix.length)
      calls=[]
      pending=false
      v.commands.executeCommand=id=>{
        calls.push(id)
        if(mode==='throw')throw Error('unavailable')
        if(mode==='error')return Promise.reject(Error('unavailable'))
        return Promise.resolve()
      }
      const earlier=mode==='older-accepted'?(await offer())[0]:undefined
      const [item]=await offer()
      let before=api.providerStats()
      assert.equal(item.insertText,'ter = 42;')
      if(batched.includes(mode)){
        // A formatter and matching prefix insertion can share a revision.
        const text=mode==='full-word'?item.insertText:mode==='wrong-word'?'HER':'ter'
        const word={rangeOffset:prefix.length,rangeLength:0,text}
        const change={rangeOffset:prefix.length+4,rangeLength:6,text:mode==='same-word'?'before':'after'}
        if(mode==='distant-word')Object.assign(change,{rangeOffset:prefix.length+suffix.length,rangeLength:0,text:'x'})
        const edits=mode==='word-first'?[word,change]:[change,word]
        if(mode==='other-left')edits.push({rangeOffset:0,rangeLength:1,text:'L'})
        if(mode==='other-caret')edits.push({...word})
        if(mode==='other-pane')v.window.activeTextEditor={...editor}
        if(mode==='other-selection')editor.selection.isEmpty=false
        prefix+=text
        suffix=mode==='distant-word'?suffix+'x':suffix.replace('before',change.text)
        if(mode==='caret-updated')editor.selection.active=position(prefix.length)
        doc.version++
        events.edit({document:doc,contentChanges:edits,reason:mode==='undo-word'?1:undefined})
        v.window.activeTextEditor=editor
        const stale=['edit-first','word-first','caret-updated'].includes(mode)
        assert.deepEqual(calls,stale?['editor.action.inlineSuggest.hide']:[],mode)
        move(prefix.length)
        if(mode==='same-word'||mode==='distant-word'){
          doc.version++
          suffix=suffix.replace('before','after')
          events.edit({document:doc,contentChanges:[{rangeOffset:prefix.length+4,rangeLength:6,text:'after'}]})
          assert.deepEqual(calls,['editor.action.inlineSuggest.hide'],mode)
        }
        continue
      }
      // A no-op replacement or an edit beyond the 1024-unit window
      // can precede a real edit, on either side of partial acceptance.
      const harmless=()=>{
        const distant=mode.includes('far')
        const edit=distant?{rangeOffset:prefix.length+suffix.length,rangeLength:0,text:'x'}
          :{rangeOffset:prefix.length+4,rangeLength:6,text:'before'}
        if(distant)suffix+='x'
        doc.version++
        events.edit({document:doc,contentChanges:[edit]})
        assert.deepEqual(calls,[])
      }
      if(repeated.includes(mode)&&!mode.startsWith('partial-'))harmless()
      if(mode.includes('partial')||mode==='pending'){
        const edit={rangeOffset:prefix.length,rangeLength:0,text:'ter'}
        prefix+=edit.text
        doc.version++
        events.edit({document:doc,contentChanges:[edit]})
        move(prefix.length)
        assert.deepEqual(calls,[])
      }
      if(mode.startsWith('partial-'))harmless()
      // A full acceptance callback retires only its own item. Keep a
      // strong reference here to simulate a peer winning before GC.
      if(mode.includes('accepted')){
        if(mode==='accepted-reset')commands['tsugu.resetStats']()
        const {command}=earlier??item
        commands[command.command](...command.arguments)
        const after=api.providerStats()
        assert.equal(after.confirmed,mode==='accepted-reset'?0:before.confirmed+1)
        before=after
      }
      let next
      if(mode==='pending'){
        pending=true
        next=offer()
      }
      if(mode==='selection')editor.selection.isEmpty=false
      if(mode==='moved'){move(0);move(prefix.length)}
      if(mode==='pane')v.window.activeTextEditor={...editor}
      if(mode==='focus')events.window({focused:false})
      if(mode==='closed')events.close(doc)
      if(mode==='config')events.config({affectsConfiguration:()=>true})
      const replacement=mode==='same'?'before':mode==='delete'?'':'after'
      const offset=mode==='left'?0:mode==='at'?prefix.length:mode==='beyond'?prefix.length+1025:prefix.length+4
      const changes=[{rangeOffset:offset,rangeLength:6,text:replacement}]
      if(mode==='multi')changes.push({rangeOffset:prefix.length+1,rangeLength:1,text:'!'})
      if(mode!=='save')doc.version+=mode==='version'?2:1
      suffix=suffix.replace('before',replacement)
      events.edit({document:mode==='other'?{...doc}:doc,contentChanges:mode==='save'?[]:changes})
      v.window.activeTextEditor=editor
      if(next){resolve('stale');assert.deepEqual(await next,[])}
      const hide=['replace','delete','partial','pending','error','throw','multi','older-accepted',...repeated].includes(mode)
      assert.deepEqual(calls,hide?['editor.action.inlineSuggest.hide']:[],mode)
      assert.deepEqual(api.providerStats(),before)
    }
  }finally{
    delete v.commands.executeCommand
    Object.assign(editor,original)
    v.window.activeTextEditor=editor
    events.close(doc)
  }
})

test('duplicates before dispatch cannot restart the burst delay or retain superseded listeners',async t=>{
  const timers=new Map()
  let clock=1000,requests=0,listeners=0,peak=0
  t.mock.method(performance,'now',()=>clock)
  t.mock.method(global,'setTimeout',(fn,ms)=>{timers.set(fn,clock+ms);return fn})
  t.mock.method(global,'clearTimeout',fn=>timers.delete(fn))
  t.mock.method(client,'request',async()=>{requests++;return 'fresh'})
  const call=()=>provider.provideInlineCompletionItems(doc,pos,{triggerKind:1},{
    isCancellationRequested:false,onCancellationRequested(){
      peak=Math.max(peak,++listeners)
      return {dispose(){listeners--}}
    }
  })
  for(const mode of ['same','timer','edit','focus','version','caret']){
    events.close(doc)
    await trigger({triggerKind:0})
    doc.version++
    events.edit({document:doc,contentChanges:[{rangeOffset:11,rangeLength:0,text:'x'}]})
    const at=clock
    clock+=15
    const before=api.providerStats()
    requests=peak=0
    const calls=[call()]
    assert.deepEqual([...timers.values()],[at+55])
    clock+=20
    for(let i=0;i<128;i++)calls.push(call())
    assert.deepEqual([...timers.values()],[at+55])
    assert.equal(peak,1)
    assert.equal(requests,0)
    if(mode==='edit'||mode==='version')doc.version++
    if(mode==='edit')events.edit({document:doc,contentChanges:[{rangeOffset:12,rangeLength:0,text:'y'}]})
    if(mode==='focus')events.focus()
    if(mode==='caret')events.caret({textEditor:editor,selections:[]})
    clock+=20
    if(mode==='timer')timers.keys().next().value()
    else calls.push(call())
    if(!['same','timer'].includes(mode)){
      clock+=mode==='edit'?35:55
      assert.deepEqual([...timers.values()],[clock])
      timers.keys().next().value()
    }
    const items=await Promise.all(calls)
    assert.equal(items.slice(0,-1).flat().length,0)
    assert.deepEqual(items.at(-1).map(item=>item.text),['fresh'])
    assert.equal(requests,1)
    assert.equal(listeners,0)
    assert.equal(timers.size,0)
    if(mode==='same'||mode==='timer')assert.equal(api.providerStats().provider_ms-before.provider_ms,40)
  }
})

test('a suffix echo needs independent evidence for the extra characters',async t=>{
  let left,right,reply,names
  t.mock.method(doc,'getText',range=>range.end===pos?left:right)
  t.mock.method(doc,'offsetAt',()=>left.length)
  t.mock.method(client,'request',async()=>reply)
  v.commands.executeCommand=async()=>names.map(name=>({name}))
  try{
    for(const [language,prefix,suffix,insert,symbols,allow] of [
      ['typescript','return addre','s;','s',['address'],true],
      ['python','return succe','s\n','s',['success'],true],
      ['python','return success\n    return succe','s\n','s',[],true],
      ['typescript','return ((x));\n    return ((x',');\n}',')',[],true],
      ['typescript','return ((x);\nreturn ((x));\nreturn ((x',');\n}',')',[],false],
      ['python','return succe','s\n','s',['success','succes'],false],
      ['python','return succe','s\n','s',['success','successes'],false],
      ['python','return succe','s\n','s',[],false],
      ['python','return x','x\n','x',['xxx'],false],
      ['python','return 日succe','s\n','s',['success'],false],
      ['typescript','return addre','ss;','s',['address'],false],
      ['typescript','return ((x',');\n}',')',[],false],
      ['typescript','return x;\n    return x',';\n}',';',[],false],
      ['typescript','return x;;\n    return x',';\n}',';\n',[],false],
      ['typescript','return x;;\n    return x',';\n}',';',[],false],
      ['plaintext','return success\nreturn succe','s\n','s',[],false]
    ]){
      left=prefix;right=suffix;reply=insert;names=symbols
      doc.languageId=language
      config.symbols=names.length>0
      const items=await trigger({triggerKind:0})
      assert.deepEqual(items.map(item=>item.text),allow?[insert]:[],language+' '+prefix)
      if(allow)assert.ok(items[0].range.start===pos&&items[0].range.end===pos)
    }
  }finally{
    config.symbols=false
    doc.languageId='rust'
    delete v.commands.executeCommand
  }
})

test('TS and JS partial acceptance rejects late replies after cancellation or peer edits',async t=>{
  const previous=v.window.activeTextEditor
  let answer, release, signal
  const requests=[]
  t.mock.method(client,'request',(request,current)=>{
    requests.push(request)
    signal=current
    return answer===undefined?new Promise(resolve=>{release=resolve}):Promise.resolve(answer)
  })
  const calls=[]
  v.commands.executeCommand=id=>calls.push(id)
  config.fastPreview=true
  try{
    for(const languageId of ['typescript','javascript']){
      for(const outcome of ['cancel','selected','peer','retry']){
        let prefix='return ((input));\nreturn ((inpu'
        const suffix=');'
        const positionAt=offset=>({offset,isEqual:p=>p.offset===offset})
        const target={...doc,languageId,fileName:languageId==='typescript'?'word.ts':'word.js',
          version:1,positionAt,offsetAt:p=>p.offset,
          getText:range=>(prefix+suffix).slice(range.start.offset,range.end.offset)}
        const selection={isEmpty:true,active:positionAt(prefix.length)}
        const pane={document:target,selection,selections:[selection]}
        v.window.activeTextEditor=pane
        const request=(info={triggerKind:1})=>provider.provideInlineCompletionItems(target,selection.active,info,{
          isCancellationRequested:false,onCancellationRequested:on('cancel')
        })
        const insert=text=>{
          const rangeOffset=prefix.length
          prefix+=text
          target.version++
          events.edit({document:target,contentChanges:[{rangeOffset,rangeLength:0,text}]})
          selection.active=positionAt(prefix.length)
          events.caret({textEditor:pane,selections:pane.selections})
        }
        answer='t)'
        const [item]=await request()
        const before=api.providerStats()
        const first=requests.at(-1)
        insert(item.insertText.slice(0,1))
        answer=undefined
        const pending=request()
        const latest=requests.at(-1)
        assert.equal(latest.prefix,prefix)
        assert.equal(latest.suffix,suffix)
        assert.equal(latest.scope,first.scope)
        assert.equal(latest.language,languageId)
        assert.equal(latest.op,'preview')
        const old=signal
        if(outcome==='selected')assert.deepEqual(await request({triggerKind:0,selectedCompletionInfo:{}}),[])
        else if(outcome==='peer')insert(' + 1)')
        else events.cancel()
        assert.equal(old.aborted,true)
        release(')')
        assert.deepEqual(await pending,[])
        assert.deepEqual(api.providerStats(),before)
        assert.deepEqual(calls,[])
        if(outcome==='retry'){
          answer=')'
          const [live]=await request({triggerKind:0})
          assert.equal(requests.at(-1).op,'complete')
          assert.equal(live.insertText,')')
          insert(live.insertText)
          commands[live.command.command](...live.command.arguments)
          assert.equal(api.providerStats().confirmed,before.confirmed+1)
        }
        events.close(target)
      }
    }
  }finally{
    config.fastPreview=false
    v.window.activeTextEditor=previous
    delete v.commands.executeCommand
  }
})
