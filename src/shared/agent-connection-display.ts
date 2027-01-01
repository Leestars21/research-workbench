type Fields = Record<string, unknown>;

/** Describe the installed connection only; accounts and model names prove no supplier or bill. */
export function agentConnectionDisplay(value: Fields | null | undefined) {
  const state = value || {};
  let connectionType = "连接类型未核验";
  if (state.connected !== true) connectionType = "尚未连接（连接类型未核验）";
  else if (state.adapter === "claude-cli" && state.agentKind !== "codex")
    connectionType = "Claude Code · 沿用当前 CLI";
  else if (state.adapter === "acp" && state.agentKind !== "claude-code")
    connectionType = "ACP · 后端管理连接";
  else if (state.adapter === "app-server" && state.agentKind !== "claude-code") {
    if (state.providerMode === "inherited_diagnostics")
      connectionType = "Codex App Server · 继承配置诊断";
    else {
      const mode = state.providerMode === "official" ? "subscription"
        : state.providerMode === "existing-cli" ? "existing-cli"
          : state.providerMode == null ? state.mode : undefined;
      if (state.mode != null && mode !== state.mode) connectionType = "连接类型未核验（状态不一致）";
      else if (mode === "subscription") connectionType = "Codex App Server · 官方订阅模式";
      else if (mode === "existing-cli") connectionType = "Codex App Server · 沿用当前 CLI";
    }
  }
  return {
    connectionType,
    defaultProvider: "身份未核验（由当前后端管理）",
    costStatus: "费用与额度来源未核验；按当前后端及提供方规则处理。ChatGPT 订阅与 API 额度分别管理。",
  };
}

/** A friendly name must never hide the exact routing ID. */
export function modelDirectoryLabel(entry: Fields, model: string): string {
  const label = typeof entry.displayName === "string" && entry.displayName
    || typeof entry.name === "string" && entry.name;
  return label && label !== model ? label + " · " + model : model;
}
