import { useEffect, useRef, useState } from "react";
import type {
  ModelRoute,
  GenerationConfig,
  ModelRouteOption,
  ModelRunner,
} from "../../shared/contracts";
import { errorText } from "../../shared/api";
import { Button } from "../../shared/ui";
import GenerationChoice from "../settings/GenerationChoice";
import { generationChoiceProblem, generationSelection } from "../settings/generation-model";
import {
  defaultRouteKey,
  optionFor,
  routeKey,
  routeProblem,
} from "./model-route.ts";

/** Which route the user chose for a task, and whether they accepted its cost. */
export type RouteChoice = { key: string; costConfirmed: boolean; generation?: GenerationConfig };
export const noRoute: RouteChoice = { key: "", costConfirmed: false };

/**
 * The route to run on, read fresh from the runner (its state changes), or the reason the
 * task cannot start. Call it right before a run.
 */
export async function resolveRoute(
  models: ModelRunner,
  choice: RouteChoice,
): Promise<{ route: ModelRoute; option: ModelRouteOption; generation: GenerationConfig } | { problem: string }> {
  const option = optionFor(await models.routes(), choice.key);
  const generation = generationSelection(choice.generation);
  const problem = routeProblem(option, choice.costConfirmed) || generationChoiceProblem(option, generation);
  return problem || !option ? { problem: problem || "请选择模型。" } : { route: { ...option.route }, option, generation };
}

type Props = {
  models: ModelRunner;
  value: RouteChoice;
  onChange: (choice: RouteChoice) => void;
  /** What will be run, e.g. "本次将调用模型 12 次"; shown with the cost confirmation. */
  task?: string;
  disabled?: boolean;
  onOpenSettings?: () => void;
};

/**
 * Lets the user choose where a generation runs. The agent session is preselected when it
 * exists; an API service must be chosen explicitly and its cost confirmed for each task.
 */
export function RoutePicker({ models, value, onChange, task, disabled, onOpenSettings }: Props) {
  const [options, setOptions] = useState<ModelRouteOption[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const alive = useRef(true);
  const loadingGeneration = useRef(0);
  const latest = useRef({ value, onChange });
  latest.current = { value, onChange };

  async function load() {
    const ticket = ++loadingGeneration.current;
    setLoading(true);
    setError("");
    try {
      const found = await models.routes();
      if (!alive.current || ticket !== loadingGeneration.current) return;
      setOptions(found);
      const current = latest.current.value;
      // Keep the user's choice while it still exists; otherwise fall back to the agent.
      if (!optionFor(found, current.key))
        latest.current.onChange({ key: defaultRouteKey(found), costConfirmed: false });
    } catch (failure) {
      if (alive.current && ticket === loadingGeneration.current) setError(errorText(failure));
    } finally {
      if (alive.current && ticket === loadingGeneration.current) setLoading(false);
    }
  }
  useEffect(() => {
    alive.current = true;
    void load();
    const changed = () => void load();
    window.addEventListener("rwb-model-routes-changed", changed);
    return () => {
      alive.current = false;
      // eslint-disable-next-line react-hooks/exhaustive-deps -- Increment the live cancellation counter to invalidate every in-flight load at cleanup.
      loadingGeneration.current++;
      window.removeEventListener("rwb-model-routes-changed", changed);
    };
    // The runner object is stable for the lifetime of the workspace.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [models]);

  const option = optionFor(options, value.key);
  return (
    <div className="route-picker">
      <label>
        <span>由谁回答</span>
        <select
          value={value.key}
          disabled={disabled || loading}
          onChange={(event) => onChange({ key: event.target.value, costConfirmed: false, generation: {} })}
        >
          {!option && <option value="">请选择模型</option>}
          {options.map((entry) => (
            <option key={routeKey(entry.route)} value={routeKey(entry.route)}>
              {entry.label}
              {entry.route.kind !== "agent" && entry.detail ? ` · ${entry.detail}` : ""}
              {entry.ready ? "" : "（当前不可用）"}
            </option>
          ))}
        </select>
      </label>
      <Button small icon="refresh" disabled={disabled || loading} onClick={() => void load()}>
        {loading ? "读取中…" : "刷新"}
      </Button>
      {option && <GenerationChoice option={option} value={value.generation} disabled={disabled || loading}
        onChange={(generation) => onChange({ ...value, generation, costConfirmed: false })} />}
      {error && <p className="route-note" data-tone="warn">读取模型路线失败：{error}</p>}
      {!loading && !options.length && !error && (
        <p className="route-note" data-tone="warn">
          还没有可用的模型。请先连接 Agent，或在设置中配置支持对话的 API 服务。
          {onOpenSettings && (
            <Button small variant="ghost" onClick={onOpenSettings}>
              打开模型设置
            </Button>
          )}
        </p>
      )}
      {option && !option.ready && (
        <p className="route-note" data-tone="warn">
          {option.reason || "所选模型当前不可用。"}
        </p>
      )}
      {option?.route.kind !== "agent" && option?.costNote && <p className="route-note">{option.costNote}</p>}
      {option?.needsCostConfirmation && (
        <label className="route-confirm">
          <input
            type="checkbox"
            checked={value.costConfirmed}
            disabled={disabled}
            onChange={(event) => onChange({ ...value, costConfirmed: event.target.checked })}
          />
          <span>
            我确认本次任务使用“{option.label}”，并承担该 API 服务的费用。
            {task ? ` ${task}` : ""}
          </span>
        </label>
      )}
    </div>
  );
}
