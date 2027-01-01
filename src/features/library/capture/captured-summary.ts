import type { Row } from '../../../shared/api.ts';
import type { ModelRunner, ModelRouteOption, ModelRequest } from '../../../shared/contracts.ts';
import { createSummaryBatch, type CoreCall } from '../../summaries/summary-batch.ts';

const options = { templateId:'builtin-quick', attachmentScope:'original' as const, regenerate:true, allowAbstractOnly:false };
const digest = (s:unknown) => typeof s==='string' && /^[a-f0-9]{64}$/.test(s);
const equal = (a:unknown,b:unknown) => JSON.stringify(a)===JSON.stringify(b);
function requireMatch(ok:unknown,message='文献、版本或处理计划已变化，请重新核对'): asserts ok {
  if(!ok) throw Error(message);
}
export function routeInfo(o:ModelRouteOption){
  const r=o.route;
  if(!o.ready || r.kind==='native') return;
  const model=r.kind==='provider'?r.model:o.defaultModel;
  if(!model?.trim() || (r.kind==='provider' ? !r.providerId : !r.agentKind||!r.adapter||!r.backendInstance))return;
  return {route:{...r},label:o.label,model,paid:r.kind==='provider'||o.needsCostConfirmation,cost:o.costNote};
}

type Dependencies = {call:CoreCall;models:ModelRunner;current:()=>boolean;canCancel?:()=>boolean};
// Local review holds no reusable approval. The one-shot closure owns the reviewed plan and route.
export async function reviewCapturedPdf(deps:Dependencies, input:Row, option:ModelRouteOption){
  const {models,call,current}=deps;
  const {workspaceId,paperId,attachmentKey,sha256}=input;
  const target={workspaceId,paperId,attachmentKey,sha256};
  const selected=routeInfo(option);
  requireMatch(selected && models.prepare && current() && workspaceId && paperId && attachmentKey && digest(sha256),'请选择可核对的模型和已提交附件');
  let cancelled=false,spent=false,approved=false,paid=false,calls=0,failed=false;
  let activeRun:Row|undefined,next:Row|undefined;
  let stopping:Promise<Row>|undefined,recording=false,stopError:unknown;
  // Core owns its run independently of the model transport. Never cancel a different workspace.
  function stopOwned(){
    if(stopping)return stopping;
    const runId=activeRun?.id;
    if(!runId||activeRun?.paperId!==paperId||!(deps.canCancel??current)())return;
    stopping=call('summaries.run.cancel',{runId}).then(value=>{
      requireMatch(value?.run?.id===runId&&value.run.paperId===paperId&&['cancelled','failed','done'].includes(value.run.status),
        '未确认当前总结任务已停止，请在总结页核对');
      return value;
    }).catch(error=>{stopError=error;throw error;});
    return stopping;
  }
  const live=()=>requireMatch(!cancelled && current(),'当前操作已取消或工作区已切换');
  const same=(row:Row)=>row?.paperId===paperId && row.attachmentKey===attachmentKey;
  const checkRoute=async()=>{
    live();const match=(await models.routes()).find(o=>equal(routeInfo(o),selected));live();
    requireMatch(match,'所选模型或连接已变化，请重新核对');return match;
  };
  const read=async()=>{
    live();const proof=await call('localLibrary.summary.proof',target);live();
    requireMatch(same(proof)&&proof.workspaceId===workspaceId&&proof.sha256===sha256&&digest(proof.textFingerprint)
      &&proof.revision&&proof.indexedAt&&Number.isSafeInteger(proof.version)&&proof.version>0&&proof.version===input.version);
    return structuredClone(proof);
  };
  const refreshed=await call('localLibrary.summary.refresh',{id:'summary-pending-'+attachmentKey});live();
  requireMatch(refreshed?.state==='awaiting_approval'&&refreshed.approvedForEgress===false,'当前 PDF 文字尚未就绪，请先复核文字层或完成 OCR');
  const proof=await read();
  const checkProof=async()=>requireMatch(equal(await read(),proof),'PDF 或文字索引已更新，请重新核对');
  const validatePlan=(item:Row)=>{
    const plan=item?.readingPlan;
    requireMatch(same(item)&&item.decision==='ready'&&item.attachment?.attachmentKey===attachmentKey
      &&item.expectedLevel==='fulltext-pdf-text'&&digest(plan?.fingerprint)&&Number.isSafeInteger(plan.calls)
      &&plan.calls>0&&plan.calls===plan.steps?.length&&Number.isSafeInteger(plan.characters)&&plan.characters>0,
      '无法确认本附件的文字来源或调用预算，请在总结页核对');
    return structuredClone(plan);
  };
  const batch=createSummaryBatch({busyRetries:0,call:async(op,args)=>{
    if(op==='summaries.run.cancel'){
      requireMatch(activeRun?.id&&args?.runId===activeRun.id);
      return stopOwned();
    }
    if(op==='summaries.run.record'){
      try{
        live();requireMatch(activeRun?.id&&args?.runId===activeRun.id&&args?.stepId===next?.stepId);
        if(args?.outcome?.status==='done')await checkProof();
        live();recording=true;
        const value=await call(op,args);
        requireMatch(value?.run?.id===activeRun.id&&value.run.paperId===paperId);
        activeRun=value.run;next=value.next;
        return value;
      }catch(error){
        await stopOwned();
        throw error;
      }finally{recording=false;}
    }
    live();
    if(op==='summaries.run.start'){
      requireMatch(approved&&same(args!)&&args?.expectedPlanFingerprint===plan.fingerprint);
      await checkProof();live();
    }
    const value=await call(op,args);
    if(op==='summaries.run.start'&&value.status!=='skipped'){
      activeRun=value.run;next=value.next;
      if(cancelled||!current()||!next){await stopOwned();live();requireMatch(next);}
    }
    return value;
  },models:{
    routes:async()=>[await checkRoute()],
    prepare:async req=>{
      live();requireMatch(approved&&(!selected.paid||paid)&&equal(req.route,selected.route));
      const fixed=await models.prepare!({...req,preparedWorkspaceId:workspaceId});live();
      requireMatch(equal(fixed.route,selected.route)&&fixed.model===selected.model&&fixed.preparedWorkspaceId===workspaceId&&fixed.generationPrepared===true,
        '准备后的模型、工作区或路线与批准不符');
      return fixed;
    },
    cancel:id=>models.cancel(id),
    run:async(req:ModelRequest)=>{
      live();const run=activeRun,step=next,expected=plan.steps[calls];
      try{
        requireMatch(!failed&&approved&&calls<plan.calls&&run&&step&&expected&&run.paperId===paperId&&run.id===step.runId
          &&run.id===req.origin?.objectId&&run.template?.id===options.templateId&&run.readingPlan?.fingerprint===plan.fingerprint
          &&same(run.source)&&run.source.level==='fulltext-pdf-text'&&run.source.attachmentSha256===sha256
          &&run.source.indexFingerprint===sha256&&run.source.indexedAt===proof.indexedAt
          &&step.index===calls&&step.total===plan.calls&&step.stepId===expected.id&&step.kind===expected.kind&&step.attempt===1
          &&req.prompt===step.prompt&&!!req.prompt?.trim()&&req.model===selected.model&&equal(req.route,selected.route)
          &&(!selected.paid||paid)&&(selected.route.kind!=='provider'||req.costConfirmed===true));
        if(step.kind==='merge') requireMatch(calls>0&&!req.context&&!step.context);
        else {
          const ctx=step.context;
          requireMatch(step.kind==='stage'&&equal(ctx,req.context)&&ctx?.sources?.length===1&&same(ctx.sources[0])
            &&ctx.sources[0].level==='fulltext-pdf-text'&&ctx.items?.length>0&&ctx.items.every((piece:Row)=>same(piece)&&piece.quote?.trim()));
        }
        await checkRoute();await checkProof();live();
        calls++;
        const result=await models.run({...req,preparedWorkspaceId:workspaceId});live();
        requireMatch(result.model===selected.model && result.route===selected.route.kind
          &&(selected.route.kind!=='provider'||result.providerId===selected.route.providerId),'返回模型身份不符，已停止后续步骤');
        return result;
      }catch(error){failed=true;throw error;}
    },
  }});
  batch.load([{paperId,attachmentKey}]);await batch.check(options);live();
  const state=batch.getState();const plan:Row=validatePlan(state.items[0]?.check||{});
  requireMatch(state.template?.id===options.templateId);
  await checkProof();await checkRoute();
  const expires=Date.now()+15*60*1000;
  return {
    preview:{...proof,template:state.template?.name,plan:plan.fingerprint,calls:plan.calls,characters:plan.characters,
      route:selected.label,model:selected.model,paid:selected.paid,cost:selected.cost,complete:plan.complete===true},
    cancel:async()=>{
      if(cancelled)return;
      cancelled=true;
      // A record already submitted to Core must finish first. The batch stops before any next step.
      await Promise.all([batch.cancel(),recording?undefined:stopOwned()?.catch(()=>{})]);
    },
    start:async(allowText:boolean,allowCost:boolean)=>{
      live();requireMatch(!spent&&Date.now()<expires&&allowText===true&&(!selected.paid||allowCost===true),'请重新核对本次文字外发和费用授权');
      spent=true;approved=true;paid=selected.paid&&allowCost;
      await checkRoute();await checkProof();
      const started=await batch.start({...options,route:selected.route,routeLabel:selected.label,generation:{model:selected.model},costConfirmed:paid});
      if(stopError)throw Error('未能确认总结任务已停止，请在总结页核对运行记录');
      const after=batch.getState();const row=after.items[0];live();
      requireMatch(started.started&&row?.summary?.id&&row.runId&&calls===plan.calls&&!failed,
        started.reason||after.stopReason||row?.message||'未生成完整结果，请在总结页查看任务');
      const saved=row.summary;
      if(row.status==='done'){
        try{await call('localLibrary.summary.proof',{...target,saved:{id:saved.id,runId:row.runId,plan:plan.fingerprint,proof}});}
        catch{return '总结已保存，待处理记录尚未核销。请先查看结果，避免重复调用。';}
      }
      return row.message;
    },
  };
}
