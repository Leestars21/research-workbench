import {useEffect,useRef,useState} from 'react';
import {callInWorkspace,errorText,getWorkspaceIdentity,type Row} from '../../../shared/api';
import type {ModelRouteOption,ModelRunner} from '../../../shared/contracts';
import {Button} from '../../../shared/ui';
import {reviewCapturedPdf,routeInfo} from './captured-summary';

type Review=Awaited<ReturnType<typeof reviewCapturedPdf>>;
type Props={models:ModelRunner;workspaceId:string;paperId:string;receipt?:Row;busy:boolean;
  run:(work:()=>Promise<void>)=>Promise<void>;open:(key:string)=>void};
export function CaptureSummary({models,workspaceId,paperId,receipt,busy,run,open}:Props){
  const [rows,setRows]=useState<Row[]>(receipt?[receipt]:[]);
  const [key,setKey]=useState<string>(receipt?.attachmentKey||'');
  const [routes,setRoutes]=useState<ModelRouteOption[]>([]),[choice,setChoice]=useState('');
  const [review,setReview]=useState<Review>(),[allow,setAllow]=useState(false),[cost,setCost]=useState(false);
  const [message,setMessage]=useState(''),[running,setRunning]=useState(false);
  const owner=useRef(true),active=useRef<Review|undefined>(undefined);
  const current=()=>owner.current&&workspaceId===getWorkspaceIdentity();
  const call=(op:string,args?:Row)=>callInWorkspace(workspaceId,op,args);
  useEffect(()=>{
    owner.current=true;
    const stop=()=>{owner.current=false;void active.current?.cancel();};
    window.addEventListener('rwb-feedback-workspace-changed',stop);
    return()=>{stop();window.removeEventListener('rwb-feedback-workspace-changed',stop);};
  },[]);
  function reset(){setReview(undefined);setAllow(false);setCost(false);setMessage('');}
  async function load(){
    reset();setChoice('');setRoutes([]);
    const list=await call('localLibrary.summary.pending',{paperId});
    if(!current())return;
    const items:Row[]=list.items.filter((r:Row)=>r.paperId===paperId);
    setRows(items);setKey(receipt&&items.some(r=>r.attachmentKey===receipt.attachmentKey)?receipt.attachmentKey:'');
    if(!items.length){setMessage('此文献没有待处理的 PDF 总结。');return;}
    const choices=(await models.routes()).filter(o=>routeInfo(o));
    if(!current())return;
    setRoutes(choices);
    if(!choices.length)setMessage('没有可核对具体模型的可用连接，请先检查模型设置。');
  }
  const selected=rows.find(r=>r.attachmentKey===key);
  async function prepare(){
    reset();if(!current()||!selected||!choice)return;
    const next=await reviewCapturedPdf({call,models,current,canCancel:()=>getWorkspaceIdentity()===workspaceId},
      {...selected,workspaceId},routes[Number(choice)]);
    if(current())setReview(next);
  }
  async function start(){
    if(!current()||!review||active.current)return;
    active.current=review;setRunning(true);reset();
    try{
      const result=await review.start(allow,cost);
      if(current()){setMessage(result);setChoice('');setRoutes([]);}
    }catch(error){if(current())setMessage(errorText(error));}
    finally{active.current=undefined;if(current())setRunning(false);}
  }
  const detail=review?.preview;
  return <section aria-label="受管 PDF 总结">
    <h3>AI 总结</h3>
    <Button disabled={busy} onClick={()=>void run(load)}>核对待总结的 PDF 和模型</Button>
    {routes.length>0&&<fieldset disabled={busy} style={{minWidth:0}}>
      <legend>仅使用所选附件的当前文字层</legend>
      <label>PDF 版本 <select style={{maxWidth:'100%'}} value={key} onChange={e=>{reset();setKey(e.target.value);}}>
        <option value="">请选择附件</option>
        {rows.map(r=><option key={r.attachmentKey} value={r.attachmentKey}>版本 {r.version} · {r.sha256.slice(0,16)}</option>)}
      </select></label>
      <p><label>模型 <select value={choice} style={{maxWidth:'100%'}} onChange={e=>{reset();setChoice(e.target.value);}}>
        <option value="">请选择连接与模型</option>
        {routes.map((r,i)=><option key={i} value={String(i)}>{r.label} · {routeInfo(r)?.model}</option>)}
      </select></label></p>
      <Button disabled={!selected||!choice||busy} onClick={()=>void run(prepare)}>预览本次总结范围</Button>
      {detail&&<>
        <p>版本 {detail.version} · {detail.template} · {detail.route} / {detail.model}</p>
        <p>正文计划 {detail.characters} 字符，{detail.complete?'覆盖已选范围':'仅覆盖部分内容'}，最多 {detail.calls} 次模型调用。生成结果保存为新版本。</p>
        <details><summary>核对 PDF 和文字指纹</summary><p>PDF {detail.sha256}</p><p>{detail.revision} · {detail.textFingerprint}</p><p>计划 {detail.plan}</p></details>
        <p><label><input type="checkbox" checked={allow} onChange={e=>setAllow(e.target.checked)}/>同意本次向上述模型发送题录、选定正文和必要的阶段结果</label></p>
        <p>{detail.cost}</p>
        {detail.paid&&<p><label><input type="checkbox" checked={cost} onChange={e=>setCost(e.target.checked)}/>确认本次调用可能产生的 API 费用</label></p>}
        <Button disabled={busy||!allow||(detail.paid&&!cost)} onClick={()=>void run(start)}>批准并生成本次总结</Button>
      </>}
    </fieldset>}
    {running&&<Button onClick={()=>void active.current?.cancel()}>停止本次总结</Button>}
    {message&&<p role="status">{message}</p>}
    <Button disabled={busy} onClick={()=>open(key)}>在总结页查看记录</Button>
  </section>;
}
