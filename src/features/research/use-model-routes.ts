import { useCallback, useEffect, useRef, useState } from "react";
import { errorText, getWorkspaceIdentity } from "../../shared/api";
import type { ModelRouteOption, ModelRunner } from "../../shared/contracts";

// Route discovery has its own lifetime; refreshing it must not cancel a module operation.
export function useModelRoutes(models: ModelRunner | undefined, identity: string, workspaceId: string) {
  const scope = JSON.stringify([workspaceId, identity]);
  const latest = useRef({ scope, models }); latest.current = { scope, models };
  const alive = useRef(false), sequence = useRef(0);
  const [loaded, setLoaded] = useState<{ scope: string; options: ModelRouteOption[]; error: string }>({ scope, options: [], error: "" });
  const refresh = useCallback(async () => {
    const ticket = ++sequence.current;
    const sameScope = () => alive.current && latest.current.scope === scope && latest.current.models === models && (getWorkspaceIdentity() || "") === workspaceId;
    const current = () => sameScope() && sequence.current === ticket;
    try {
      const options = models ? await models.routes() : [];
      if (!sameScope()) return;
      if (current()) setLoaded({ scope, options, error: "" });
      return options;
    } catch (failure) {
      if (current()) setLoaded({ scope, options: [], error: errorText(failure) });
      if (sameScope()) throw failure;
    }
  }, [models, scope, workspaceId]);
  useEffect(() => {
    alive.current = true;
    setLoaded({ scope, options: [], error: "" });
    void refresh().catch(() => undefined);
    const changed = () => { void refresh().catch(() => undefined); };
    window.addEventListener("rwb-model-routes-changed", changed);
    return () => {
      alive.current = false; sequence.current++;
      window.removeEventListener("rwb-model-routes-changed", changed);
    };
  }, [refresh, scope]);
  return { options: loaded.scope === scope ? loaded.options : [], error: loaded.scope === scope ? loaded.error : "", refresh };
}
