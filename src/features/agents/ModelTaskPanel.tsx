import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useRef, useState } from "react";
import { errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { WorkbenchHost, ModelRunOrigin } from "../../shared/contracts";
import AgentObjectReview from "./AgentObjectReview";
import { createObjectAgentTask } from "./agent-object-model";
import "./model-task.css";

type Props = {
  host: WorkbenchHost;
  origin: ModelRunOrigin;
  object: Row;
  kind: "note" | "project";
  disabled?: boolean;
  onSaved: (record: Row) => void | Promise<void>;
};
export default function ModelTaskPanel({ host, origin, object, kind, disabled = false, onSaved }: Props) {
  const [opening, setOpening] = useState(false), [error, setError, errorOrigin] = useFeedbackState();
  const openingRef = useRef(false);
  async function open(intent: "discuss" | "update") {
    if (openingRef.current || disabled) return;
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId) { setError("尚未确认当前工作区，暂不能打开 Agent 任务。"); return; }
    openingRef.current = true; setOpening(true); setError("");
    try { await host.openAgentTask(createObjectAgentTask({ workspaceId, origin, object, kind, intent })); }
    catch (problem) { setError(errorText(problem)); }
    finally { openingRef.current = false; setOpening(false); }
  }
  return <section className="module-model-task" aria-label={kind === "note" ? "笔记 Agent 任务" : "项目 Agent 任务"}>
    <div className="toolbar"><button disabled={opening || disabled} onClick={() => void open("discuss")}>与 Agent 讨论</button><button disabled={opening || disabled} onClick={() => void open("update")}>使用 Agent 修改</button></div>
    {disabled && <p role="status">请先处理当前手工修改，再打开 Agent 任务。</p>}
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    <AgentObjectReview host={host} origin={origin} kind={kind} object={object} disabled={disabled} onSaved={onSaved} />
  </section>;
}
