import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { errorText, type Row } from "../../shared/api";
import { isLibraryAnswer } from "../../app/agent-answer-history";

export default function AgentAnswerHistory({ workspaceId, openRequest, disabled, call, onOpen }: {
  workspaceId: string; openRequest: number; disabled: boolean;
  call(op: string, args: Row): Promise<any>; onOpen(id: string): Promise<void>;
}) {
  const [items, setItems] = useState<Row[]>([]), [cursor, setCursor] = useState<string>();
  const [readFailures, setReadFailures] = useState(0);
  const [loading, setLoading] = useState(false), [error, setError, errorOrigin] = useFeedbackState();
  const details = useRef<HTMLDetailsElement>(null), epoch = useRef(0);
  const latestWorkspace = useRef(workspaceId); latestWorkspace.current = workspaceId;
  const loaded = useRef(false), pending = useRef(false);
  useEffect(() => { epoch.current++; pending.current = false; loaded.current = false; setLoading(false); setItems([]); setCursor(undefined); setReadFailures(0); setError(""); if (details.current) details.current.open = false; }, [workspaceId]);
  useEffect(() => { if (openRequest && details.current) details.current.open = true; }, [openRequest]);
  useEffect(() => () => { epoch.current++; }, []);
  async function load(more = false) {
    if (!workspaceId || pending.current) return;
    const ticket = ++epoch.current, owner = workspaceId;
    pending.current = true; setLoading(true); setError("");
    try {
      const result = await call("model.runs.list", { workspaceId: owner, module: "research", limit: 30, ...(more && cursor ? { cursor } : {}) });
      if (ticket !== epoch.current || owner !== latestWorkspace.current) return;
      if (!Array.isArray(result.items)) throw Error("问答历史未返回有效列表，请重试。");
      const answers = result.items.filter((item: Row) => isLibraryAnswer(item, owner));
      setItems(previous => [...new Map([...(more ? previous : []), ...answers].map(item => [item.id, item])).values()]);
      setReadFailures(previous => (more ? previous : 0) + (Array.isArray(result.readFailures) ? result.readFailures.length : 0));
      setCursor(result.nextCursor || undefined); loaded.current = true;
    } catch (failure) { if (ticket === epoch.current && owner === latestWorkspace.current) setError(errorText(failure)); }
    finally { if (ticket === epoch.current) { pending.current = false; setLoading(false); } }
  }
  return <details ref={details} className="agent-answer-history agent-composer-menu" onToggle={event => {
    if (event.currentTarget.open && !loaded.current) void load();
  }}>
    <summary>文献问答历史</summary>
    <div className="agent-tool-popover" aria-label="文献问答历史">
      {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
      {readFailures > 0 && <p role="status">已扫描的{readFailures}条任务历史读取或校验失败，原记录已保留；已核验任务仍可查看。</p>}
      {items.map(item => <button key={item.id} disabled={disabled || loading} onClick={() => void onOpen(item.id).then(() => {
        if (details.current) details.current.open = false;
      }).catch(failure => setError(errorText(failure)))}>
        <strong>{item.purpose || "文献库问答"}</strong>
        {item.preview && <span>{item.preview}</span>}
        <span>{item.state === "completed" ? "已完成" : item.state === "cancelled" ? "已取消" : "未完成"} · {item.startedAt ? new Date(item.startedAt).toLocaleString("zh-CN", { timeZone: "Asia/Shanghai", hour12: false }) : "时间未记录"}</span>
      </button>)}
      {!items.length && !loading && <p>{cursor ? "这批记录未包含文献问答，可继续载入。" : "还没有保存的文献问答任务。会话历史可从上方“历史”访问。"}</p>}
      {loading && <p role="status">正在读取历史…</p>}
      <div className="toolbar"><button disabled={loading || disabled} onClick={() => void load()}>刷新</button>{cursor && <button disabled={loading || disabled} onClick={() => void load(true)}>载入更早记录</button>}</div>
    </div>
  </details>;
}
