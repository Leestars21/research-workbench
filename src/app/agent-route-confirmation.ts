import type { Row } from "../shared/api.ts";
import type { AgentKind } from "../shared/contracts.ts";
import { connectionPreferences, legacyAgentKind, selectedAgentKind, updatedConnectionPreferences } from "./agent-settings.ts";

export type AgentRouteConfirmation = {
  status: "confirmed" | "unconfirmed" | "invalid";
  kind: AgentKind;
  source: "modern" | "legacy" | "unknown";
  message: string;
};

const object = (value: unknown): value is Row => !!value && typeof value === "object" && !Array.isArray(value);
const validMode = (value: unknown, kind: AgentKind) => kind === "claude-code"
  ? value === "existing-cli" : value === "subscription" || value === "existing-cli";
const canonical = (value: unknown): string => {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (object(value)) return `{${Object.keys(value).sort().map(key => `${JSON.stringify(key)}:${canonical(value[key])}`).join(",")}}`;
  return JSON.stringify(value) ?? "undefined";
};

/** Only an explicit valid mode proves confirmation. Other saved fields remain partial preferences. */
export function agentRouteConfirmation(settings: Row, kind = selectedAgentKind(settings)): AgentRouteConfirmation {
  const result = (status: AgentRouteConfirmation["status"], source: AgentRouteConfirmation["source"], detail = ""): AgentRouteConfirmation => ({
    status, source, kind,
    message: status === "confirmed" ? "" : `${detail || "此工作区尚无有效且已保存的 Agent 路由偏好。"}请明确确认并保存后连接；历史来源未知。${kind === "codex" ? "通用默认为订阅模式，费用许可未启用。" : "Claude 沿用其现有 CLI 身份与费用规则。"}`,
  });
  const preferences = settings.agentConnectionPreferences;
  if (Object.hasOwn(settings, "agentConnectionPreferences") && !object(preferences))
    return result("invalid", "modern", "已保存的 Agent 路由偏好格式无效。");
  const saved = preferences?.[kind];
  if (object(preferences) && Object.hasOwn(preferences, kind) && !object(saved))
    return result("invalid", "modern", "当前 Agent 的已保存路由偏好格式无效。");
  let source: AgentRouteConfirmation["source"] = "unknown";
  if (object(saved) && Object.hasOwn(saved, "mode")) {
    if (!validMode(saved.mode, kind)) return result("invalid", "modern", "当前 Agent 的已保存连接模式无效。");
    source = "modern";
  } else if (legacyAgentKind(settings) === kind && Object.hasOwn(settings, "agentMode")) {
    if (!validMode(settings.agentMode, kind)) return result("invalid", "legacy", "当前 Agent 的旧版连接模式无效。");
    source = "legacy";
  }
  if (source === "unknown") return result("unconfirmed", source);
  const preference = connectionPreferences(settings, kind);
  if (kind === "claude-code" ? preference.adapter !== "claude-cli" : !["app-server", "acp"].includes(preference.adapter))
    return result("invalid", source, "当前 Agent 的连接适配器无效。");
  if (preference.adapter === "acp") {
    if (typeof settings.acpCommand !== "string" || !settings.acpCommand.trim())
      return result("invalid", source, "ACP 程序路径缺失或无效。");
    if (!Object.hasOwn(settings, "acpArgs") || typeof settings.acpArgs !== "string")
      return result("invalid", source, "ACP 参数缺失或无效，必须保存字符串数组。");
    try {
      const args: unknown = JSON.parse(settings.acpArgs);
      if (!Array.isArray(args) || args.some(value => typeof value !== "string"))
        return result("invalid", source, "ACP 参数必须是字符串数组。");
    } catch { return result("invalid", source, "ACP 参数 JSON 无效。"); }
  }
  return result("confirmed", source);
}

export function assertAgentRouteConfirmed(settings: Row, kind = selectedAgentKind(settings)): void {
  const confirmation = agentRouteConfirmation(settings, kind);
  if (confirmation.status !== "confirmed") throw Error(confirmation.message);
}

export type AgentRouteScope = { workspaceId: string; kind: AgentKind; generation: number };
export type AgentRouteToken = AgentRouteScope & { revision: number };

/** One UI writer serializes its scoped mutations; backend CAS enforces cross-IPC conflict detection. */
export function createAgentRouteConfirmationService(deps: {
  call: (op: string, args?: Row) => Promise<Row>;
  scope: () => AgentRouteScope | undefined;
}) {
  let revision = 0;
  let tail: Promise<unknown> = Promise.resolve();
  const capture = (): AgentRouteToken => {
    const scope = deps.scope();
    if (!scope) throw Error("当前工作区未就绪，无法保存 Agent 路由偏好。");
    return { ...scope, revision: ++revision };
  };
  const current = (token: AgentRouteToken) => {
    const scope = deps.scope();
    return !!scope && token.revision === revision && scope.workspaceId === token.workspaceId && scope.kind === token.kind && scope.generation === token.generation;
  };
  const requireCurrent = (token: AgentRouteToken) => {
    if (!current(token)) throw Error("工作区或 Agent 已切换，此次路由保存回执已过期；请在当前工作区重新确认。");
  };
  const write = (token: AgentRouteToken, value: Row, confirmation: boolean): Promise<Row> => {
    const run = async () => {
      requireCurrent(token);
      const settings = await deps.call("settings.get");
      requireCurrent(token);
      if (selectedAgentKind(settings) !== token.kind) throw Error("最新设置中的 Agent 身份已改变，请刷新后重新保存。");
      const raw = settings.agentConnectionPreferences;
      if (Object.hasOwn(settings, "agentConnectionPreferences") && !object(raw)) throw Error("已保存的 Agent 路由偏好格式无效，请修复后重新确认。");
      if (object(raw) && Object.hasOwn(raw, token.kind) && !object(raw[token.kind])) throw Error("当前 Agent 的路由偏好格式无效，请修复后重新确认。");
      if (!object(value)) throw Error("待保存的 Agent 路由偏好格式无效。");
      const update = { ...value };
      if (confirmation) {
        if (!Object.hasOwn(update, "mode") || !validMode(update.mode, token.kind)) throw Error("必须明确选择有效的 Agent 连接模式后保存。");
        // A new confirmation never borrows cost consent from an old mode or another kind.
        update.acceptProviderCosts = update.acceptProviderCosts === true;
      } else {
        if (Object.hasOwn(update, "mode")) throw Error("模式变更需要明确确认保存。");
        if (Object.keys(update).some(key => key !== "sessionRetention")) assertAgentRouteConfirmed(settings, token.kind);
      }
      const merged = updatedConnectionPreferences(settings, token.kind, update);
      const proposed = { ...settings, agentConnectionPreferences: merged };
      if (confirmation || Object.keys(update).some(key => key !== "sessionRetention")) assertAgentRouteConfirmed(proposed, token.kind);
      requireCurrent(token);
      const saved = await deps.call("settings.compareAndSet", { key: "agentConnectionPreferences", expected: raw ?? null, value: merged });
      requireCurrent(token);
      if (saved.updated !== true) {
        await deps.call("settings.get");
        requireCurrent(token);
        throw Error("Agent 路由偏好被另一写者更新，未覆盖其修改；请刷新后重新确认。");
      }
      let readback: Row;
      try { readback = await deps.call("settings.get"); }
      catch (error) { throw Error(`Agent 路由偏好已保存，但读回失败：${error instanceof Error ? error.message : String(error)}`); }
      requireCurrent(token);
      if (selectedAgentKind(readback) !== token.kind || canonical(readback.agentConnectionPreferences) !== canonical(merged))
        throw Error("Agent 路由偏好已保存，但准确读回未匹配当前身份或值；请刷新核对，尚未连接。");
      if (confirmation) assertAgentRouteConfirmed(readback, token.kind);
      return readback;
    };
    const pending = tail.then(run, run);
    tail = pending.catch(() => {});
    return pending;
  };
  return {
    capture,
    current,
    invalidate() { revision++; },
    save(token: AgentRouteToken, value: Row) { return write(token, value, true); },
    patch(token: AgentRouteToken, value: Row) { return write(token, value, false); },
  };
}
