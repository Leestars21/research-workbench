import { useEffect, useId, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { call, errorText, type Row } from "../../shared/api";
import { latestOnly } from "../../shared/contracts";
import { Button, Dialog, Tabs } from "../../shared/ui";
import ProviderImportDialog from "./ProviderImportDialog";
import ProviderModelTestsPanel from "./ProviderModelTestsPanel";
import { ConfirmDialog, Field, StatusBadge } from "./parts";
import {
  capabilityList,
  customCapabilities,
  emptyProviderForm,
  inheritedKeyWarning,
  keyDestinationWarning,
  keyLabel,
  parseModels,
  providerFields,
  providerForm,
  providerPayload,
  providerState,
  providerTypeLabel,
  saveErrorField,
  secretLike,
  storageLabel,
  suggestProviderId,
  testNotice,
  testView,
  validateProviderForm,
  type FieldProblem,
  type ProviderForm,
} from "./provider-model";

type Props = {
  onError: (message: string) => void;
  onNotice: (message: string) => void;
};
type Pending =
  | { kind: "test"; model?: string }
  | { kind: "delete" }
  | { kind: "clear-key" }
  | { kind: "discard"; next: string };

/** Marks the editor of a service that does not exist yet. */
const NEW = "";

/** A few random characters for the identifier of a new service; see `suggestProviderId`. */
function randomToken(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(6)), (byte) =>
    (byte % 36).toString(36),
  ).join("");
}

/**
 * API services: configuration, key, connection test. The key goes from its input straight
 * to the system credential store; this view never receives it back and never keeps it.
 */
export default function ApiServicesPanel({ onError, onNotice }: Props) {
  const [listing, setListing] = useState<Row>();
  const [page, setPage] = useState("connections");
  const [importPreview, setImportPreview] = useState<Row>();
  const [importError, setImportError] = useState("");
  const [importBusy, setImportBusy] = useState(false);
  const [importTemplate, setImportTemplate] = useState<Row>();
  const importGuard = useRef(false);
  const [loadError, setLoadError] = useState("");
  const [selected, setSelected] = useState<string | undefined>();
  const [form, setForm] = useState<ProviderForm>();
  const [dirty, setDirty] = useState(false);
  const [attempted, setAttempted] = useState(false);
  const [idEdited, setIdEdited] = useState(false);
  const [idToken, setIdToken] = useState(randomToken);
  /** Set when a service that was just created turned out to have a key already. */
  const [inherited, setInherited] = useState("");
  const [refused, setRefused] = useState<FieldProblem>();
  const [keyTyped, setKeyTyped] = useState(false);
  const [keyError, setKeyError] = useState("");
  const [busy, setBusy] = useState("");
  /** Results of the tests made in this view, by service (and model). */
  const [tests, setTests] = useState<Record<string, Row>>({});
  const [pending, setPending] = useState<Pending>();
  const guard = useRef(latestOnly());
  // The key is read from the input when it is saved and is not kept in component state.
  const keyInput = useRef<HTMLInputElement>(null);
  const keyInputId = useId();

  const items: Row[] = Array.isArray(listing?.items) ? listing.items : [];
  const provider = items.find((item) => item.id === selected);
  const takenIds = items.map((item) => String(item.id));

  function clearKeyInput() {
    if (keyInput.current) keyInput.current.value = "";
    setKeyTyped(false);
    setKeyError("");
  }
  function show(next: string | undefined, source: Row[]) {
    const found = source.find((item) => item.id === next);
    setSelected(found ? String(found.id) : next === NEW ? NEW : undefined);
    setForm(
      found
        ? providerForm(found)
        : next === NEW
          ? emptyProviderForm()
          : undefined,
    );
    setDirty(false);
    setAttempted(false);
    setIdEdited(false);
    if (next === NEW) setIdToken(randomToken());
    setInherited("");
    setRefused(undefined);
    clearKeyInput();
  }
  /** `select`: a service to show afterwards, `null` to show none, omitted to keep the editor. */
  async function reload(select?: string | null) {
    const ticket = guard.current.next();
    try {
      const result = await call("providers.list");
      if (!guard.current.isCurrent(ticket)) return;
      setListing(result);
      setLoadError("");
      const source: Row[] = Array.isArray(result?.items) ? result.items : [];
      if (select !== undefined) show(select ?? undefined, source);
    } catch (e) {
      if (guard.current.isCurrent(ticket)) setLoadError(errorText(e));
    }
  }
  useEffect(() => {
    const tickets = guard.current;
    void reload();
    return () => tickets.cancel();
    // Loaded once when the panel opens; later reloads follow the user's actions.
  }, []);

  function choose(next: string) {
    if (next === selected) return;
    if (dirty) setPending({ kind: "discard", next });
    else show(next, items);
  }
  function change(patch: Partial<ProviderForm>) {
    setForm((old) => (old ? { ...old, ...patch } : old));
    setDirty(true);
    setRefused(undefined);
  }

  const problems = form ? validateProviderForm(form, takenIds) : [];
  /** A pasted key is pointed out at once; other problems after the first attempt to save. */
  function problemOf(field: string): FieldProblem | undefined {
    if (refused?.field === field) return refused;
    const found = problems.find((problem) => problem.field === field);
    if (!found || !form) return undefined;
    const value = (form as Row)[field];
    const pastedKey =
      field === "models"
        ? parseModels(form.models).some(secretLike)
        : secretLike(value);
    return attempted || pastedKey ? found : undefined;
  }

  async function operate(name: string, action: () => Promise<void>) {
    setBusy(name);
    try {
      await action();
    } finally {
      setBusy("");
    }
  }
  async function save() {
    if (!form) return;
    setAttempted(true);
    if (problems.length) return;
    await operate("save", async () => {
      try {
        const saved = await call("providers.save", providerPayload(form));
        // A test made before the change no longer describes this configuration.
        setTests((old) =>
          Object.fromEntries(
            Object.entries(old).filter(
              ([key]) => key !== saved.id && !key.startsWith(`${saved.id}:`),
            ),
          ),
        );
        onNotice(
          `已保存“${saved.name}”的配置。${
            saved.keyRequired && !saved.hasKey ? "还需要填写密钥才能使用。" : ""
          }`,
        );
        await reload(String(saved.id));
        // A key nobody typed here must not be used without the user knowing about it.
        if (form.isNew) setInherited(inheritedKeyWarning(saved));
      } catch (e) {
        const message = errorText(e);
        // Core refused it, for instance because a key was pasted into a field that is stored.
        setRefused({ field: saveErrorField(message, form) || "", message });
      }
    });
  }
  async function saveKey() {
    if (!provider || !keyInput.current) return;
    const id = String(provider.id);
    await operate("key", async () => {
      try {
        await call("providers.secret.set", {
          id,
          value: keyInput.current?.value || "",
        });
        clearKeyInput();
        setInherited("");
        onNotice(
          `密钥已保存到 ${storageLabel(listing?.secretStorage)}，此后不再显示。`,
        );
        setTests((old) =>
          Object.fromEntries(
            Object.entries(old).filter(
              ([key]) => key !== id && !key.startsWith(`${id}:`),
            ),
          ),
        );
        await reload();
      } catch (e) {
        setKeyError(errorText(e));
      }
    });
  }
  async function confirmed(action: Pending) {
    setPending(undefined);
    if (action.kind === "discard") {
      show(action.next, items);
      return;
    }
    if (!provider) return;
    const id = String(provider.id);
    if (action.kind === "test")
      await operate(action.model ? "test-fallback" : "test", async () => {
        try {
          const result = await call(
            "providers.test",
            action.model ? { id, model: action.model } : { id },
          );
          if (result.status !== "superseded") setTests((old) => ({
            ...old,
            [action.model ? `${id}:${action.model}` : id]: result,
          }));
          await reload();
        } catch (e) {
          onError("连接测试 · " + errorText(e));
        }
      });
    if (action.kind === "clear-key")
      await operate("key", async () => {
        try {
          await call("providers.secret.clear", { id });
          clearKeyInput();
          setInherited("");
          onNotice(`已清除“${provider.name}”的密钥。`);
          await reload();
        } catch (e) {
          onError("清除密钥 · " + errorText(e));
        }
      });
    if (action.kind === "delete")
      await operate("delete", async () => {
        try {
          await call("providers.delete", { id });
          onNotice(
            provider.builtin
              ? `“${provider.name}”已恢复默认设置，保存的密钥已清除。`
              : `已删除“${provider.name}”及其密钥。`,
          );
          await reload(null);
        } catch (e) {
          onError("删除服务 · " + errorText(e));
        }
      });
  }

  const fields = form ? providerFields(form.type) : [];
  const has = (field: string) => fields.includes(field);
  const keyName = provider ? keyLabel(provider) : "";
  const result = provider
    ? testView(tests[String(provider.id)] ?? provider.lastTest)
    : undefined;
  const freshResult = provider ? tests[String(provider.id)] : undefined;
  const fallbackModel = String(provider?.fallbackModel || "");
  const fallbackResult =
    provider && fallbackModel
      ? tests[`${provider.id}:${fallbackModel}`]
      : undefined;
  const modelOptions = form ? parseModels(form.models) : [];
  const destinationWarning = form ? keyDestinationWarning(provider, form) : "";
  const working = Boolean(busy);
  async function importProviders() {
    if (importGuard.current) return;
    importGuard.current = true; setImportBusy(true); setImportError("");
    try {
      const path = await open({ title: "选择供应商 JSON 配置", multiple: false, filters: [{ name: "JSON", extensions: ["json"] }] });
      if (typeof path === "string") setImportPreview(await call("providers.import.preview", { path }));
    } catch (failure) { setImportError(errorText(failure)); }
    finally { importGuard.current = false; setImportBusy(false); }
  }

  return (
    <section className="api-services" aria-labelledby="api-services-title">
      <h3 id="api-services-title">API 服务</h3>
      <Tabs label="API 服务页面" items={[{ id: "connections", label: "连接" }, { id: "tests", label: "模型测试" }]} active={page} onChange={setPage} />
      {page === "tests" ? <ProviderModelTestsPanel items={items} onReload={() => void reload()} /> : <>
      <div className="toolbar">
        <Button disabled={working || dirty || importBusy} onClick={() => void importProviders()}>{importBusy ? "正在读取…" : "从文件导入"}</Button>
        <Button onClick={() => void call("providers.export.template").then(setImportTemplate).catch(failure => setImportError(errorText(failure)))}>查看导入模板</Button>
        <span className="muted">Workbench v1 / Claude settings env 子集</span>
      </div>
      {importError && <p className="settings-alert" role="alert">{importError}</p>}
      <p>
        在这里添加翻译或模型服务。任务选择该服务时才会使用，按服务规则单独计费。
      </p>
      <div className="settings-callout">
        <p>
          <strong>ChatGPT 订阅不等于 OpenAI API 额度。</strong>
          密钥需在这里单独填写，保存在 {storageLabel(listing?.secretStorage)}。
        </p>
        <details>
          <summary>密钥保存与使用范围</summary>
          <p>
            密钥按当前配置绑定保存在本机；同名标识不会自动继承旧密钥。保存后不再显示，不写入工作区数据库、笔记、日志或诊断信息。
          </p>
          <p>
            API 服务与官方 ChatGPT 订阅、沿用当前 CLI 的 Agent 连接分别设置，不会自动切换；这里不会读取 Zotero 插件或 Codex 已有的密钥。
          </p>
        </details>
      </div>
      {loadError && (
        <p className="settings-alert" role="alert">
          无法读取 API 服务列表：{loadError}
          <button type="button" onClick={() => void reload()}>
            重试
          </button>
        </p>
      )}
      <div className="api-services-layout">
        <div className="api-service-list">
          <div
            className="api-service-items"
            role="list"
            aria-label="API 服务列表"
          >
            {items.map((item) => {
              const state = providerState({
                ...item,
                lastTest: tests[String(item.id)] ?? item.lastTest,
              });
              return (
                <div role="listitem" key={item.id}>
                  <button
                    type="button"
                    className="api-service-item"
                    aria-current={selected === item.id ? "true" : undefined}
                    onClick={() => choose(String(item.id))}
                  >
                    <span className="api-service-name" title={item.name}>
                      {item.name}
                    </span>
                    <span className="api-service-kind">
                      {capabilityList(item, " · ")}
                      {item.builtin ? " · 内置" : " · 自定义"}
                    </span>
                    <StatusBadge tone={state.tone} label={state.label} />
                  </button>
                </div>
              );
            })}
          </div>
          <Button
            icon="plus"
            onClick={() => choose(NEW)}
            aria-pressed={selected === NEW}
          >
            添加自定义服务
          </Button>
        </div>
        <div className="api-service-editor">
          {!form && (
            <p className="muted">
              在列表中选择一个服务查看或修改；或添加 OpenAI 兼容的自定义服务。
            </p>
          )}
          {form && (
            <>
              <h4>{form.isNew ? "添加自定义服务" : form.name || form.id}</h4>
              {!form.builtin && <div className="provider-protocol-fields">
                <Field label="接口协议"><select value={form.type} onChange={event => change({ type: event.target.value, authMode: event.target.value === "anthropic-messages" ? "x-api-key" : "bearer" })}>
                  <option value="openai-compatible">OpenAI Chat Completions</option><option value="anthropic-messages">Anthropic Messages</option>
                </select></Field>
                <Field label="鉴权方式"><select value={form.authMode || "bearer"} onChange={event => change({ authMode: event.target.value })}>
                  <option value="bearer">Bearer</option><option value="x-api-key">x-api-key</option>
                </select></Field>
              </div>}
              <dl className="settings-facts">
                <div>
                  <dt>服务类型</dt>
                  <dd>{providerTypeLabel(form.type)}</dd>
                </div>
                {!has("capabilities") && provider && (
                  <div>
                    <dt>能力类型</dt>
                    <dd>{capabilityList(provider)}</dd>
                  </div>
                )}
              </dl>
              {has("name") && (
                <Field label="服务名称" error={problemOf("name")?.message}>
                  <input
                    value={form.name}
                    maxLength={300}
                    onChange={(e) =>
                      change({
                        name: e.target.value,
                        ...(form.isNew && !idEdited
                          ? {
                              id: suggestProviderId(
                                e.target.value,
                                takenIds,
                                idToken,
                              ),
                            }
                          : {}),
                      })
                    }
                  />
                </Field>
              )}
              {form.isNew && (
                <Field
                  label="服务标识"
                  hint="保存后不可修改；只能包含小写字母、数字和连字符。密钥按标识保存在这台电脑上，自动生成的标识带有随机后缀，避免与其他工作区的服务重名。"
                  error={problemOf("id")?.message}
                >
                  <input
                    value={form.id}
                    maxLength={40}
                    spellCheck={false}
                    onChange={(e) => {
                      setIdEdited(true);
                      change({ id: e.target.value });
                    }}
                  />
                </Field>
              )}
              {has("appId") && (
                <Field label="应用 ID" error={problemOf("appId")?.message}>
                  <input
                    value={form.appId}
                    spellCheck={false}
                    onChange={(e) => change({ appId: e.target.value })}
                  />
                </Field>
              )}
              {has("email") && (
                <Field
                  label="邮箱（可选）"
                  hint="填写后 MyMemory 的每日免费额度更高；邮箱会随每次翻译请求发送给该服务。"
                  error={problemOf("email")?.message}
                >
                  <input
                    type="email"
                    value={form.email}
                    onChange={(e) => change({ email: e.target.value })}
                  />
                </Field>
              )}
              {has("baseUrl") && (
                <Field
                  label={
                    form.builtin
                      ? "API 地址（Base URL，可选）"
                      : "API 地址（Base URL）"
                  }
                  hint={
                    form.builtin
                      ? "留空使用默认地址。必须是 HTTPS；密钥会发送到这个地址。"
                      : "必须是 HTTPS（本机服务可以使用 http://127.0.0.1）；密钥会发送到这个地址。"
                  }
                  error={problemOf("baseUrl")?.message}
                >
                  <input
                    value={form.baseUrl}
                    spellCheck={false}
                    placeholder={
                      form.type === "deepl"
                        ? "https://api.deepl.com（免费版密钥自动使用 api-free.deepl.com）"
                        : String(
                            provider?.defaultBaseUrl ||
                              "https://api.example.com/v1",
                          )
                    }
                    onChange={(e) => change({ baseUrl: e.target.value })}
                  />
                </Field>
              )}
              {has("models") && (
                <Field
                  label="模型列表"
                  hint="每行一个模型名称。"
                  error={problemOf("models")?.message}
                >
                  <textarea
                    rows={4}
                    value={form.models}
                    spellCheck={false}
                    onChange={(e) => change({ models: e.target.value })}
                  />
                </Field>
              )}
              {has("defaultModel") && (
                <Field
                  label="默认模型"
                  error={problemOf("defaultModel")?.message}
                >
                  <input
                    value={form.defaultModel}
                    list="api-service-models"
                    spellCheck={false}
                    onChange={(e) => change({ defaultModel: e.target.value })}
                  />
                </Field>
              )}
              {has("fallbackModel") && (
                <Field
                  label="备用模型（可选）"
                  hint="对话请求没有指定模型、且默认模型被限流、出错或不存在时，改用备用模型重试一次，并在结果中注明。凭据被拒绝或网络不通时不会重试。"
                  error={problemOf("fallbackModel")?.message}
                >
                  <input
                    value={form.fallbackModel}
                    list="api-service-models"
                    spellCheck={false}
                    onChange={(e) => change({ fallbackModel: e.target.value })}
                  />
                </Field>
              )}
              {has("defaultModel") && (
                <datalist id="api-service-models">
                  {modelOptions.map((model) => (
                    <option key={model} value={model} />
                  ))}
                </datalist>
              )}
              {has("capabilities") && (
                <fieldset className="settings-fieldset">
                  <legend>能力类型</legend>
                  {customCapabilities.map(([id, label, note]) => (
                    <label className="checkbox-label" key={id}>
                      <input
                        type="checkbox"
                        checked={form.capabilities.includes(id)}
                        onChange={(e) =>
                          change({
                            capabilities: e.target.checked
                              ? [...form.capabilities, id]
                              : form.capabilities.filter(
                                  (capability) => capability !== id,
                                ),
                          })
                        }
                      />
                      {label}
                      <small>{note}</small>
                    </label>
                  ))}
                  {problemOf("capabilities") && (
                    <span className="field-error" role="alert">
                      {problemOf("capabilities")?.message}
                    </span>
                  )}
                </fieldset>
              )}
              {has("timeoutSeconds") && (
                <Field
                  label="超时（秒，3–600）"
                  hint="用于连接测试和翻译（翻译最长等待 120 秒）；对话请求至少等待 120 秒。"
                  error={problemOf("timeoutSeconds")?.message}
                >
                  <input
                    type="number"
                    min={3}
                    max={600}
                    value={form.timeoutSeconds}
                    onChange={(e) => change({ timeoutSeconds: e.target.value })}
                  />
                </Field>
              )}
              {refused &&
                !providerFields(form.type).includes(refused.field) &&
                refused.field !== "id" && (
                  <p className="settings-alert" role="alert">
                    未保存：{refused.message}
                  </p>
                )}
              {destinationWarning && (
                <p className="settings-callout" role="alert">
                  {destinationWarning}
                </p>
              )}
              <div className="toolbar">
                <Button
                  variant="primary"
                  disabled={working || !dirty}
                  onClick={() => void save()}
                >
                  {busy === "save"
                    ? "正在保存…"
                    : form.isNew
                      ? "添加服务"
                      : dirty
                        ? "保存配置"
                        : "配置已保存"}
                </Button>
                {dirty && !form.isNew && (
                  <Button
                    disabled={working}
                    onClick={() => show(form.id, items)}
                  >
                    放弃修改
                  </Button>
                )}
                {form.isNew && (
                  <Button
                    disabled={working}
                    onClick={() => show(undefined, items)}
                  >
                    取消
                  </Button>
                )}
              </div>

              {provider && (
                <>
                  <h4>限制与费用</h4>
                  <p>{provider.costNote}</p>
                  {(provider.capabilities || []).includes("chat") && (
                    <p className="muted">
                      对话请求消耗该服务的 API
                      额度；每个任务开始前都会请你确认是否使用这项服务。
                    </p>
                  )}
                  {(provider.capabilities || []).includes("translate") && (
                    <p className="muted">
                      被选为翻译服务后，每次划词翻译都会把所选文本发送给它并计入用量；相同文本的译文会被缓存，不重复发送。
                    </p>
                  )}
                </>
              )}

              {provider && keyName && (
                <>
                  <h4>{keyName}</h4>
                  {inherited && (
                    <p className="settings-callout" role="alert">
                      {inherited}
                    </p>
                  )}
                  <p>
                    <StatusBadge
                      tone={provider.hasKey ? "success" : "warning"}
                      label={provider.hasKey ? "已保存（不显示）" : "尚未填写"}
                    />
                    <span className="muted">
                      {" "}
                      保存位置：{storageLabel(listing?.secretStorage)}
                    </span>
                  </p>
                  <div className="settings-field">
                    <label htmlFor={keyInputId}>
                      {provider.hasKey ? `替换${keyName}` : `填写${keyName}`}
                    </label>
                    <div className="path-field">
                      <input
                        id={keyInputId}
                        ref={keyInput}
                        type="password"
                        autoComplete="off"
                        spellCheck={false}
                        maxLength={2048}
                        placeholder="只写入，不回显"
                        aria-describedby={`${keyInputId}-hint`}
                        onInput={(e) => {
                          setKeyTyped(Boolean(e.currentTarget.value.trim()));
                          setKeyError("");
                        }}
                      />
                      <Button
                        disabled={working || !keyTyped}
                        onClick={() => void saveKey()}
                      >
                        {busy === "key"
                          ? "正在保存…"
                          : provider.hasKey
                            ? "替换密钥"
                            : "保存密钥"}
                      </Button>
                      <Button
                        variant="danger"
                        disabled={working || !provider.hasKey}
                        onClick={() => setPending({ kind: "clear-key" })}
                      >
                        清除密钥
                      </Button>
                    </div>
                    <small id={`${keyInputId}-hint`}>
                      保存后不再显示，也无法在这里查看；需要更换时直接填写新的密钥。
                    </small>
                  </div>
                  {keyError && (
                    <p className="settings-alert" role="alert">
                      密钥未保存：{keyError}
                    </p>
                  )}
                </>
              )}

              {provider && result && (
                <>
                  <h4>连接测试</h4>
                  <p>
                    <StatusBadge tone={result.tone} label={result.label} />
                  </p>
                  <p role="status">{result.detail}</p>
                  {freshResult?.status === "ok" &&
                    freshResult.result?.result && (
                      <p className="muted">
                        服务返回：
                        {String(freshResult.result.result).slice(0, 160)}
                      </p>
                    )}
                  <p className="muted">
                    只有实际发出请求并得到内容才算通过；保存了密钥或填好了地址并不代表可用。
                  </p>
                  <div className="toolbar">
                    <Button
                      icon="play"
                      disabled={working || dirty || provider.ready !== true}
                      onClick={() => setPending({ kind: "test" })}
                    >
                      {busy === "test" ? "正在测试…" : "测试连接"}
                    </Button>
                    {fallbackModel && (
                      <Button
                        disabled={working || dirty || provider.ready !== true}
                        onClick={() =>
                          setPending({ kind: "test", model: fallbackModel })
                        }
                      >
                        {busy === "test-fallback"
                          ? "正在测试…"
                          : "测试备用模型"}
                      </Button>
                    )}
                    {dirty && <span>先保存修改再测试</span>}
                    {!dirty && provider.ready !== true && (
                      <span>
                        还缺少{(provider.missing || []).join("、")}
                        ，补全后才能测试
                      </span>
                    )}
                  </div>
                  {fallbackResult && (
                    <p role="status">
                      备用模型 {fallbackModel}：{testView(fallbackResult).label}
                      。{testView(fallbackResult).detail}
                    </p>
                  )}
                </>
              )}

              {provider && (
                <div className="toolbar api-service-danger">
                  <Button
                    variant="danger"
                    disabled={working}
                    onClick={() => setPending({ kind: "delete" })}
                  >
                    {provider.builtin ? "恢复默认并清除密钥" : "删除此服务"}
                  </Button>
                </div>
              )}
            </>
          )}
        </div>
      </div>

      </>}
      {importPreview && <ProviderImportDialog preview={importPreview} onClose={() => setImportPreview(undefined)} onSaved={() => { setImportPreview(undefined); void reload(); onNotice("所选供应商已保存，未发送发现或测试请求。"); }} onBackgroundSaved={() => { void reload(); onNotice("此前确认的供应商已保存，当前导入预览仍保留。"); }} />}
      {importTemplate && <Dialog title="Workbench v1 无密钥模板" onClose={() => setImportTemplate(undefined)}><p>复制内容保存为 UTF-8 JSON，填写你选择的地址与模型名，再从文件导入。凭据可在连接页单独绑定。</p><pre className="provider-template">{JSON.stringify(importTemplate,null,2)}</pre><Button onClick={()=>setImportTemplate(undefined)}>关闭</Button></Dialog>}
      {pending?.kind === "discard" && (
        <ConfirmDialog
          title="放弃未保存的修改？"
          confirmLabel="放弃修改"
          danger
          onCancel={() => setPending(undefined)}
          onConfirm={() => void confirmed(pending)}
        >
          <p>当前服务的修改还没有保存。</p>
        </ConfirmDialog>
      )}
      {pending?.kind === "test" && provider && (
        <ConfirmDialog
          title={`测试“${provider.name}”的连接`}
          confirmLabel="发送测试请求"
          onCancel={() => setPending(undefined)}
          onConfirm={() => void confirmed(pending)}
        >
          <p>{testNotice(provider, pending.model)}</p>
          <p className="muted">{provider.costNote}</p>
        </ConfirmDialog>
      )}
      {pending?.kind === "clear-key" && provider && (
        <ConfirmDialog
          title={`清除“${provider.name}”的密钥？`}
          confirmLabel="清除密钥"
          danger
          onCancel={() => setPending(undefined)}
          onConfirm={() => void confirmed(pending)}
        >
          <p>
            密钥将从 {storageLabel(listing?.secretStorage)}
            中删除。之后需要重新填写才能使用此服务。
          </p>
          <p className="muted">
            密钥按服务保存在这台电脑上：清除后，本机其他工作区中的同一项服务也不再有密钥。
          </p>
        </ConfirmDialog>
      )}
      {pending?.kind === "delete" && provider && (
        <ConfirmDialog
          title={
            provider.builtin
              ? `恢复“${provider.name}”的默认设置？`
              : `删除“${provider.name}”？`
          }
          confirmLabel={provider.builtin ? "恢复默认" : "删除服务"}
          danger
          onCancel={() => setPending(undefined)}
          onConfirm={() => void confirmed(pending)}
        >
          <p>
            {provider.builtin
              ? "你为这项内置服务填写的地址等选项会被清除，保存的密钥也会一并删除。"
              : "这项服务的配置和保存的密钥都会被删除。选用了它的翻译或总结设置需要改选其他服务。"}
          </p>
          <p className="muted">
            配置只属于当前工作区；密钥按服务保存在这台电脑上，删除后本机其他工作区中的同一项服务也不再有密钥。
          </p>
        </ConfirmDialog>
      )}
    </section>
  );
}
