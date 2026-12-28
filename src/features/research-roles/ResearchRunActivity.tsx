import { getWorkspaceIdentity, type Row } from "../../shared/api";
import { useEffect, useState } from "react";
import type { ModelRunner } from "../../shared/contracts";
import type { CoreCall } from "../research/types";
import ModelRunActivity from "../agents/ModelRunActivity";
import { researchModelProofs } from "./role-run";

export function useResearchModelProofs(call: CoreCall | undefined, run: Row | undefined): Row[] {
  const owner = getWorkspaceIdentity();
  const ids = [run?.review, ...(Array.isArray(run?.reads) ? run.reads : [])].map(record => record?.activity?.modelRunId || "").join("\n");
  const key = JSON.stringify([owner, run?.runId, run?.candidateRevision || run?.updatedAt, ids]);
  const [saved, setSaved] = useState<{ key: string; items: Row[] }>();
  useEffect(() => {
    let active = true;
    if (call && run && owner && ids.trim()) void researchModelProofs(call, run, owner).then(items => { if (active && owner === getWorkspaceIdentity()) setSaved({ key, items }); });
    return () => { active = false; };
  }, [call, key, run, owner]);
  return saved?.key === key ? saved.items : [];
}

export default function ResearchRunActivity({ call, models, run, requestId, proofs: suppliedProofs }: { call?: CoreCall; models: ModelRunner; run: Row; requestId?: string; proofs?: Row[] }) {
  const records: { record: Row; title: string }[] = [];
  if (run.review?.activity) records.push({ record: run.review, title: "候选分析执行过程" });
  for (const read of Array.isArray(run.reads) ? run.reads : []) {
    if (read?.activity) records.push({ record: read, title: `全文阅读执行过程 · ${read.title || read.paperId}` });
  }
  const current = requestId ? undefined : records.at(-1);
  const history = requestId ? records : records.slice(0, -1);
  const ids = [...new Set(records.map(entry => entry.record.activity?.modelRunId).filter((id): id is string => typeof id === "string" && Boolean(id)))].join("\n");
  const readProofs = useResearchModelProofs(suppliedProofs ? undefined : call, run), proofs = suppliedProofs || readProofs;
  const savedActivity = (record: Row, title: string) => proofs.find(proof => proof.id === record.activity?.modelRunId)?.verified
    ? <ModelRunActivity models={models} saved={record.activity} text={record.text} title={title} />
    : <details><summary>{title} · 本地事件，模型回执未核实</summary><ModelRunActivity models={models} saved={record.activity} text={record.text} title={title} /></details>;
  return <section aria-label="调研 Agent 调用记录">
    {!requestId && run.review?.status === "skipped" && !records.length && <p role="status">本次未调用模型；仅检索与规则筛选。</p>}
    {!requestId && run.review?.status !== "skipped" && !records.length && <p role="status">未记录可核对的模型运行；检索次数不能证明模型阶段。</p>}
    {!requestId && records.length > 0 && !ids && <p role="status">未记录可核对的模型运行标识；已有本地事件仍保留。</p>}
    {ids && <details><summary>模型运行回执 · 已核对 {proofs.filter(p => p.verified).length} 条</summary>{proofs.map(p => <p key={p.id}>{p.id} · {p.verified ? p.state : "运行身份尚未核实"}</p>)}</details>}
    {requestId ? <ModelRunActivity models={models} requestId={requestId} title="本次 Agent 执行过程" /> : current && savedActivity(current.record, current.title)}
    {history.length > 0 && <details><summary>此前分析与全文阅读 · {history.length} 次</summary>
      {history.map(({ record, title }, index) => <div key={index}>{savedActivity(record, title)}</div>)}
    </details>}
  </section>;
}
