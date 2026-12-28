import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { openPath } from "@tauri-apps/plugin-opener";
import { errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { Button } from "../../shared/ui";
import type { CoreCall } from "../research/types";
import type { WorkbenchHost } from "../../shared/contracts";
import { SummaryMarkdown } from "../summaries/SummaryMarkdown";

export default function ResearchRunOutputs({ call, host, run }: { call: CoreCall; host?: WorkbenchHost; run: Row }) {
  const [output, setOutput] = useState<Row>(), [error, setError, errorOrigin] = useFeedbackState(), [busy, setBusy] = useState("");
  const request = useRef(0), identity = useRef("");
  identity.current = `${getWorkspaceIdentity()}:${run.runId}`;
  useEffect(() => { request.current++; setOutput(undefined); setError(""); setBusy(""); return () => { request.current++; }; }, [run.runId]);
  async function read(kind: string, open = false) {
    const ticket = ++request.current, owner = identity.current;
    setBusy(kind); setError("");
    try {
      const result = await call(open ? "research.roles.run.output.open" : "research.roles.run.output", { runId: run.runId, kind });
      if (ticket !== request.current || owner !== identity.current) return;
      if (open) {
        if (result.verified !== true || typeof result.path !== "string") throw Error("成果路径尚未通过运行归属与文件校验，请先查看保存详情。");
        await openPath(result.path);
      } else setOutput(result);
    } catch (failure) { if (ticket === request.current && owner === identity.current) setError(errorText(failure)); }
    finally { if (ticket === request.current && owner === identity.current) setBusy(""); }
  }
  const files: Row[] = Array.isArray(run.outputs) ? run.outputs : [];
  const markdown = files.filter(file => !String(file.kind).endsWith("-json") && file.kind !== "run-manifest" && file.kind !== "search-log");
  const structured = files.filter(file => !markdown.includes(file));
  return <section aria-label="已保存调研成果" className="research-run-outputs">
    <h3>已保存成果</h3>
    {run.state === "partial" && <p role="status">本次调研部分完成；保存了成果文件，仍有章节、推荐核验或来源覆盖缺口。</p>}
    {files.length > 0 && <Button small disabled={Boolean(busy)} onClick={() => void read("directory", true)}>打开成果目录</Button>}
    {run.outputsStale && <p role="status">库存或人工决定改变了候选范围；原成果保留，需重新核对。</p>}
    <div className="research-role-actions">{markdown.map(file => <Button small key={file.kind} disabled={Boolean(busy)} onClick={() => void read(file.kind)}>{file.title || file.name || file.kind}</Button>)}</div>
    {!files.length && <p className="empty-state">尚未保存成果文件；已有候选、阶段记录和失败原因继续保留。</p>}
    {structured.length > 0 && <details><summary>结构化数据与运行清单</summary><div className="research-role-actions">{structured.map(file => <Button small key={file.kind} disabled={Boolean(busy)} onClick={() => void read(file.kind)}>{file.title || file.name || file.kind}</Button>)}</div></details>}
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {output && <div className="research-role-report"><h4>{output.title || output.name || "成果内容"}</h4>
      <Button small disabled={Boolean(busy)} onClick={() => void read(output.kind, true)}>打开已核验文件</Button>
      {String(output.kind).endsWith("-json") || ["run-manifest", "search-log"].includes(output.kind) ? <details open><summary>原始结构化数据</summary><pre>{output.text || output.content || ""}</pre></details> : <SummaryMarkdown text={output.text || output.content || ""} onLink={href => host?.openLink(href)} />}
      <details><summary>成果目录与文件核验</summary><p>{output.path}</p><code>{output.sha256}</code></details>
    </div>}
  </section>;
}
