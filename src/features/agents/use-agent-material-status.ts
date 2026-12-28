import { useEffect, useRef, useState } from "react";
import { callInWorkspace, getWorkspaceIdentity } from "../../shared/api";
import { PAPER_MATERIALS_CHANGED, abstractOnlyMaterialNotice, materialChangeAffects, type PaperMaterialsChange } from "../../shared/material-events";
import { askInput, checkScope, resolveScope, type AgentContextValue, type ScopeOptions } from "./agent-context";

/** Checks current availability; answered messages and their source snapshots stay immutable. */
export function useAgentMaterialStatus(value: AgentContextValue, options: ScopeOptions, ready: boolean, workspaceId: string | undefined, invalidatePreview: () => void) {
  const [revision, setRevision] = useState(0);
  const [notice, setNotice] = useState("");
  const latest = useRef({ value, options, workspaceId, invalidatePreview });
  latest.current = { value, options, workspaceId, invalidatePreview };
  const scope = resolveScope(value, options).scope;
  const key = JSON.stringify([scope, value.picks, value.excluded, value.readingBudget, value.budget, options.selection]);
  useEffect(() => {
    const changed = (event: Event) => {
      const change = (event as CustomEvent<PaperMaterialsChange>).detail;
      const current = latest.current;
      if (!change || current.workspaceId !== getWorkspaceIdentity() || change.workspaceId && change.workspaceId !== current.workspaceId) return;
      if (!materialChangeAffects(resolveScope(current.value, current.options).scope, change.paperId)) return;
      current.invalidatePreview();
      setRevision(count => count + 1);
    };
    window.addEventListener(PAPER_MATERIALS_CHANGED, changed);
    return () => window.removeEventListener(PAPER_MATERIALS_CHANGED, changed);
  }, []);
  useEffect(() => {
    setNotice("");
    if (!ready || !workspaceId || !scope || scope.kind === "selection") return;
    let live = true;
    const current = latest.current;
    const scopedCall = (op: string, args?: Record<string, any>) => callInWorkspace(workspaceId, op, args);
    void checkScope(scopedCall, askInput(current.value, current.options, "")).then(record => {
      if (live && getWorkspaceIdentity() === workspaceId) setNotice(abstractOnlyMaterialNotice(record.context));
    }).catch(() => {
      // Sending still performs the authoritative check and displays any concrete failure.
    });
    return () => { live = false; };
  }, [key, revision, ready, workspaceId]);
  return { notice, showPrepared: (context: Parameters<typeof abstractOnlyMaterialNotice>[0]) => setNotice(abstractOnlyMaterialNotice(context)) };
}
