import { useEffect, useRef, useState } from "react";
import type { Row } from "../../shared/api";
import type { ModelRunner } from "../../shared/contracts";
import { continuationNativeIdentity, continuationSummaryRequest } from "../../app/reading-continuation";
import { agentResumeArgs, sameAgentBackend } from "../../app/agent-identity";

type Props = { session: Row; call(op: string, args?: Row): Promise<Row>; models: ModelRunner; generation?: Row; cwd?: string;
  disabled: boolean; onSaved(result: Row): Promise<void>; onActivate(result: Row): Promise<void> };

export default function ReadingContinuationPanel({ session, call, models, generation, cwd, disabled, onSaved, onActivate }: Props) {
  const [text, setText] = useState(String(session.continuation?.text || ""));
  const [busy, setBusy] = useState(false), [error, setError] = useState(""), [status, setStatus] = useState("");
  const [input, setInput] = useState<Row>(), [generated, setGenerated] = useState<Row>(), [native, setNative] = useState<Row>();
  const pending = useRef<Row | undefined>(undefined), request = useRef(""), mounted = useRef(true);
  const nativePending = useRef<Row | undefined>(undefined);
  const nativeIdentity = useRef<Row | undefined>(undefined);
  const editingBaseline = useRef({ revision: session.revision, summaryVersion: session.continuation?.version || 0 });
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  async function action(work: () => Promise<void>) {
    if (busy || disabled) return;
    setBusy(true); setError(""); setStatus("");
    try { await work(); } catch (problem) { if (mounted.current) setError(problem instanceof Error ? problem.message : String(problem)); }
    finally { if (mounted.current) setBusy(false); }
  }
  async function prepare() {
    const prepared = await call("reading.continuation.prepare", { sessionId: session.id });
    if (prepared.expectedRevision !== editingBaseline.current.revision || prepared.expectedSummaryVersion !== editingBaseline.current.summaryVersion)
      throw Error("会话或摘要已被其他操作更新。当前草稿保留；请明确读取当前版本并核对后再保存。");
    setInput(prepared); return prepared;
  }
  async function generate() {
    const prepared = await prepare();
    const requestId = crypto.randomUUID(); request.current = requestId;
    let result;
    try { result = await models.run(continuationSummaryRequest(prepared, requestId, generation, cwd)); }
    finally { request.current = ""; }
    if (!mounted.current) return;
    if (result.truncated) throw Error("摘要达到输出上限，原讨论保留。请缩小摘要范围后明确重试。");
    setText(result.text); setGenerated({ runId: result.runId || requestId, inputFingerprint: prepared.inputFingerprint }); pending.current = undefined;
    setStatus("摘要生成完成，尚未保存；该额外模型运行可从执行详情回查。请核对用户决策、未完成事项和消息定位。");
  }
  async function save() {
    if (!pending.current) {
      const prepared = await prepare();
      if (generated && generated.inputFingerprint !== prepared.inputFingerprint) throw Error("摘要生成后原消息或来源已变化，请重新核对；旧摘要和原讨论保留。");
      pending.current = { sessionId: session.id, operationId: crypto.randomUUID(), expectedRevision: prepared.expectedRevision,
        expectedSummaryVersion: prepared.expectedSummaryVersion, inputFingerprint: prepared.inputFingerprint, text,
        kind: generated ? "model" : "manual", ...(generated ? { generationRunId: generated.runId } : {}) };
    }
    const result = await call("reading.continuation.save", pending.current);
    await onSaved(result); pending.current = undefined; editingBaseline.current={revision:result.session.revision,summaryVersion:result.summary.version};
    setStatus("续接摘要已保存，原始消息和来源记录仍可回查。");
  }
  async function refreshBasis() {
    const prepared=await call("reading.continuation.prepare",{sessionId:session.id});
    editingBaseline.current={revision:prepared.expectedRevision,summaryVersion:prepared.expectedSummaryVersion};setInput(prepared);
    pending.current=undefined;setGenerated(undefined);setStatus("已明确读取当前消息和摘要版本，保留当前草稿为人工修订。请核对新版本的决策、未完成事项和来源后保存。");
  }
  async function activate() {
    const result = await call("reading.continuation.activate", { sessionId: session.id, operationId: crypto.randomUUID(),
      expectedRevision: session.revision, summaryVersion: session.continuation.version, confirmed: true });
    await onActivate(result); setStatus("已准备新线程续接。下一次明确发送将创建新attempt和原生线程；旧线程身份与原讨论保留。");
  }
  async function inspectNative() {
    const info = await call("agent.compaction.info");
    try {
      if (info.supported) continuationNativeIdentity(session, await call("agent.state"));
      setNative({ ...info, sessionReady: info.supported === true });
    } catch (problem) { setNative({ ...info, sessionReady: false, sessionReason: problem instanceof Error ? problem.message : String(problem) }); }
  }
  async function saveNative(receipt?: Row) {
    if (receipt) nativePending.current={sessionId:session.id,receipt,conversation:nativeIdentity.current};
    if (!nativePending.current) return;
    const result=await call("reading.continuation.native.save",nativePending.current);await onSaved(result);nativePending.current=undefined;
  }
  async function compactNative() {
    const state = await call("agent.state");
    const identity = continuationNativeIdentity(session, state); nativeIdentity.current = identity;
    const operationId = crypto.randomUUID();
    const started = await call("agent.compact", { ...agentResumeArgs(identity, identity.threadId), operationId, confirmed: true });
    setNative({ ...native, status: started });
    await saveNative(started);
    const deadline = Date.now() + 90_000;
    while (mounted.current && Date.now() < deadline) {
      const info = await call("agent.compaction.info"); setNative({ ...info, sessionReady: true });
      if (info.status?.operationId !== operationId) throw Error("原生压缩操作身份已变化，请回查实际线程状态。");
      if (info.status?.status === "completed") { await saveNative(info.status); setStatus("原生压缩已由contextCompaction完成事件确认；实际用量按提供方报告显示。原本地消息保留。"); return; }
      if (info.status?.status === "failed") { await saveNative(info.status); throw Error(info.status.error || "原生压缩失败，原本地消息保留。"); }
      if (info.status?.status === "cancelled") { await saveNative(info.status); setStatus("原生压缩已请求取消，原消息和摘要保留。"); return; }
      await new Promise(resolve => setTimeout(resolve, 500));
    }
    setStatus("原生压缩请求已受理，但未取得完成确认。请查看当前线程状态；当前问题不会继续发送。");
  }
  async function cancelNative() {
    const state = await call("agent.state"), identity = nativeIdentity.current;
    if (!identity || native?.status?.threadId !== identity.threadId || state.threadId !== identity.threadId || !sameAgentBackend(identity, state))
      throw Error("原生压缩线程已变化，未取消其他线程。请回查该讨论的实际压缩状态。");
    await call("agent.cancel", { ...agentResumeArgs(identity, identity.threadId), turnId: state.turnId });
  }
  return <section className="reading-continuation" aria-label="长对话续接">
    <p>摘要保存重要结论、用户决策、未完成事项、覆盖缺口和来源定位。具体公式、数值、代码和引用需回查原消息或重新读取原文。</p>
    <textarea aria-label="续接摘要" rows={8} value={text} disabled={busy || disabled} onChange={event => { setText(event.target.value); setGenerated(undefined); pending.current = undefined; }} />
    <div className="toolbar">
      <button disabled={busy || disabled} onClick={() => void action(generate)}>生成摘要（新增模型请求）</button>
      <button disabled={busy || disabled || !text.trim()} onClick={() => void action(save)}>{pending.current ? "只重试摘要保存" : "保存摘要"}</button>
      <button disabled={busy || disabled} onClick={() => void action(refreshBasis)}>读取当前版本并保留草稿</button>
      <button disabled={busy || disabled || !session.continuation?.id || text !== session.continuation.text} onClick={() => void action(activate)}>使用已保存摘要新线程续接</button>
      {busy && request.current && <button onClick={() => void models.cancel(request.current)}>停止摘要生成</button>}
    </div>
    {input && <p>摘要依据包含{input.coverage.included}条消息，省略{input.coverage.omitted}条；正文{input.coverage.characters} Unicode字符。完整消息仍保存在本地。</p>}
    {session.continuation && <p>已保存摘要版本{session.continuation.version} · {session.continuation.kind === "model" ? "独立模型生成" : "人工修订"} · 原消息{session.continuation.messageRefs?.length || 0}条定位。</p>}
    {session.continuationActive && <p>续接状态：{session.continuationActive.status === "confirmed" ? "新线程已确认" : "新线程待首次发送"}；旧线程：{session.continuationActive.previousThreadId || "未报告"}；新线程：{session.continuationActive.newThreadId || "尚未创建"}。</p>}
    <details><summary onClick={() => { if (!native) void action(inspectNative); }}>原生压缩能力</summary>
      <p>{native?.supported ? `已核验接口：${native.commandVersion} / ${native.adapter}。空请求回执只表示受理，须取得contextCompaction完成事件。` : native?.reason || "展开后读取当前适配器能力。"}</p>
      {native?.sessionReason && <p>{native.sessionReason}</p>}
      <button disabled={busy || disabled || native?.supported !== true || native.sessionReady !== true} onClick={() => void action(compactNative)}>原生压缩（新增模型请求）</button>
      {native?.status?.status === "requested" && <button onClick={() => void cancelNative().catch(problem => setError(String(problem)))}>停止原生压缩</button>}
      {native?.status && <pre>{JSON.stringify(native.status, null, 2)}</pre>}
      {nativePending.current && <button disabled={busy} onClick={() => void action(() => saveNative())}>只重试压缩回执保存</button>}
      {session.nativeCompactions?.length > 0 && <pre>{JSON.stringify(session.nativeCompactions, null, 2)}</pre>}
    </details>
    {status && <p role="status">{status}</p>}{error && <p role="alert">{error}</p>}
  </section>;
}
