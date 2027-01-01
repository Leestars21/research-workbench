import {useEffect,useLayoutEffect,useRef,useState} from 'react';
import {open} from '@tauri-apps/plugin-dialog';
import {Dialog,Button} from '../../shared/ui';
import {callInWorkspace,getWorkspaceIdentity,errorText,type Row} from '../../shared/api';
import {preparePdfMaterial} from '../reader/pdf-material';
import {CaptureImportSession} from './capture/session.mjs';
import {CaptureSummary} from './capture/CaptureSummary';
import type {ModelRunner} from '../../shared/contracts';
import {inspectLocalPdf} from './capture/inspect-pdf';
type Props={workspaceId:string;selected?:Row;onClose:()=>void;onImported:(paper:Row)=>void;models:ModelRunner;onSummary:(paperId:string,attachmentKey?:string)=>void};
export default function CaptureImportDialog({workspaceId,selected,onClose,onImported,onSummary,models}:Props){
  const [capture,setCapture]=useState<Row>(),[title,setTitle]=useState(''),[confirmed,setConfirmed]=useState(false),[busy,setBusy]=useState(false),[error,setError]=useState('');
  const [paper,setPaper]=useState<Row|undefined>(selected?.source==='workbench-local-library'?selected:undefined),[pdf,setPdf]=useState<Row>(),[pdfConfirmed,setPdfConfirmed]=useState(false),[summary,setSummary]=useState(false),[notice,setNotice]=useState('');
  const [sources,setSources]=useState<{paperId:string;urls:string[]}>();
  const [url,setUrl]=useState(''),[license,setLicense]=useState(''),[legal,setLegal]=useState(false);
  function resetSources(){setSources(undefined);setUrl('');setLicense('');setLegal(false);}
  const [receipt,setReceipt]=useState<Row>();
  const mounted=useRef(true),requesting=useRef(false);
  const [session]=useState(()=>new CaptureImportSession({workspaceId,getWorkspace:getWorkspaceIdentity,call:(op,args)=>callInWorkspace(workspaceId,op,args),inspectPdf:inspectLocalPdf,prepareMaterial:(owner,id,key)=>preparePdfMaterial((op,args)=>callInWorkspace(owner,op,args),owner,id,key)}));
  useEffect(()=>{mounted.current=true;const changed=()=>{session.dispose();if(mounted.current){setError('工作区已切换，请关闭并重新打开采集入口');setCapture(undefined);setPdf(undefined);resetSources();setReceipt(undefined);}};window.addEventListener('rwb-feedback-workspace-changed',changed);return()=>{mounted.current=false;window.removeEventListener('rwb-feedback-workspace-changed',changed);session.dispose();};},[session]);
  const content=useRef<HTMLDivElement>(null),trigger=useRef<HTMLButtonElement|null>(null);
  useLayoutEffect(()=>{
    if(busy)return;
    const button=trigger.current;
    trigger.current=null;
    if(button?.isConnected&&getWorkspaceIdentity()===workspaceId&&document.activeElement===button.closest('[role="dialog"]')){
      button.focus({preventScroll:true});
    }
  },[busy,workspaceId]);
  async function run(work:()=>Promise<void>){
    if(requesting.current)return;
    requesting.current=true;
    // Keep keyboard events in this dialog when busy disables or removes the action.
    const button=document.activeElement;
    if(button instanceof HTMLButtonElement&&content.current?.contains(button)){
      trigger.current=button;
      button.closest<HTMLElement>('[role="dialog"]')?.focus({preventScroll:true});
    }
    setBusy(true);setError('');
    try{await work();}catch(e){if(mounted.current)setError(errorText(e));}
    finally{requesting.current=false;if(mounted.current)setBusy(false);}
  }
  const current=()=>mounted.current&&getWorkspaceIdentity()===workspaceId;
  async function chooseCapture(){const path=await open({multiple:false,filters:[{name:'Workbench网页采集',extensions:['json']}]});if(typeof path!=='string'||!current())return;setPdf(undefined);setPdfConfirmed(false);setSummary(false);setCapture(undefined);setConfirmed(false);setNotice('');const result=await session.selectCapture(path);if(!current())return;setCapture(result.capture);setTitle('');setConfirmed(false);setNotice('采集文件已核验；缺失和冲突保持可见。');}
  async function importCapture(){const value=await session.confirmCapture(title,confirmed);if(!current())return;setReceipt(undefined);setPaper(value.paper);setCapture(undefined);setConfirmed(false);onImported(value.paper);setNotice('题录已提交到当前工作区。可以为该文献选择 PDF 来源。');}
  async function choosePdf(){if(!paper?.id)return;const path=await open({multiple:false,filters:[{name:'本地PDF',extensions:['pdf']}]});if(typeof path!=='string'||!current())return;setPdf(undefined);setPdfConfirmed(false);setSummary(false);setNotice('');const value=await session.selectPdf(paper.id,path);if(!current())return;setPdf(value);setPdfConfirmed(false);setNotice('PDF副本已限额暂存并通过本地解析预览，原文件未移动。');}
  async function showSources(){
    if(!current()||!paper?.id)return;
    const choices=await session.listSources(paper.id);
    if(current()){setSources(choices);setNotice('请选择一个来源，并核对访问许可。');}
  }
  async function getHttpsPdf(){
    if(!current()||!paper?.id||sources?.paperId!==paper.id)return;
    setNotice('正在获取并检查 PDF…');
    try{
      const staged=await session.selectHttps(paper.id,url,license,legal,true);
      if(current()){setPdf(staged);setPdfConfirmed(false);setSummary(false);setNotice('已暂存并解析，请核对来源和文献后确认。');}
    }catch(error){if(current())setNotice('未导入，请重新查看来源或选择本地文件。');throw error;}
    finally{if(current()){resetSources();await session.cancelSources();}}
  }
  async function importPdf(){if(!paper?.id||pdf?.paperId!==paper.id)throw Error('题录已变化，请重新选择PDF');const value=await session.confirmPdf(pdfConfirmed,summary,paper.id);if(!current())return;setReceipt(value.receipt);setPdf(undefined);setPdfConfirmed(false);setSummary(false);setNotice('附件已提交，版本'+value.receipt.version+'。文字准备：'+value.material?.status+(summary?'；可在下方核对模型后生成总结。':'')+(value.receipt.cleanupPending?' 暂存副本待清理，请勿重复提交。':''));}
  const titleChoices=capture?.result?.conflicts?.find((c:Row)=>c.field==='title')?.candidates||[];
  return <Dialog title="导入网页采集与 PDF" onClose={()=>{if(!requesting.current)void run(async()=>{await session.close();onClose();});}}>
    <div ref={content} style={{maxHeight:'70vh',overflow:'auto',overflowWrap:'anywhere'}}>
      <p>选择用户保存的 .rwb-capture.json，预览后导入题录；PDF 可从本地或题录的网页来源选择。获取文件和发送正文分别确认。</p>
      <Button disabled={busy||!!sources} onClick={()=>void run(chooseCapture)}>选择网页采集文件</Button>
      {error&&<p role="alert">{error}</p>}<p role="status" aria-live="polite">{notice}</p>
      {capture&&<section><h3>题录预览</h3><p>{capture.result.csl.title||'标题存在未解决冲突'}</p>
        {titleChoices.length>0&&<label>选择标题<select value={title} onChange={e=>{setTitle(e.target.value);setConfirmed(false);}}><option value="">请选择，默认不选</option>{titleChoices.map((c:Row,i:number)=><option key={i} value={String(c.value)}>{String(c.value)}</option>)}</select></label>}
        <details open={capture.result.conflicts.length>0}><summary>冲突与缺失</summary><pre style={{whiteSpace:'pre-wrap'}}>{JSON.stringify({conflicts:capture.result.conflicts,missing:capture.result.missing,issues:capture.result.issues},null,2)}</pre></details>
        <details><summary>完整采集内容</summary><pre style={{whiteSpace:'pre-wrap'}}>{JSON.stringify(capture,null,2)}</pre></details>
        <label><input type="checkbox" checked={confirmed} onChange={e=>setConfirmed(e.target.checked)}/>我已核对题录和冲突，确认导入</label>
        <Button disabled={busy||!confirmed||(!capture.result.csl.title&&!title)} onClick={()=>void run(importCapture)}>确认导入题录</Button>
      </section>}
      <section><h3>添加 PDF</h3><p>{paper?'绑定文献：'+paper.title:'请先导入题录，或从文献库选中一个本地题录。'}</p>
        {!pdf&&!sources&&<>
          <Button disabled={busy||!paper?.id||!!capture} onClick={()=>void run(choosePdf)}>选择本地 PDF</Button>
          <Button disabled={busy||!paper?.id||!!capture} onClick={()=>void run(showSources)}>查看网页 PDF 来源</Button>
        </>}
        {sources&&<fieldset disabled={busy} style={{minWidth:0}}>
          <legend>选择一个网页来源</legend>
          {sources.urls.map(link=><p key={link}><label><input type="radio" name="pdf-source" checked={url===link}
            onChange={()=>{setUrl(link);setLicense('');setLegal(false);}}/>{link}</label></p>)}
          <p>仅向所选主机请求 PDF，不发送登录凭据。最多 3 次同源跳转，限 30 秒、50 MiB。</p>
          <label>访问许可 <select disabled={!url} value={license} onChange={e=>{setLicense(e.target.value);setLegal(false);}}>
            <option value="">请选择</option><option value="open-access">开放获取</option><option value="authorized-copy">已获保存副本的许可</option>
          </select></label>
          <p><label><input type="checkbox" disabled={!license} checked={legal} onChange={e=>setLegal(e.target.checked)}/>我确认有权下载并保存所选 PDF</label></p>
          <Button disabled={busy||!legal||!url||!license||paper?.id!==sources.paperId} onClick={()=>void run(getHttpsPdf)}>批准本次获取并预览</Button>
          <Button disabled={busy} onClick={()=>void run(async()=>{await session.cancelSources();resetSources();setNotice('已取消来源选择。');})}>取消选择</Button>
        </fieldset>}
        {pdf&&<>{pdf.sourceUrl&&<p>最终来源 {pdf.sourceUrl}</p>}<p>{pdf.originalName} · {pdf.bytes}字节 · {pdf.pageCount}页</p><p>SHA256：{pdf.sha256}</p>
          <label><input type="checkbox" checked={pdfConfirmed} onChange={e=>setPdfConfirmed(e.target.checked)}/>确认将该内容版本绑定到上方文献</label>
          <label><input type="checkbox" checked={summary} onChange={e=>setSummary(e.target.checked)}/>记录导入后总结意向（仍需另行批准外发）</label>
          <Button disabled={busy||!pdfConfirmed||pdf.paperId!==paper?.id} onClick={()=>void run(importPdf)}>确认导入PDF副本</Button>
          <Button disabled={busy} onClick={()=>void run(async()=>{await session.discardPdf();setPdf(undefined);setPdfConfirmed(false);setSummary(false);setNotice('已取消PDF预览。');})}>取消PDF预览</Button></>}
      </section>
      {paper&&!capture&&!pdf&&!sources&&<CaptureSummary key={paper.id+':'+(receipt?.attachmentKey||'')} models={models} busy={busy}
        workspaceId={workspaceId} paperId={paper.id} receipt={receipt} run={run}
        open={key=>void run(async()=>{await session.close();if(current()){onClose();onSummary(paper.id,key);}})} />}
    </div>
  </Dialog>;
}
