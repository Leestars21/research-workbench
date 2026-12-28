import { AgentStreamActivity, type AgentStreamActivityProps } from "./AgentStreamActivity";
import { sanitizeAgentStreamActivity, type AgentStreamActivityState } from "./agent-stream-activity.ts";

export type AgentExecutionPanelProps = AgentStreamActivityProps & { title?: string; activities?: AgentStreamActivityState[] };

/** Business views use the same observations and disclosure levels as ordinary chat. */
export default function AgentExecutionPanel({ title, activities, ...props }: AgentExecutionPanelProps) {
  const history = (Array.isArray(activities) ? activities : []).map(sanitizeAgentStreamActivity)
    .filter((entry): entry is AgentStreamActivityState => Boolean(entry));
  const current = sanitizeAgentStreamActivity(props.activity) || history.at(-1);
  const past = history.filter(entry => current?.operationId ? entry.operationId !== current.operationId : entry.startedAt !== current?.startedAt);
  return <div className="agent-execution-panel" aria-label={title || "Agent 执行过程"}>
    {title && <h4>{title}</h4>}
    <AgentStreamActivity {...props} activity={current} />
    {past.length > 0 && <details className="agent-stream-history agent-execution-past">
      <summary>此前调用 · {past.length} 轮</summary>
      {past.map((entry, index) => <AgentStreamActivity key={entry.operationId || `${entry.startedAt}:${index}`}
        status={entry.status} activity={entry}
        agentName={props.agentName} now={props.now} />)}
    </details>}
  </div>;
}
