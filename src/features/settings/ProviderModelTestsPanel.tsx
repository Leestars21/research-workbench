import { useEffect, useRef, useState } from "react";
import { call, errorText, type Row } from "../../shared/api";
import { Button, Dialog } from "../../shared/ui";
import { ConfirmDialog } from "./parts";

type Props = { items: Row[]; onReload: () => void };
type Capability = "text" | "tools";
type Target = { providerId: string; model: string; capability: Capability };
const keyOf = (target: Target) => JSON.stringify([target.providerId, target.model, target.capability]);
const listOf = (value: unknown): Row[] => Array.isArray(value) ? value : [];
const modelNames = (value: unknown): string[] => Array.isArray(value) ? value.map(item => typeof item === "string"
  ? item : String(item?.id || item?.model || "")).filter(Boolean) : [];
const protocolOf = (provider: Row) => String(provider.protocol || (provider.type === "openai-compatible" ? "openai-chat-completions" : provider.type || ""));
const statusLabels: Record<string, string> = { ok: "通过", failed: "失败", cancelled: "已取消", superseded: "配置已变化" };
const resultKey = (result: Row) => String(result.id || JSON.stringify([result.providerId, result.revision, result.protocol, result.wireModel, result.capability, result.testedAt]));
const mergeResults = (before: Row[], incoming: Row[]) => [...new Map([...before, ...incoming].map(result => [resultKey(result), result])).values()];

/** Queries saved tests on mount; only explicit discovery or confirmed testing sends HTTP. */
export default function ProviderModelTestsPanel({ items, onReload }: Props) {
  const providers = items.filter(item => item.type === "openai-compatible" || item.type === "anthropic-messages");
  const [results, setResults] = useState<Row[]>([]);
  const [selected, setSelected] = useState<Record<string, boolean>>({});
  const [extraModels, setExtraModels] = useState<Record<string, string[]>>({});
  const [manual, setManual] = useState<Record<string, string>>({});
  const [discovering, setDiscovering] = useState<Record<string, boolean>>({});
  const [discoveryErrors, setDiscoveryErrors] = useState<Record<string, string>>({});
  const [error, setError] = useState("");
  const [activeBatch, setActiveBatch] = useState<string>();
  const [progress, setProgress] = useState<Row>();
  const [stopping, setStopping] = useState(false);
  const [plan, setPlan] = useState<Target[]>();
  const [detail, setDetail] = useState<Row>();
  const mounted = useRef(true), submitting = useRef(false), reading = useRef(0);
  const discoveryGuards = useRef(new Set<string>());
  const ownBatch = useRef<string | undefined>(undefined);
  const latestProviders = useRef(items);
  latestProviders.current = items;
  const reloadParent = useRef(onReload);
  reloadParent.current = onReload;
  const revisionKey = providers.map(provider => `${provider.id}:${provider.revision}:${protocolOf(provider)}`).join("|");

  async function readResults() {
    const ticket = ++reading.current;
    try {
      const saved = await call("providers.probe.list");
      if (!mounted.current || ticket !== reading.current) return;
      const batchResults = listOf(saved.batches).flatMap(batch => listOf(batch.results));
      const pending = new Map(batchResults.filter(result => result.persistence === "pending").map(result => [resultKey(result), result]));
      setResults(mergeResults(batchResults, listOf(saved.items)).map(result => {
        const unsaved = pending.get(resultKey(result));
        return unsaved ? { ...result, persistence: "pending", saveError: unsaved.saveError } : result;
      }));
      const running = listOf(saved.batches).find(batch => ["running", "queued"].includes(String(batch.status)));
      const id = running && String(running.batchId || running.id || "");
      if (id) setActiveBatch(id);
    } catch (failure) { if (mounted.current && ticket === reading.current) setError(errorText(failure)); }
  }
  useEffect(() => {
    mounted.current = true;
    void readResults();
    return () => { mounted.current = false; reading.current++; };
  }, [revisionKey]);

  useEffect(() => {
    if (!activeBatch) return;
    let current = true, timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const status = await call("providers.probe.status", { batchId: activeBatch });
        if (!current) return;
        setProgress(status);
        if (Array.isArray(status.results)) setResults(old => mergeResults(old, status.results));
        if (["completed", "failed", "cancelled", "save-pending"].includes(String(status.status)) && ownBatch.current !== activeBatch) {
          setActiveBatch(undefined); setStopping(false); void readResults(); return;
        }
      } catch (failure) { if (current) setError(errorText(failure)); }
      if (current) timer = setTimeout(() => void poll(), 500);
    };
    timer = setTimeout(() => void poll(), 400);
    return () => { current = false; clearTimeout(timer); };
  }, [activeBatch]);

  function modelsFor(provider: Row): string[] {
    const oldModels = results.filter(result => result.providerId === provider.id && currentResult(provider, result)).map(result => String(result.wireModel || ""));
    return [...new Set([...modelNames(provider.models), String(provider.defaultModel || ""), ...(extraModels[String(provider.id)] || []), ...oldModels])].filter(Boolean);
  }
  function resultFor(provider: Row, model: string, capability: Capability): Row | undefined {
    const matches = results.filter(result => result.providerId === provider.id && result.wireModel === model && result.capability === capability)
      .sort((left, right) => String(right.testedAt || "").localeCompare(String(left.testedAt || "")));
    return matches.find(result => currentResult(provider, result)) || matches[0];
  }
  function currentResult(provider: Row, result: Row | undefined): boolean {
    return Boolean(result && result.current !== false && result.fresh !== false && provider.revision !== undefined && result.revision === provider.revision && result.protocol === protocolOf(provider));
  }
  const available = providers.flatMap(provider => modelsFor(provider).flatMap(model => (["text", "tools"] as Capability[])
    .map(capability => ({ providerId: String(provider.id), model, capability }))));
  const chosen = available.filter(target => selected[keyOf(target)]);
  const requestLimit = (targets: Target[]) => targets.reduce((total, target) => total + (target.capability === "tools" ? 2 : 1), 0);
  const failed = available.filter(target => {
    const provider = providers.find(item => item.id === target.providerId);
    if (!provider) return false;
    const result = resultFor(provider, target.model, target.capability);
    return provider.ready === true && currentResult(provider, result) && result?.status === "failed" && result.persistence !== "pending";
  });

  async function discover(provider: Row) {
    const id = String(provider.id);
    if (discoveryGuards.current.has(id) || activeBatch || submitting.current) return;
    discoveryGuards.current.add(id);
    setDiscovering(old => ({ ...old, [id]: true }));
    setDiscoveryErrors(old => ({ ...old, [id]: "" }));
    try {
      const response = await call("providers.models", { id });
      const currentProvider = latestProviders.current.find(item => item.id === id);
      if (mounted.current && currentProvider?.revision === provider.revision && protocolOf(currentProvider || {}) === protocolOf(provider))
        setExtraModels(old => ({ ...old, [id]: [...new Set([...(old[id] || []), ...modelNames(response.models)])] }));
      else if (mounted.current) setDiscoveryErrors(old => ({ ...old, [id]: "配置已变化，旧发现结果未采用；请重新发现。" }));
    } catch (failure) {
      if (mounted.current) setDiscoveryErrors(old => ({ ...old, [id]: errorText(failure) + "。可以手填实际模型名。" }));
    } finally {
      discoveryGuards.current.delete(id);
      if (mounted.current) setDiscovering(old => ({ ...old, [id]: false }));
    }
  }
  function addModel(providerId: string) {
    const value = (manual[providerId] || "").trim();
    if (!value || value.length > 120 || /[\r\n]/.test(value)) return;
    setExtraModels(old => ({ ...old, [providerId]: [...new Set([...(old[providerId] || []), value])] }));
    setManual(old => ({ ...old, [providerId]: "" }));
  }
  function prepare(targets: Target[]) {
    if (submitting.current || activeBatch || !targets.length) return;
    if (targets.some(target => providers.find(provider => provider.id === target.providerId)?.ready !== true)) {
      setError("请先保存配置并绑定所选供应商的凭据。"); return;
    }
    setError(""); setPlan(targets.map(target => ({ ...target })));
  }
  async function start() {
    if (!plan?.length || submitting.current || activeBatch) return;
    const targets = plan.map(target => ({ ...target })), batchId = crypto.randomUUID();
    submitting.current = true; ownBatch.current = batchId;
    setPlan(undefined); setError(""); setProgress(undefined); setStopping(false); setActiveBatch(batchId);
    try {
      const response = await call("providers.probe.batch", { batchId, confirmed: true, costAcknowledged: true, targets, parameters: { maxTokens: 64 } });
      if (mounted.current) {
        setProgress(response);
        if (Array.isArray(response.results)) setResults(old => mergeResults(old, response.results));
        await readResults(); reloadParent.current();
      }
    } catch (failure) { if (mounted.current) { setError(errorText(failure)); await readResults(); } }
    finally {
      submitting.current = false; ownBatch.current = undefined;
      if (mounted.current) { setActiveBatch(undefined); setStopping(false); }
    }
  }
  async function stop() {
    if (!activeBatch || stopping) return;
    setStopping(true);
    try { await call("request.cancel", { requestId: activeBatch }); }
    catch (failure) { if (mounted.current) { setError(errorText(failure)); setStopping(false); } }
  }
  async function retrySave() {
    try {
      const pendingIds = new Set(results.filter(result => result.persistence === "pending").map(result => String(result.batchId)));
      if (progress?.persistence === "pending" && progress.batchId) pendingIds.add(String(progress.batchId));
      for (const batchId of pendingIds) await call("providers.probe.save.retry", { batchId });
      await readResults(); setProgress(undefined);
    } catch (failure) { setError(errorText(failure)); }
  }

  return <section className="provider-model-tests" aria-label="供应商模型测试">
    <div className="toolbar provider-probe-toolbar">
      <Button disabled={Boolean(activeBatch)} onClick={() => setSelected(Object.fromEntries(available.filter(target => target.capability === "text").map(target => [keyOf(target), true])))}>全选基础</Button>
      <Button variant="primary" disabled={Boolean(activeBatch) || !chosen.length} onClick={() => prepare(chosen)}>测试选中项（{chosen.length}）</Button>
      <Button disabled={Boolean(activeBatch) || !failed.length} onClick={() => prepare(failed)}>只重测失败（{failed.length}）</Button>
      <Button disabled={!activeBatch || stopping} onClick={() => void stop()}>{stopping ? "正在停止…" : "停止测试"}</Button>
      {(results.some(result=>result.persistence==="pending") || progress?.persistence==="pending") && <Button onClick={()=>void retrySave()}>仅重试保存</Button>}
    </div>
    <p className="provider-probe-status" role="status">{activeBatch
      ? `${stopping ? "停止后不再发起新请求。" : "正在测试。"}${progress ? `已完成 ${Number(progress.completed || 0)} / ${listOf(progress.targets).length || chosen.length} 项。` : "可继续使用其他工作区功能。"}`
      : `已选 ${chosen.length} 个能力目标，最多 ${requestLimit(chosen)} 次推理请求；发现列表另计，费用由服务方收取，当前费用未知。`}</p>
    {error && <p role="alert" className="settings-alert">{error} <button type="button" onClick={() => { setError(""); void readResults(); }}>重读测试记录</button></p>}
    {providers.map(provider => {
      const id = String(provider.id), name = String(provider.name || id), models = modelsFor(provider);
      return <section className="provider-probe-station" key={id} aria-label={`模型目标：${name}`}>
        <div className="toolbar"><strong>{name}</strong><Button disabled={Boolean(activeBatch) || discovering[id]} onClick={() => void discover(provider)}>
          {discovering[id] ? "正在发现…" : "发现模型"}
        </Button></div>
        <div className="provider-model-entry">
          <input aria-label={`手填模型：${name}`} value={manual[id] || ""} maxLength={120} disabled={Boolean(activeBatch)}
            placeholder="实际发送的模型名" onChange={event => setManual(old => ({ ...old, [id]: event.target.value }))}
            onKeyDown={event => { if (event.key === "Enter" && !event.nativeEvent.isComposing && event.keyCode !== 229) { event.preventDefault(); addModel(id); } }} />
          <Button disabled={Boolean(activeBatch) || !(manual[id] || "").trim()} onClick={() => addModel(id)}>添加模型</Button>
        </div>
        {discoveryErrors[id] && <p className="settings-alert" role="alert">{discoveryErrors[id]}</p>}
        <div className="table-scroll provider-probe-table" tabIndex={0} aria-label={`模型测试表：${name}`}>
          <table><thead><tr><th scope="col">实际模型</th><th scope="col">基础问答</th><th scope="col">工具往返</th><th scope="col">详情</th></tr></thead>
            <tbody>{models.map(model => <tr key={model}>
              <th scope="row"><span className="provider-wire-model" title={model}>{model}</span></th>
              {(["text", "tools"] as Capability[]).map(capability => {
                const target = { providerId: id, model, capability }, result = resultFor(provider, model, capability);
                return <td key={capability}><label>
                  <input type="checkbox" aria-label={`${capability === "text" ? "基础问答" : "工具往返"}：${name} · ${model}`}
                    disabled={Boolean(activeBatch) || provider.ready !== true} checked={Boolean(selected[keyOf(target)])}
                    onChange={event => setSelected(old => ({ ...old, [keyOf(target)]: event.target.checked }))} />
                  {result?.persistence==="pending" ? "保存待重试" : result?.fresh===false ? "已过期待测" : result ? currentResult(provider, result) ? statusLabels[String(result.status)] || "状态未知" : "旧配置结果" : "未测试"}
                </label></td>;
              })}
              <td><button type="button" aria-label={`查看测试详情：${name} · ${model}`} onClick={() => setDetail({ provider, model,
                results: [resultFor(provider, model, "text"), resultFor(provider, model, "tools")].filter(Boolean) })}>查看</button></td>
            </tr>)}</tbody>
          </table>
        </div>
        {!models.length && <p>尚无模型列表，请手填模型或显式发现。</p>}
        {provider.ready !== true && <p className="provider-probe-missing">缺少{modelNames(provider.missing).join("、") || "有效配置或凭据"}，先在连接页补全。</p>}
      </section>;
    })}
    {!providers.length && <p>先在连接页添加供应商。模型测试不会使用其他 Agent 或自动转移。</p>}
    {plan && <ConfirmDialog title="发送模型测试请求？" confirmLabel="确认测试" onCancel={() => setPlan(undefined)} onConfirm={() => void start()}>
      <p>基础问答 {plan.filter(target => target.capability === "text").length} 项，工具往返 {plan.filter(target => target.capability === "tools").length} 项，最多 {requestLimit(plan)} 次推理请求。</p>
      <p>仅发送合成短文本与随机 fixture.lookup。工具测试每项两次请求。费用未知，按供应商规则计费；不会 fallback。</p>
    </ConfirmDialog>}
    {detail && <Dialog title={`${detail.provider.name} · ${detail.model}`} onClose={() => setDetail(undefined)}>
      <p>协议：{protocolOf(detail.provider)} · 当前配置代次：{String(detail.provider.revision ?? "未报告")}</p>
      <p>图像与结构化输出：未测试。</p>
      {listOf(detail.results).map((result, index) => <div className="provider-probe-result" key={index}>
        <p>{result.capability === "tools" ? "工具往返" : "基础问答"}：{statusLabels[String(result.status)] || "状态未知"}</p>
        <p>{String(result.message || "未报告详情")}</p>
        {result.persistence === "pending" && <p role="alert" className="settings-alert">{String(result.saveError || "保存尚未完成，请仅重试保存。")}</p>}
        <p>发送模型：{String(result.wireModel || "未报告")} · 配置代次：{String(result.revision ?? "未报告")}</p>
        <p>已派发尝试：{String(result.requestCount ?? "未知")} · 测试时间：{String(result.testedAt || "未报告")}</p>
        <p>服务确认模型：{String(result.confirmedModel || "未报告")} · 输出上限：{String(result.parameterProfile?.maxTokens ?? "未报告")}</p>
      </div>)}
      {!listOf(detail.results).length && <p>当前模型尚未测试。模型列表不证明它可用。</p>}
      <div className="toolbar"><Button onClick={() => setDetail(undefined)}>关闭</Button></div>
    </Dialog>}
  </section>;
}
