/**
 * Choosing where a generation runs. The agent session is the default when it exists; an API
 * service spends the user's quota and is therefore only ever used after the user selected
 * it and confirmed the cost for the task at hand.
 *
 * No React and no Tauri imports: tests import this file directly.
 */
import type {
  ModelRoute,
  ModelRouteOption,
} from "../../shared/contracts.ts";

export function routeKey(route: ModelRoute): string {
  return route.kind === "agent"
    ? "agent"
    : `provider:${route.providerId}:${route.model || ""}`;
}

/** The agent route when there is one. A provider is never selected implicitly. */
export function defaultRouteKey(options: ModelRouteOption[]): string {
  const agent = options.find((option) => option.route.kind === "agent");
  return agent ? routeKey(agent.route) : "";
}

export function optionFor(
  options: ModelRouteOption[],
  key: string,
): ModelRouteOption | undefined {
  return options.find((option) => routeKey(option.route) === key);
}

/** Why a task cannot start on this route, in user terms; undefined when it can. */
export function routeProblem(
  option: ModelRouteOption | undefined,
  costConfirmed: boolean,
): string | undefined {
  if (!option) return "请选择由哪个模型完成这项任务。";
  if (!option.ready) return option.reason || "所选模型路线当前不可用。";
  if (option.needsCostConfirmation && !costConfirmed)
    return "使用这个 API 服务会消耗它的额度。请先确认本次任务的费用。";
  return undefined;
}
