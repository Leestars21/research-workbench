import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { test, after } from "node:test";

// Render the actual edited TSX in memory. No build output, browser, IPC or model request.
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const base = path.resolve(process.env.RWB_CANONICAL_ROOT || root);
const require = createRequire(path.join(base, "package.json"));
const ts = require("typescript"), React = require("react"), { renderToStaticMarkup } = require("react-dom/server");
const originalFetch = globalThis.fetch;
globalThis.fetch = () => { throw Error("Network is forbidden in this synthetic display test"); };
after(() => { globalThis.fetch = originalFetch; });
const read = (relative, directory = root) => readFileSync(path.join(directory, relative), "utf8");
const compiled = new Map();
function transpile(source, relative) {
  const result = ts.transpileModule(source, { fileName: relative, reportDiagnostics: true,
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, esModuleInterop: true, strict: true } });
  assert.deepEqual((result.diagnostics || []).filter(d => d.category === ts.DiagnosticCategory.Error), [], relative);
  return result.outputText;
}
function moduleFrom(relative) {
  if (compiled.has(relative)) return compiled.get(relative);
  const directory = existsSync(path.join(root, relative)) ? root : base;
  const module = { exports: {} };
  const source = transpile(read(relative, directory), relative);
  compiled.set(relative, module.exports);
  const localRequire = name => {
    if (name === "react" || name === "react/jsx-runtime") return require(name);
    // Feedback/clipboard paths are outside the display assertions and must never execute.
    if (name.endsWith("/use-feedback-state")) return { useFeedbackState: () => ["", () => { throw Error("Unexpected UI mutation"); }, null] };
    if (name.endsWith("/ActionFeedback")) return { ActionFeedback: () => { throw Error("Unexpected feedback mutation"); } };
    if (name.endsWith("/diagnostics-report")) return { scrubSecrets: () => { throw Error("Unexpected clipboard action"); } };
    if (name.endsWith(".css")) return {};
    if (name.startsWith(".")) {
      const target = path.posix.normalize(path.posix.join(path.posix.dirname(relative), name));
      for (const file of [target, target + ".ts", target + ".tsx"])
        if (existsSync(path.join(root, file)) || existsSync(path.join(base, file))) return moduleFrom(file);
    }
    throw Error("Unexpected dependency: " + name);
  };
  new Function("require", "module", "exports", source)(localRequire, module, module.exports);
  compiled.set(relative, module.exports);
  return module.exports;
}
const { agentConnectionDisplay, modelDirectoryLabel } = moduleFrom("src/shared/agent-connection-display.ts");
const ConnectionDetails = moduleFrom("src/features/agents/ConnectionDetails.tsx").default;
const AgentModelChoice = moduleFrom("src/features/agents/AgentModelChoice.tsx").default;
const GenerationChoice = moduleFrom("src/features/settings/GenerationChoice.tsx").default;
const generation = moduleFrom("src/features/settings/generation-model.ts");
const render = (Component, props) => renderToStaticMarkup(React.createElement(Component, props));
const live = (values = {}) => ({ connected: true, inferenceReady: true, agentKind: "codex", adapter: "app-server", providerMode: "existing-cli", mode: "existing-cli", ...values });
const model = "ccs-api/gpt-6.1-sol";
const descriptor = { model, displayName: "合成显示名", supportedReasoningEfforts: [{ reasoningEffort: "high" }], defaultReasoningEffort: "high" };
const option = { route: { kind: "agent", agentKind: "codex" }, agentKind: "codex", adapter: "app-server", models: [descriptor], detail: "Codex App Server · 沿用当前 CLI", costNote: agentConnectionDisplay(live()).costStatus, defaultModel: model, generationCapabilities: { model: true, reasoningEffort: true } };
const onChange = () => { throw Error("Rendering must not change model selections"); };
function routeFrom(directory) {
  const source = read("src/app/model-runner.ts", directory);
  const start = source.indexOf("export function agentRouteOption(");
  assert.ok(start > 0, "actual route function is present");
  const module = { exports: {} };
  new Function("module", "exports", "agentConnectionDisplay", "connectionAvailabilityReason", transpile(source.slice(start), "route.ts"))(
    module, module.exports, agentConnectionDisplay, () => "fixture unavailable");
  return module.exports.agentRouteOption;
}
const route = routeFrom(root), baselineRoute = routeFrom(base);

test("connection types come from installed runtime state, including ACP and diagnostic connections", () => {
  for (const [state, expected] of [
    [live(), "Codex App Server · 沿用当前 CLI"],
    [live({ providerMode: "official", mode: "subscription" }), "Codex App Server · 官方订阅模式"],
    [live({ providerMode: "inherited_diagnostics", mode: "subscription" }), "Codex App Server · 继承配置诊断"],
    [live({ adapter: "acp", providerMode: "backend_managed", mode: "acp" }), "ACP · 后端管理连接"],
    [live({ adapter: "claude-cli", agentKind: "claude-code", providerMode: "cli-default" }), "Claude Code · 沿用当前 CLI"],
    [live({ providerMode: undefined }), "Codex App Server · 沿用当前 CLI"],
  ]) assert.equal(agentConnectionDisplay(state).connectionType, expected);
});
test("missing, disconnected, contradictory or unknown state remains unverified", () => {
  for (const state of [null, undefined, {}, live({ connected: false }), live({ adapter: "future" }), live({ providerMode: "future" }), live({ providerMode: "official" }), live({ agentKind: "claude-code" })])
    assert.match(agentConnectionDisplay(state).connectionType, /未核验/);
});
test("account type, model prefix, isDefault and claimed supplier cannot establish identity or quota", () => {
  for (const accountType of ["chatgpt", "apiKey", "oauth", "none"]) {
    const state = live({ accountType, model, requiresOpenaiAuth: false, costsAcknowledged: true, providerName: "fixture-supplier", models: [{ ...descriptor, isDefault: true }] });
    const before = JSON.stringify(state), display = agentConnectionDisplay(Object.freeze(state));
    assert.match(display.defaultProvider, /未核验/); assert.match(display.costStatus, /未核验/);
    assert.doesNotMatch(JSON.stringify(display), /Plus|fixture-supplier|已使用|余额充足/);
    assert.equal(JSON.stringify(state), before);
  }
  const state = live();
  for (const key of ["accountType", "model", "requiresOpenaiAuth"]) Object.defineProperty(state, key, { get() { throw Error("Identity inference from " + key); } });
  assert.match(agentConnectionDisplay(state).defaultProvider, /未核验/);
});
test("route display ignores a stale subscription draft when runtime is existing-cli", () => {
  assert.equal(route(live(), "subscription").detail, "Codex App Server · 沿用当前 CLI");
  assert.equal(route(live({ providerMode: "official", mode: "subscription" }), "existing-cli").detail, "Codex App Server · 官方订阅模式");
  assert.match(route(live(), "subscription").costNote, /未核验/);
});
test("only detail and costNote change; routing, readiness, consent, capabilities and model defaults match baseline", () => {
  const states = [live({ models: [descriptor], defaultModel: model, backendInstance: "fixture-instance" }),
    live({ inferenceReady: false }), live({ turnId: "fixture-turn" }), live({ connected: false }),
    live({ adapter: "acp", providerMode: "backend_managed", mode: "acp" }),
    live({ adapter: "claude-cli", agentKind: "claude-code" }),
    live({ providerMode: "official", mode: "subscription", costsAcknowledged: false })];
  for (const state of states) for (const draft of ["subscription", "existing-cli"]) {
    const before = JSON.stringify(state);
    const { detail: oldDetail, costNote: oldCost, ...oldFields } = baselineRoute(state, draft);
    const { detail: newDetail, costNote: newCost, ...newFields } = route(state, draft);
    assert.deepEqual(newFields, oldFields); assert.equal(JSON.stringify(state), before);
  }
});
test("connection details render concrete IDs and unverified identity instead of claiming an actual model", () => {
  const state = live({ model, models: [descriptor], commandVersion: "fixture-version" });
  const before = JSON.stringify(state), html = render(ConnectionDetails, { state });
  assert.match(html, /连接类型/); assert.match(html, /沿用当前 CLI/); assert.match(html, /默认供应商/);
  assert.match(html, /身份未核验/); assert.match(html, /费用与额度来源未核验/);
  assert.match(html, /连接报告模型/); assert.doesNotMatch(html, />实际模型</);
  assert.match(html, /合成显示名 · ccs-api\/gpt-6\.1-sol/); assert.equal(JSON.stringify(state), before);
});
test("disconnected directory is explicitly historical, not a live provider confirmation", () => {
  const html = render(ConnectionDetails, { state: live({ connected: false, models: [descriptor] }) });
  assert.match(html, /已有模型目录（当前未连接）/); assert.match(html, /连接类型未核验/);
});
test("model selector keeps the exact routing ID in option value and visible label", () => {
  const html = render(GenerationChoice, { option, value: { model, reasoningEffort: "high" }, onChange });
  assert.match(html, /value="ccs-api\/gpt-6\.1-sol"/);
  assert.match(html, /合成显示名 · ccs-api\/gpt-6\.1-sol/);
  assert.match(html, /value="high"/);
});
test("special IDs are preserved in directory labels, selector values and generation preparation", () => {
  for (const id of ["ccs-fixture/Model.Name-v1:beta[fast](test)", "ccs-fixture/Model With Space", "ccs-fixture/中文模型", "ccs-fixture/A&B<test>"]) {
    assert.equal(modelDirectoryLabel({ displayName: "fixture" }, id), "fixture · " + id);
    assert.equal(modelDirectoryLabel({ displayName: id }, id), id);
    const nextOption = { ...option, models: [{ model: id, displayName: "fixture" }], defaultModel: id };
    assert.equal(generation.generationWithModel(nextOption, {}, id).model, id);
    const html = render(GenerationChoice, { option: nextOption, value: { model: id }, onChange });
    const escaped = id.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
    assert.ok(html.includes('value="' + escaped + '"')); assert.ok(html.includes("fixture · " + escaped));
    assert.doesNotMatch(html, /%2F/);
  }
});
test("model receipts independently render requested, sent and confirmed model and reasoning", () => {
  const receipt = { requested: { model: "ccs-fixture/request", reasoningEffort: "high" }, sent: { model: "ccs-fixture/sent", reasoningEffort: "medium" }, confirmed: { model: "reported-fixture", reasoningEffort: "low" } };
  const before = JSON.stringify(receipt), html = render(AgentModelChoice, { option, value: { model, reasoningEffort: "high" }, onChange, receipt });
  for (const text of ["当前思考程度：high", "最近请求模型：ccs-fixture/request", "最近请求思考程度：high", "最近发送模型：ccs-fixture/sent", "最近发送思考程度：medium", "最近服务确认模型：reported-fixture", "最近服务确认思考程度：low", "不作为当前连接或费用来源的确认"])
    assert.ok(html.includes(text), text);
  assert.equal(JSON.stringify(receipt), before);
});
test("absent and null confirmed fields are never filled from sent or requested data", () => {
  for (const confirmed of [undefined, { model: null, reasoningEffort: null }]) {
    const html = render(AgentModelChoice, { option, value: {}, onChange, receipt: { requested: { model, reasoningEffort: "high" }, sent: { model, reasoningEffort: "high" }, confirmed } });
    assert.ok(html.includes("最近服务确认模型：未报告")); assert.ok(html.includes("最近服务确认思考程度：未报告"));
  }
  const empty = render(AgentModelChoice, { option, value: {}, onChange });
  assert.ok(empty.includes("最近请求思考程度：未记录")); assert.ok(empty.includes("最近发送模型：未记录"));
});
test("existing generation validation and model/effort transitions are unchanged", () => {
  const b = { model: "ccs-fixture/low", supportedReasoningEfforts: ["low"], defaultReasoningEffort: "low" };
  const choices = { ...option, models: [descriptor, b] };
  assert.equal(generation.generationWithModel(choices, { model, reasoningEffort: "high" }, b.model).reasoningEffort, "low");
  assert.match(generation.generationChoiceProblem(choices, { model: "not-listed" }), /未.*确认/);
  assert.match(generation.generationChoiceProblem({ ...option, adapter: "acp" }, { model, reasoningEffort: "high" }), /不支持/);
});
test("edited TSX syntax is valid and no imports introduce network, IPC or new runtime dependencies", () => {
  const files = ["src/shared/agent-connection-display.ts", "src/features/agents/ConnectionDetails.tsx", "src/features/agents/AgentModelChoice.tsx", "src/features/settings/GenerationChoice.tsx", "src/app/model-runner.ts"];
  for (const relative of files) transpile(read(relative), relative);
  const helper = read(files[0]);
  assert.doesNotMatch(helper, /\bimport\s|\bfetch\s*\(|\binvoke\s*\(|child_process|agent\.connect|acceptProviderCosts\s*=/);
});

test("directory presentation tolerates malformed rows and retains id/modelId fallbacks", () => {
  const html = render(ConnectionDetails, { state: live({ models: [null, 5, {}, { id: "ccs-fixture/id-only", name: "fixture ID" }, { modelId: "ccs-fixture/modelId-only" }] }) });
  assert.ok(html.includes("fixture ID · ccs-fixture/id-only"));
  assert.ok(html.includes("ccs-fixture/modelId-only"));
});

const { createAgentModelDirectory } = moduleFrom("src/app/agent-model-directory.ts");
function deferred() {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function directoryFixture({ next = [descriptor], modelsReply, stateReply } = {}) {
  let state = live({ models: [descriptor], backendInstance: "fixture-instance", connectionGeneration: 4 });
  const fixture = { workspaceId: "fixture-workspace", kind: "codex", generation: 2, busy: false,
    state, selected: { model, reasoningEffort: "high" }, calls: [], published: [], status: { loading: false, problem: "" }, revisions: 0 };
  fixture.service = createAgentModelDirectory({
    scope: () => ({ workspaceId: fixture.workspaceId, agentKind: fixture.kind, selectionGeneration: fixture.generation, state: fixture.state }),
    busy: () => fixture.busy,
    call: async (workspaceId, operation) => {
      fixture.calls.push([workspaceId, operation]);
      assert.ok(["agent.models", "agent.state"].includes(operation), "metadata only");
      if (operation === "agent.models") return modelsReply ? await modelsReply(fixture) : { data: next, nextCursor: null };
      return stateReply ? await stateReply(fixture) : { ...fixture.state, models: next };
    },
    publish: value => { fixture.published.push(value); fixture.state = value; fixture.revisions++; },
    changed: value => { fixture.status = value; },
  });
  return fixture;
}
const tick = async () => { await Promise.resolve(); await Promise.resolve(); };
function shallowButton(props) {
  const tree = AgentModelChoice({ option, value: { model }, onChange, ...props });
  const nodes = React.Children.toArray(tree.props.children);
  return nodes.find(node => React.isValidElement(node) && node.type === "button" && ["刷新可用模型", "正在读取…"].includes(node.props.children));
}
function settingsRefresh(deps) {
  const source = read("src/features/settings/GenerationSettings.tsx");
  const start = source.indexOf("  async function refresh() {");
  const stop = source.indexOf("\n\n  return <section", start);
  assert.ok(start >= 0 && stop > start);
  return new Function("deps", "with (deps) { " + transpile(source.slice(start, stop), "settings-refresh.ts") + "; return refresh; }")(deps);
}
function settingsDependencies(fixture) {
  const local = { loading: false, problem: "", state: undefined, ticket: 0 };
  return { local, deps: {
    translation: false, selectedProvider: undefined, agentKind: "codex",
    guard: { current: { next: () => ++local.ticket, isCurrent: ticket => local.ticket === ticket } },
    setLoading: value => { local.loading = value; }, setProblem: value => { local.problem = value; },
    setAgent: value => { local.state = value; }, setDiscovery: () => { throw Error("Not provider discovery"); },
    onRefreshAgentModels: kind => fixture.service.refresh(kind),
    errorText: error => error.message || String(error),
    call: () => { throw Error("Settings must delegate to shared refresh, not call Agent itself"); },
  } };
}

test("explicit shared refresh publishes exact IDs and preserves selection without supplier inference", async () => {
  const next = [{ ...descriptor, model: "ccs-fixture/Model.Name:beta[fast](test)", displayName: "same-count-directory" }];
  const f = directoryFixture({ next });
  const selected = JSON.stringify(f.selected);
  const result = await f.service.refresh("codex");
  assert.deepEqual(f.calls, [["fixture-workspace", "agent.models"], ["fixture-workspace", "agent.state"]]);
  assert.deepEqual(result.models, next); assert.equal(f.revisions, 1);
  assert.equal(JSON.stringify(f.selected), selected);
  assert.match(agentConnectionDisplay(result).defaultProvider, /未核验/);
  assert.deepEqual(f.status, { loading: false, problem: "" });
});
test("directory errors keep the last UI directory and selected ID, with a persistent error", async () => {
  const f = directoryFixture({ modelsReply: async () => { throw Error("synthetic directory unavailable"); } });
  const before = JSON.stringify(f.state), selected = JSON.stringify(f.selected);
  await assert.rejects(f.service.refresh(), /synthetic directory unavailable/);
  assert.equal(JSON.stringify(f.state), before); assert.equal(JSON.stringify(f.selected), selected);
  assert.equal(f.published.length, 0); assert.equal(f.calls.length, 1);
  assert.equal(f.status.loading, false); assert.match(f.status.problem, /unavailable/);
});
test("empty, malformed and incomplete directories never replace cached display or selection", async () => {
  for (const result of [{ data: [] }, { data: null }, { data: [null] }, { data: [{}] }, { data: [descriptor], nextCursor: "more" }]) {
    const f = directoryFixture({ modelsReply: async () => result });
    await assert.rejects(f.service.refresh(), /不可用或不完整/);
    assert.deepEqual(f.state.models, [descriptor]); assert.equal(f.selected.model, model);
    assert.equal(f.published.length, 0); assert.equal(f.calls.length, 1); assert.ok(f.status.problem);
  }
});
test("a successful directory that omits the selected ID retains it visibly and blocks unsupported sending", async () => {
  const f = directoryFixture({ next: [{ model: "ccs-fixture/another", isDefault: true }] });
  await f.service.refresh();
  const nextOption = { ...option, models: f.state.models, defaultModel: "ccs-fixture/another" };
  const html = render(GenerationChoice, { option: nextOption, value: f.selected, onChange });
  assert.ok(html.includes('value="ccs-api/gpt-6.1-sol"')); assert.match(html, /待核验/);
  assert.match(generation.generationChoiceProblem(nextOption, f.selected), /未.*确认/);
  assert.equal(f.selected.model, model);
});
test("workspace, selected Agent and connection changes during discovery reject late results", async () => {
  for (const change of [f => { f.workspaceId = "other"; }, f => { f.kind = "claude-code"; },
    f => { f.state = { ...f.state, connectionGeneration: 5 }; }, f => { f.state = { ...f.state, backendInstance: "other" }; },
    f => { f.state = { ...f.state, connected: false }; }, f => { f.generation++; }]) {
    const pending = deferred(); const f = directoryFixture({ modelsReply: () => pending.promise });
    const running = f.service.refresh(); await tick(); change(f); pending.resolve({ data: [descriptor] });
    assert.equal(await running, undefined); assert.equal(f.published.length, 0); assert.equal(f.calls.length, 1);
    assert.deepEqual(f.status, { loading: false, problem: "" }); assert.equal(f.selected.model, model);
  }
});
test("connection changes during final state read cannot publish a late snapshot", async () => {
  const pending = deferred(); const f = directoryFixture({ stateReply: () => pending.promise });
  const initial = f.state; const running = f.service.refresh(); await tick(); await tick();
  f.state = { ...f.state, connectionGeneration: 5 }; pending.resolve({ ...initial, models: [descriptor] });
  assert.equal(await running, undefined); assert.equal(f.published.length, 0); assert.equal(f.status.loading, false);
});
test("metadata namespace and final state identity must match the original connection", async () => {
  for (const settings of [
    { modelsReply: async () => ({ data: [descriptor], backendInstance: "wrong" }) },
    { modelsReply: async () => ({ data: [descriptor], connectionGeneration: 3 }) },
    { stateReply: async f => ({ ...f.state, connectionGeneration: 5 }) },
    { stateReply: async f => ({ ...f.state, connected: false }) },
    { stateReply: async f => ({ ...f.state, models: [] }) },
    { stateReply: async f => ({ ...f.state, models: [{ model: "different-cache" }] }) },
  ]) {
    const f = directoryFixture(settings); await assert.rejects(f.service.refresh());
    assert.equal(f.published.length, 0); assert.ok(f.status.problem); assert.equal(f.selected.model, model);
  }
});
test("simultaneous explicit refreshes of one connection share a single metadata flight", async () => {
  const pending = deferred(); const f = directoryFixture({ modelsReply: () => pending.promise });
  const first = f.service.refresh(), second = f.service.refresh("codex");
  assert.equal(first, second); await tick(); assert.equal(f.calls.length, 1);
  pending.resolve({ data: [descriptor] }); await Promise.all([first, second]);
  assert.equal(f.calls.length, 2); assert.equal(f.published.length, 1);
});
test("invalidate suppresses old success and error without overwriting a new refresh status", async () => {
  for (const fail of [false, true]) {
    const pending = deferred(); let calls = 0;
    const f = directoryFixture({ modelsReply: async () => ++calls === 1 ? pending.promise : { data: [descriptor] } });
    const old = f.service.refresh(); await tick(); f.service.invalidate(); f.state = { ...f.state, connectionGeneration: 5 };
    const fresh = f.service.refresh(); await fresh;
    if (fail) pending.reject(Error("old connection error")); else pending.resolve({ data: [descriptor] });
    await old; assert.equal(f.published.length, 1); assert.equal(f.state.connectionGeneration, 5);
    assert.deepEqual(f.status, { loading: false, problem: "" });
  }
});
test("busy, disconnected or unsaved Agent choices do not connect or send discovery requests", async () => {
  for (const change of [f => { f.busy = true; }, f => { f.state.connected = false; },
    f => { f.kind = "claude-code"; }, f => { delete f.state.connectionGeneration; }]) {
    const f = directoryFixture(); change(f); await assert.rejects(f.service.refresh("codex"));
    assert.equal(f.calls.length, 0); assert.equal(f.published.length, 0); assert.equal(f.selected.model, model);
  }
});
test("a task starting during directory IO prevents publication but never chooses a fallback", async () => {
  const pending = deferred(); const f = directoryFixture({ stateReply: () => pending.promise });
  const running = f.service.refresh(); await tick(); await tick(); f.busy = true;
  pending.resolve({ ...f.state, models: [descriptor] }); await assert.rejects(running, /任务状态已变化/);
  assert.equal(f.published.length, 0); assert.equal(f.selected.model, model);
});
test("the actual model popup refresh button invokes the shared metadata path", async () => {
  const f = directoryFixture(); let running;
  const button = shallowButton({ onRefresh: async () => { running = f.service.refresh(); await running; } });
  assert.ok(button); button.props.onClick(); await running;
  assert.equal(f.published.length, 1); assert.equal(f.selected.model, model);
  assert.equal(shallowButton({ onRefresh: async () => {}, refreshing: true }).props.disabled, true);
  assert.ok(render(AgentModelChoice, { option, value: f.selected, onChange, onRefresh: async () => {}, refreshProblem: "合成目录暂不可用；所选 ID 保持原样" }).includes("所选 ID 保持原样"));
});
test("the actual settings refresh callback delegates once and updates both shared and local directory", async () => {
  const f = directoryFixture({ next: [{ model: "ccs-fixture/settings", displayName: "fixture" }] });
  const { local, deps } = settingsDependencies(f); await settingsRefresh(deps)();
  assert.equal(f.published.length, 1); assert.deepEqual(local.state, f.state);
  assert.equal(local.loading, false); assert.equal(local.problem, ""); assert.equal(f.calls.length, 2); assert.equal(f.selected.model, model);
});
test("settings callback errors and canceled tickets cannot overwrite local choices", async () => {
  const f = directoryFixture({ modelsReply: async () => { throw Error("synthetic failure"); } });
  const { local, deps } = settingsDependencies(f); await settingsRefresh(deps)();
  assert.match(local.problem, /synthetic failure/); assert.equal(local.state, undefined); assert.equal(f.published.length, 0);
  const gate = deferred(); const other = directoryFixture({ modelsReply: () => gate.promise });
  const entry = settingsDependencies(other), running = settingsRefresh(entry.deps)(); await tick(); entry.local.ticket++;
  other.service.invalidate(); gate.resolve({ data: [descriptor] }); await running;
  assert.equal(entry.local.state, undefined); assert.equal(other.published.length, 0); assert.equal(other.selected.model, model);
});
test("shared publication and both user entry props are wired to App without preference writes", () => {
  const app = read("src/app/App.tsx"), settings = read("src/features/settings/SettingsCenter.tsx"), generationSettings = read("src/features/settings/GenerationSettings.tsx");
  for (const marker of ["setModels(state.models)", "setModelDirectoryRevision(value => value + 1)", "onRefreshAgentModels={kind => modelDirectoryService.refresh(kind)}", "modelDirectoryService.refresh());", "refreshProblem={modelDirectoryStatus.problem}"])
    assert.ok(app.includes(marker), marker);
  assert.ok(settings.includes("directoryRevision={props.agentModelDirectoryKey}"));
  assert.ok(generationSettings.includes("[connectionKey, agentKind, directoryRevision]"));
  assert.ok(generationSettings.includes("return () => guard.current.cancel()"));
  assert.doesNotMatch(read("src/app/agent-model-directory.ts"), /settings\.set|agent\.(connect|ensure|send)|providers\.|acceptProviderCosts|fetch\s*\(/);
});

test("a backend turn or approval appearing in the final snapshot prevents directory publication", async () => {
  for (const activity of [{ turnId: "fixture-turn" }, { pendingApprovals: 1 }]) {
    const f = directoryFixture({ stateReply: async f => ({ ...f.state, ...activity, models: [descriptor] }) });
    await assert.rejects(f.service.refresh(), /任务状态已变化/);
    assert.equal(f.published.length, 0); assert.equal(f.selected.model, model);
  }
});
