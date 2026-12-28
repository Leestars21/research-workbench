import { useEffect, useState } from "react";
import { callInWorkspace, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { ModelRunner } from "../../shared/contracts";
import ModelRunActivity from "./ModelRunActivity";
import { savedModelRunObservation } from "./model-run-observation";

/** Read the original saved model run, including failed runs, without sending a model. */
export default function SavedModelRunActivity({ models, requestId, saved, text, module, objectId, workspaceId = getWorkspaceIdentity() || "", title, call, live = false }: {
  models: ModelRunner; requestId?: string; saved?: Row; text?: string; module: string; objectId: string; workspaceId?: string; title?: string;
  call?: (op: string, args?: Row) => Promise<Row>; live?: boolean;
}) {
  const [record, setRecord] = useState<{ identity: string; activity?: Row; text?: string; error?: string }>();
  const identity = JSON.stringify([workspaceId, module, objectId, requestId]);
  useEffect(() => {
    let current = true;
    if (!requestId || !workspaceId || live) return;
    const read = call ? call("model.runs.get", { workspaceId, id: requestId }) : callInWorkspace(workspaceId, "model.runs.get", { workspaceId, id: requestId });
    void read.then(response => {
      if (!current || getWorkspaceIdentity() !== workspaceId) return;
      setRecord({ identity, activity: savedModelRunObservation(response.run, { requestId, workspaceId, module, objectId }), text: typeof response.run.result?.text === "string" ? response.run.result.text : undefined });
    }).catch(error => { if (current && getWorkspaceIdentity() === workspaceId) setRecord({ identity, error: errorText(error) }); });
    return () => { current = false; };
  }, [call, identity, live, module, objectId, requestId, workspaceId]);
  const held = record?.identity === identity ? record : undefined;
  return <>{held?.error && !saved && <p className="muted" role="status">原任务执行过程暂不可读取：{held.error}</p>}<ModelRunActivity models={models} requestId={requestId} saved={held?.activity || saved} text={held?.text ?? text} title={title} /></>;
}
