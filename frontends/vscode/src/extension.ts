import * as v from 'vscode'
import {createHash,randomUUID} from 'node:crypto'
import {allowed,context,request,validCaret} from './client'

const identifier=(name:string)=>typeof name==='string'&&/^[a-zA-Z_$][a-zA-Z0-9_$]{0,63}$/.test(name)

type ProviderSymbol=v.DocumentSymbol|v.SymbolInformation
const symbolRange=(s:ProviderSymbol)=>'range' in s?s.range:s.location?.range

// Visit the enclosing declarations first. A provider may also return a
// flat list or cyclic data, so bound both the depth and the total work.
function nearby(items:ProviderSymbol[],pos:v.Position,expired:()=>boolean){
  const names:string[]=[]
  let remaining=128
  const visit=(list:ProviderSymbol[],depth:number)=>{
    if(!list?.length||!remaining||expired())return
    // Source-ordered providers can return thousands of top-level symbols.
    // Locate the last start at or before the caret. Charge probes against
    // the same budget and leave room for nested members.
    let low=0, high=list.length
    if(high>Math.ceil(remaining/2)){
      while(low<high&&remaining>1){
        if(expired())return
        const middle=Math.floor((low+high)/2)
        const start=symbolRange(list[middle])?.start
        remaining--
        if(!start?.isAfter){low=0;break}
        if(start.isAfter(pos))high=middle
        else low=middle+1
      }
    }
    const count=depth?Math.ceil(remaining/2):remaining
    const offset=Math.max(0,low-1-Math.min(12,Math.floor((count-1)/2)))
    const level=list.slice(offset,offset+count)
    remaining-=level.length
    const enclosing=level.find(s=>symbolRange(s)?.contains(pos))
    if(enclosing){
      if(depth>0&&'children' in enclosing)visit(enclosing.children,depth-1)
      names.push(enclosing.name)
    }
    for(const item of level)if(item!==enclosing)names.push(item.name)
  }
  visit(items,4)
  return names.filter(identifier)
}

function symbolContext(names:string[]){
  const kept:string[]=[]
  let length=0
  for(const name of new Set(names)){
    const extra=name.length+(kept.length?1:0)
    if(length+extra>512)continue
    kept.push(name)
    length+=extra
    if(kept.length===32)break
  }
  // The daemon sorts identifiers in its prompt, but replay compares
  // the wire field. Canonicalize only after applying relevance limits.
  return kept.sort().join(' ')
}

// A missing letter can equal the first letter to its right (addre|s).
// Require evidence from the same bounded request before accepting what
// would otherwise look like a duplicate suffix. Never replace the suffix.
function supportedInsertion(prefix:string,suffix:string,symbols:string,text:string){
  if(text.length>64||!/^(?:[\w$]+|[)\]}]+)$/.test(text))return false
  const lines=prefix.split('\n')
  const key=lines.pop()!.trimStart()
  const end=suffix.split('\n',1)[0]
  if(key.length>=4){
    const matching=lines.map(line=>line.trimStart()).filter(line=>
      line.length>=key.length+end.length&&line.startsWith(key)&&line.endsWith(end))
    if(matching.length)return matching.every(line=>line===key+text+end)
  }
  if(!symbols)return false
  // Do not split a non-ASCII identifier into apparent ASCII names.
  const separator=/[^\w$\u0080-\uFFFF]/
  const left=key.split(separator).at(-1)!, right=end.split(separator,1)[0]
  const name=left+text+right
  if(left.length<4||!identifier(name))return false
  const candidates=symbols.split(' ').filter(symbol=>
    symbol.length>=left.length+right.length&&symbol.startsWith(left)&&symbol.endsWith(right))
  return candidates.length===1&&candidates[0]===name
}

function waitFor(signal:AbortSignal,ms:number,work?:Promise<unknown>){
  if(signal.aborted||ms<=0)return Promise.resolve()
  return new Promise<void>(resolve=>{
    const finish=()=>{
      clearTimeout(timer)
      signal.removeEventListener('abort',finish)
      resolve()
    }
    const timer=setTimeout(finish,Math.ceil(ms))
    signal.addEventListener('abort',finish,{once:true})
    work?.then(finish,finish)
  })
}

function eligible(doc:v.TextDocument){
  return v.window.state.focused&&v.workspace.isTrusted&&!doc.isClosed&&
    doc.uri.scheme==='file'&&!doc.uri.authority&&allowed(doc.fileName)&&v.workspace.getConfiguration('tsugu').get('enabled')===true
}

function singleCaret(editor:v.TextEditor,pos:v.Position){
  return editor.selections.length===1&&editor.selection.isEmpty&&editor.selection.active.isEqual(pos)
}

function sameCaret(editor:v.TextEditor,pos:v.Position,reported:readonly v.Selection[]){
  return reported?.length===1&&reported[0].isEmpty&&pos.isEqual(reported[0].active)&&singleCaret(editor,pos)
}

// Compare bounded UTF-16 context without retaining the document text.
function rightContext(text:string){
  return createHash('sha256').update(text.slice(0,1024),'utf16le').digest('hex')
}

async function dismissStaleOffer(){
  // Stable hosts expose no provider-specific dismissal. Never repair a
  // commit by mutating the document or replaying a failed command.
  try{await v.commands.executeCommand('editor.action.inlineSuggest.hide')}catch{}
}

// A duplicate automatic trigger replaces the reader, leaving the
// original transport deadline intact. Never store a completed reply.
class AutomaticReply {
  private reader?: (text:string)=>void
  constructor(readonly controller:AbortController,readonly started:number,readonly right:string,response:Promise<string>){
    const finish=(text:string)=>{
      this.reader?.(text)
      this.reader=undefined
    }
    response.then(finish,()=>finish(''))
  }
  get pending(){return !!this.reader}
  take(){
    this.reader?.('')
    return new Promise<string>(resolve=>{this.reader=resolve})
  }
}

interface Pending {
  listener?:v.Disposable
  queued?:{started:number,until:number}
  automatic?:{reply:AutomaticReply,offset:number,preview:boolean,timeout:number,valid:()=>boolean}
  editor:v.TextEditor
  atCaret:(reported:readonly v.Selection[])=>boolean
  controller:AbortController
  sources:WeakSet<v.TextDocument>
  changed:WeakSet<v.TextDocument>
}

// Never capture a previous caller's validity predicate in its successor.
function handoff(job:Pending|undefined,preview:boolean,timeout:number){
  if(!job)return
  const prior=job.automatic
  if(!prior?.reply.pending||prior.preview!==preview||prior.timeout!==timeout||!prior.valid())return
  return {reply:prior.reply,offset:prior.offset}
}

async function related(doc:v.TextDocument,pos:v.Position,cmd:string,cancelled:()=>boolean,job:Pending):Promise<string[]> {
  const folder=v.workspace.getWorkspaceFolder(doc.uri)
  if(!folder)return []
  const found=await v.commands.executeCommand<(v.Location|v.LocationLink)[]>(cmd,doc.uri,pos)
  // A provider can finish after its race deadline or after focus changes.
  // Discard its locations before reading any other document.
  if(cancelled()||v.workspace.getWorkspaceFolder(doc.uri)!==folder)return []
  const names=new Set<string>()
  for(const hit of found?.slice(0,4)??[]){
    const uri='targetUri' in hit?hit.targetUri:hit.uri
    const range='targetUri' in hit?(hit.targetSelectionRange??hit.targetRange):hit.range
    if(uri.scheme!=='file'||uri.authority||v.workspace.getWorkspaceFolder(uri)!==folder||!allowed(uri.fsPath))continue
    const open=v.workspace.textDocuments.find(d=>d.uri.toString()===uri.toString())
    // A location may refer to a previous version of the related document.
    if(!open||open.isClosed||!allowed(open.fileName)||job.changed.has(open))continue
    // URI scans and word-range lookup are synchronous. The shared timer
    // cannot interrupt them, so recheck before reading or tracking text.
    if(cancelled())break
    const word=open.getWordRangeAtPosition(range.start)
    if(cancelled())break
    if(word){
      const name=open.getText(word)
      if(cancelled())break
      if(identifier(name)){
        job.sources.add(open)
        names.add(name)
      }
    }
  }
  return Array.from(names)
}

export function activate(ctx:v.ExtensionContext) {
  // Keep only counts and outstanding IDs. An offered item may never be rendered.
  const offered=new Set<number>()
  // One millisecond bins, bounded independently of document count.
  const timings=new Uint32Array(12001)
  function percentile(fraction:number){
    if(total===0)return 'n/a'
    let left=Math.ceil(fraction*total)
    for(let i=0;i<timings.length-1;i++){
      left-=timings[i]
      if(left<=0)return i+' ms'
    }
    return '≥12000 ms'
  }
  let next=0, total=0, accepted=0, latency=0
  ctx.subscriptions.push(
    v.commands.registerCommand('tsugu.accepted',(id:number)=>{
      // A confirmed item cannot still own the ghost text. Its command
      // can arrive after a newer offer or after the counters were reset.
      if(lastOffer?.id===id)lastOffer=undefined
      if(offered.delete(id))accepted++
    }),
    v.commands.registerCommand('tsugu.resetStats',()=>{offered.clear();timings.fill(0);total=accepted=latency=0}),
    v.commands.registerCommand('tsugu.stats',()=>v.window.showInformationMessage(
      `Tsugu: ${accepted}/${total} returned suggestions accepted. Mean provider time ${Math.round(latency/Math.max(1,total))} ms, p50 ${percentile(.5)}, p95 ${percentile(.95)}, p99 ${percentile(.99)}.`))
  )
  // Reopening a file creates a new TextDocument and invalidates its model context.
  const scopes=new WeakMap<v.TextDocument,string>()
  let active:Pending|undefined
  const lastTrigger=new WeakMap<v.TextDocument,{started:number,edit?:{at:number,version:number}}>()
  // Never extend an editor item's lifetime merely to recognize a partial
  // insertion. A collected item falls back to the ordinary burst delay.
  // Two panes can share a document, version and caret. Only the pane
  // that requested the offer may use it until focus changes.
  let lastOffer:{
    editor:WeakRef<v.TextEditor>,pos:v.Position,version:number,offset:number,
    id:number,consumed:number,right:string,item:WeakRef<v.InlineCompletionItem>
  }|undefined
  const stop=()=>{
    lastOffer=undefined
    active?.controller.abort()
  }
  ctx.subscriptions.push({dispose:stop},v.window.onDidChangeActiveTextEditor(stop),
    v.window.onDidChangeWindowState(state=>{if(!state.focused)stop()}),
    v.workspace.onDidChangeWorkspaceFolders(stop),
    v.window.onDidChangeTextEditorSelection(e=>{
      // A delayed notification can describe the point already used for
      // this request. Check the event as well as the live editor so a
      // move followed by a return still invalidates the old completion.
      if(active&&e.textEditor===active.editor&&!active.atCaret(e.selections))stop()
      const offer=lastOffer
      if(offer&&e.textEditor===offer.editor.deref()&&!sameCaret(e.textEditor,offer.pos,e.selections)){
        lastOffer=undefined
      }
    }),
    v.workspace.onDidChangeConfiguration(e=>{if(e.affectsConfiguration('tsugu'))stop()}),
    v.workspace.onDidCloseTextDocument(doc=>{
      scopes.delete(doc)
      lastTrigger.delete(doc)
      if(lastOffer?.editor.deref()?.document===doc)lastOffer=undefined
      if(active?.sources.has(doc))stop()
    }),
    // A location from an earlier lookup cannot identify a newly opened
    // document, even when it reuses the same URI.
    v.workspace.onDidOpenTextDocument(doc=>{active?.changed.add(doc)}),
    v.workspace.onDidChangeTextDocument(e=>{
      // Saving can clear the dirty flag without changing the text.
      if(e.contentChanges.length===0)return
      const previous=lastTrigger.get(e.document)
      if(previous)previous.edit={at:performance.now(),version:e.document.version}
      const offer=lastOffer
      const owner=offer?.editor.deref()
      if(owner?.document===e.document)lastOffer=undefined
      if(offer&&owner?.document===e.document&&owner===v.window.activeTextEditor&&
         e.document.version===offer.version+1&&eligible(e.document)){
        const index=e.contentChanges.findIndex(change=>change.rangeOffset===offer.offset)
        const edit=e.contentChanges[index]
        const text=offer.item.deref()?.insertText
        const rightChanged=(pos:v.Position,offset:number)=>
          e.contentChanges.some(change=>change.rangeOffset>offer.offset&&change.rangeOffset<offer.offset+1024)&&
          rightContext(e.document.getText(new v.Range(pos,e.document.positionAt(offset+1024))))!==offer.right
        if(typeof text==='string'&&e.reason===undefined&&edit&&
           e.contentChanges.every((change,i)=>i===index||change.rangeOffset>offer.offset)&&
           edit.rangeLength===0&&edit.text.length>0&&
           offer.consumed+edit.text.length<text.length&&text.startsWith(edit.text,offer.consumed)&&
           validCaret(edit.text,text.slice(offer.consumed+edit.text.length))){
          // The host can continue showing the rest of the same item,
          // including while its replacement is still being computed.
          const offset=offer.offset+edit.text.length
          const pos=e.document.positionAt(offset)
          // Offsets in the event precede the batch. Read the new suffix
          // after the accepted prefix, even if the caret event is pending.
          if(e.contentChanges.length===1||singleCaret(owner,offer.pos)||singleCaret(owner,pos)){
            if(e.contentChanges.length>1&&rightChanged(pos,offset))void dismissStaleOffer()
            else{
              lastTrigger.delete(e.document)
              lastOffer={...offer,offset,pos,version:e.document.version,consumed:offer.consumed+edit.text.length}
            }
          }
        }else if(typeof text==='string'&&singleCaret(owner,offer.pos)&&
                 e.contentChanges.every(change=>change.rangeOffset>offer.offset)){
          // A format pass may replace unchanged text or edit a later
          // paragraph. Keep watching the same offer until context changes.
          if(rightChanged(offer.pos,offer.offset))void dismissStaleOffer()
          else lastOffer={...offer,version:e.document.version}
        }
      }
      if(!active)return
      if(active.sources.has(e.document)){
        active.controller.abort()
        active=undefined
      }
      else active.changed.add(e.document)
    }),
    v.languages.registerInlineCompletionItemProvider({scheme:'file'},{
      async provideInlineCompletionItems(doc,pos,info,token){
        const config=v.workspace.getConfiguration('tsugu')
        const editor=v.window.activeTextEditor
        if(!eligible(doc)||editor?.document!==doc||!singleCaret(editor,pos)||token.isCancellationRequested)return []
        // A queued call for an old document, caret or cancelled token must
        // not abort the current editor's follow-up after a partial acceptance.
        if(info.selectedCompletionInfo){stop();return []}
        const local=config.get<boolean>('symbols')
        const definitions=config.get<boolean>('definitions')
        const automatic=info.triggerKind===v.InlineCompletionTriggerKind.Automatic
        const preview=automatic&&config.get('fastPreview')===true
        const timeout=config.get<number>('timeoutMs',1100)
        // External providers can change even at the same revision and caret.
        const shareable=automatic&&!local&&!definitions
        const shared=shareable?handoff(active,preview,timeout):undefined
        // Reuse only the clock while a duplicate is still waiting to read
        // the document. Every caller performs its own eligibility checks.
        const queued=automatic&&active?.queued&&!active.controller.signal.aborted&&
          active.atCaret([editor.selection])?active.queued:undefined
        // Release the old token even when the next call arrives before
        // any promise continuation can run.
        if(active){
          active.listener?.dispose()
          active.listener=undefined
        }
        if(!shared){
          active?.controller.abort()
          if(lastOffer&&(lastOffer.editor.deref()!==editor||lastOffer.version!==doc.version||
             !singleCaret(editor,lastOffer.pos)))lastOffer=undefined
        }
        const generation=doc.version, eol=doc.eol, language=doc.languageId, uri=doc.uri.toString()
        const controller=shared?.reply.controller??new AbortController()
        const current=()=>editor===v.window.activeTextEditor&&editor.document===doc&&doc.version===generation
        const job:Pending={editor,controller,sources:new WeakSet([doc]),changed:new WeakSet(),
          atCaret:reported=>sameCaret(editor,pos,reported)&&current()}
        active=job
        const cancelled=()=>active!==job||token.isCancellationRequested||controller.signal.aborted||
          !eligible(doc)||doc.eol!==eol||doc.languageId!==language||doc.uri.toString()!==uri||
          !current()||!singleCaret(editor,pos)
        job.listener=token.onCancellationRequested(()=>{if(active===job)controller.abort()})
        try{
          // Only coalesce bursts. An explicit invocation or the first
          // request after a pause can enter the daemon immediately.
          const now=performance.now()
          const started=shared?.reply.started??queued?.started??now
          const previous=lastTrigger.get(doc)
          lastTrigger.set(doc,{started:now})
          const publish=(text:string,i:number,right:string)=>{
            if(cancelled()||!text)return []
            const id=++next
            total++
            // A handoff does not restart the user's wait.
            const elapsed=performance.now()-started
            timings[Math.min(timings.length-1,Math.ceil(elapsed))]++
            latency+=elapsed
            offered.add(id)
            if(offered.size>128)offered.delete(offered.values().next().value!)
            const item=new v.InlineCompletionItem(text,new v.Range(pos,pos),{
              title:'Count acceptance', command:'tsugu.accepted', arguments:[id]
            })
            lastOffer={id,editor:new WeakRef(editor),pos,version:generation,offset:i,right,consumed:0,item:new WeakRef(item)}
            return [item]
          }
          if(shared){
            job.automatic={...shared,preview,timeout,valid:()=>!cancelled()}
            return publish(await shared.reply.take(),shared.offset,shared.reply.right)
          }
          if(previous&&now-previous.started<150&&info.triggerKind!==v.InlineCompletionTriggerKind.Invoke){
            // The host can already have waited since the edit. Count that
            // time once, and only for the identical document revision.
            const at=previous.edit?.version===generation?previous.edit.at:now
            const until=queued?.until??at+55
            if(until>now){
              job.queued={started,until}
              await waitFor(controller.signal,until-now)
              job.queued=undefined
            }
          }
          if(cancelled())return []
          const i=doc.offsetAt(pos)
          const left=doc.positionAt(Math.max(0,i-4096)), right=doc.positionAt(i+1024)
          let before=doc.getText(new v.Range(left,pos)), after=doc.getText(new v.Range(pos,right))
          // Local lookaround identifies boundary-spanning graphemes. A
          // newline already gives a safe prefix anchor without extra reads.
          if(i>4096&&!before.slice(0,256).includes('\n')){
            before=doc.getText(new v.Range(doc.positionAt(Math.max(0,i-4096-32)),left))+before
          }
          if(after.length===1024)after+=doc.getText(new v.Range(right,doc.positionAt(i+1026)))
          const bounds=context(before,after,i)
          if(!bounds.prefix.trim()||!validCaret(before,after))return []
          // Clip against document offsets first. Use LF for model input
          // so accepting a line extends the cached prompt byte for byte.
          const crlf=eol===v.EndOfLine.CRLF
          if(crlf){
            bounds.prefix=bounds.prefix.replaceAll('\r\n','\n')
            bounds.suffix=bounds.suffix.replaceAll('\r\n','\n')
          }
          let scope=scopes.get(doc)
          if(!scope){
            scope='editor.'+randomUUID()
            scopes.set(doc,scope)
          }
          // Opt-in language providers share one deadline. A failed or slow
          // provider must not suppress the other provider or plain FIM.
          let symbols=''
          if(local||definitions){
            const deadline=performance.now()+25
            let collecting=true
            const expired=()=>!collecting||performance.now()>=deadline||cancelled()
            let names:string[]=[]
            const refs:string[][]=[[],[]]
            const collect=async()=>{
              if(!local||expired())return
              const hits=await v.commands.executeCommand<ProviderSymbol[]>('vscode.executeDocumentSymbolProvider',doc.uri)
              if(expired())return
              const candidates=nearby(hits,pos,expired)
              if(!expired())names=candidates
            }
            const resolveRelated=async(cmd:string,index:number)=>{
              if(!definitions||expired())return
              const hits=await related(doc,pos,cmd,expired,job)
              if(!expired())refs[index]=hits
            }
            const providers=['vscode.executeDefinitionProvider','vscode.executeTypeDefinitionProvider']
            const pending=Promise.allSettled([collect(),...providers.map(resolveRelated)])
            await waitFor(controller.signal,deadline-performance.now(),pending)
            collecting=false
            symbols=symbolContext([...refs.flat(),...names])
          }
          if(cancelled())return []
          // The daemon names prose "text". Keep the original editor language
          // for staleness checks even when two IDs share the wire value.
          const wireLanguage=language==='plaintext'?'text':language
          const response=request({op:preview?'preview':'complete',language:wireLanguage,scope,...bounds,symbols},
            controller.signal,timeout).then(reply=>{
              if(!reply)return ''
              const normalized=reply.replaceAll('\r\n','\n')
              if(bounds.suffix.startsWith(normalized)&&(wireLanguage==='text'||
                 !supportedInsertion(bounds.prefix,bounds.suffix,symbols,normalized)))return ''
              return crlf?normalized.replaceAll('\n','\r\n'):normalized
            })
          const digest=rightContext(after)
          if(!shareable)return publish(await response,i,digest)
          const reply=new AutomaticReply(controller,started,digest,response)
          job.automatic={reply,offset:i,preview,timeout,valid:()=>!cancelled()}
          return publish(await reply.take(),i,digest)
        }catch{return []}finally{
          job.listener?.dispose()
          if(active===job)active=undefined
        }
      }
    }))
  // Only extension tests can distinguish Tsugu acceptance from edits
  // produced by a competing provider. Export no text, IDs or timestamps.
  if(ctx.extensionMode!==undefined && ctx.extensionMode===v.ExtensionMode.Test){
    return Object.freeze({providerStats:()=>({
      returned:total, confirmed:accepted, provider_ms:Math.round(latency)
    })})
  }
}
