import { useEffect, useState } from "react";
import type { Row } from "../../shared/api";
import type { ModelRunner } from "../../shared/contracts";
import AgentExecutionPanel from "./AgentExecutionPanel";
import { sanitizeAgentStreamActivity } from "./agent-stream-activity";

/** Subscribing reads existing observations; opening this panel never starts a model. */
export default function ModelRunActivity({ models, requestId, saved, text, title = "Agent 执行过程" }: {
  models: ModelRunner; requestId?: string; saved?: Row; text?: string; title?: string;
}) {
  const [activity, setActivity] = useState<Row | undefined>(saved);
  useEffect(() => {
    const read = () => setActivity(requestId ? models.getActivity?.(requestId) || saved : saved);
    read();
    return models.subscribeActivity?.(id => { if (id === requestId) read(); });
  }, [models, requestId, saved]);
  if (!activity) return null;
  const current = sanitizeAgentStreamActivity(activity);
  if (requestId && current?.execution && current.execution.requestId !== requestId)
    return <p className="agent-stream-error" role="alert">执行记录的任务身份不一致，请重新打开原任务。</p>;
  const operations = Array.isArray(activity.operations) ? activity.operations.map(sanitizeAgentStreamActivity).filter(item => item !== undefined) : undefined;
  return <AgentExecutionPanel title={title} text={text} activity={current} activities={operations} status={activity.status} generation={activity.generation} usage={activity.usage} />;
}
