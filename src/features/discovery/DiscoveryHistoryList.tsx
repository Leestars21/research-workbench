import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { errorText, type Row } from "../../shared/api";
import { ContextList } from "../navigation";

export default function DiscoveryHistoryList({ workspaceId, call, onOpen }: {
  workspaceId: string; call(op: string, args: Row): Promise<any>; onOpen(id: string): void;
}) {
  const [items, setItems] = useState<Row[]>([]), [error, setError, errorOrigin] = useFeedbackState();
  const epoch = useRef(0);
  async function load() {
    const request = ++epoch.current;
    try {
      const result = await call("discovery.history", { summary: true });
      if (request === epoch.current) { setItems((result.items || []).filter((item: Row) => item.mode === "role")); setError(""); }
    } catch (failure) { if (request === epoch.current) setError(errorText(failure)); }
  }
  useEffect(() => { setItems([]); void load(); return () => { epoch.current++; }; }, [workspaceId]);
  return <div className="discovery-context-history">
    <div className="toolbar"><strong>角色调研历史</strong><button onClick={() => void load()}>刷新</button></div>
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    <ContextList items={items.map(item => ({ id: item.runId, title: item.roleName || item.query || "调研记录", description: item.startedAt ? new Date(item.startedAt).toLocaleString("zh-CN", { timeZone: "Asia/Shanghai", hour12: false }) : "", icon: "search" }))} onSelect={onOpen} searchLabel="搜索调研历史" emptyLabel="还没有角色调研结果" />
  </div>;
}
