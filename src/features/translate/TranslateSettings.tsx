import { useEffect, useId, useRef, useState } from "react";
import { call, errorText, type Row } from "../../shared/api";
import { latestOnly, type WorkbenchHost } from "../../shared/contracts";
import { translateStore, useTranslate } from "./translate-service";
import {
  AUTO_TRANSLATE_MAX_CHARS,
  DEFAULT_TRANSLATE_SHORTCUT,
  GLOSSARY_LIMIT,
  glossaryText,
  parseGlossary,
  providerStatus,
  shortcutFromEvent,
  shortcutProblem,
  TRANSLATE_CACHE_LIMIT,
  TRANSLATE_FONT_SIZE,
  type ProviderOption,
  type TranslateLanguage,
  type TranslateSettings as Settings,
} from "./translate-state";
import "./translate.css";

type TestState =
  | { status: "running" }
  | { status: "ok"; text: string; at: string }
  | { status: "failed"; text: string; at: string };

const categoryNames: Record<string, string> = {
  auth: "密钥",
  quota: "额度",
  config: "配置",
  service: "服务端",
  timeout: "超时",
  network: "网络",
  unsupported: "不支持",
};
const cacheLimits = [50, 100, 200, 500, 1000, 2000, 5000];

function clock(value: unknown) {
  const date = new Date(String(value || ""));
  return Number.isNaN(date.getTime())
    ? ""
    : date.toLocaleTimeString("zh-CN", { hour12: false });
}

/**
 * Settings of selection translation. Mounted by the settings centre under "翻译".
 * Keys and addresses of the services are configured on the "API 服务" page; this panel
 * only shows whether a service is ready and tests it with a real request.
 */
export default function TranslateSettings({ host }: { host: WorkbenchHost }) {
  const snapshot = useTranslate();
  const { settings, translators, dictionaries } = snapshot;
  const [saving, setSaving] = useState("");
  const [tests, setTests] = useState<Record<string, TestState>>({});
  const [history, setHistory] = useState<Row>();
  const [historyError, setHistoryError] = useState("");
  const [clearing, setClearing] = useState(false);
  const [shortcutNote, setShortcutNote] = useState("");
  // The glossary as it is being edited; undefined while it follows what is stored.
  const [glossaryDraft, setGlossaryDraft] = useState<string>();
  const [glossaryProblems, setGlossaryProblems] = useState<string[]>([]);
  const historyGuard = useRef(latestOnly()),
    alive = useRef(true);
  const shortcutId = useId();

  async function loadHistory() {
    const ticket = historyGuard.current.next();
    try {
      const result = await call("translate.history", { limit: 8 });
      if (!historyGuard.current.isCurrent(ticket)) return;
      setHistory(result);
      setHistoryError("");
    } catch (error) {
      if (historyGuard.current.isCurrent(ticket))
        setHistoryError(errorText(error));
    }
  }
  useEffect(() => {
    alive.current = true;
    void translateStore.loadSettings();
    void translateStore.loadProviders();
    void loadHistory();
    return () => {
      alive.current = false;
      historyGuard.current.cancel();
    };
  }, []);

  async function save<K extends keyof Settings>(field: K, value: Settings[K]) {
    setSaving(field);
    try {
      await translateStore.save(field, value);
    } catch (error) {
      host.error("翻译设置未保存 · " + errorText(error));
    } finally {
      if (alive.current) setSaving("");
    }
  }
  async function test(option: ProviderOption) {
    setTests((old) => ({ ...old, [option.id]: { status: "running" } }));
    let next: TestState;
    try {
      const result: Row = await call("providers.test", { id: option.id });
      const at = clock(result.testedAt);
      const elapsed = Number.isFinite(result.elapsedMs)
        ? `，${result.elapsedMs} 毫秒`
        : "";
      next =
        result.status === "ok"
          ? {
              status: "ok",
              at,
              text: `实际请求成功${elapsed}：${result.result?.sample || ""} → ${result.result?.result || ""}`,
            }
          : {
              status: "failed",
              at,
              text: `实际请求失败（${categoryNames[result.category] || "原因未分类"}）：${result.message || "服务没有说明原因"}`,
            };
    } catch (error) {
      next = { status: "failed", at: "", text: errorText(error) };
    }
    if (!alive.current) return;
    setTests((old) => ({ ...old, [option.id]: next }));
    // Readiness may have changed on the API services page since the list was read.
    void translateStore.loadProviders();
  }
  async function saveGlossary() {
    const parsed = parseGlossary(glossaryDraft ?? "");
    setGlossaryProblems(parsed.problems);
    // Nothing is dropped silently: lines that cannot be used are corrected first.
    if (parsed.problems.length) return;
    setSaving("glossary");
    try {
      await translateStore.save("glossary", parsed.entries);
      if (alive.current) setGlossaryDraft(undefined);
      host.notice(`术语表已保存，共 ${parsed.entries.length} 条。`);
    } catch (error) {
      host.error("术语表未保存 · " + errorText(error));
    } finally {
      if (alive.current) setSaving("");
    }
  }
  async function clearCache() {
    if (
      !window.confirm(
        "清空全部翻译缓存？已缓存的译文和词典释义将被删除，相同文本之后会重新请求翻译服务。",
      )
    )
      return;
    setClearing(true);
    try {
      const result = await call("translate.history", { clear: true });
      host.notice(
        `已清空 ${result.cleared ?? 0} 条译文和 ${result.dictionaryCleared ?? 0} 条词典释义。`,
      );
      await loadHistory();
    } catch (error) {
      host.error("翻译缓存未清空 · " + errorText(error));
    } finally {
      if (alive.current) setClearing(false);
    }
  }

  const provider = translators.find(
    (option) => option.id === settings.provider,
  );
  const fallback = translators.find(
    (option) => option.id === settings.fallback,
  );
  const dictionary = dictionaries.find(
    (option) => option.id === settings.dictionaryProvider,
  );
  const services = [...translators, ...dictionaries];
  const unready = (option: ProviderOption | undefined, role: string) =>
    option && !option.ready ? (
      <p className="translate-warning" role="status">
        {role} {option.name} {providerStatus(option)}。
        <button onClick={() => host.openSettings("models")}>
          打开 API 服务设置
        </button>
      </p>
    ) : null;
  const check = (
    field: "enabled" | "popup" | "auto" | "cache",
    label: string,
    help: string,
  ) => (
    <div className="translate-option">
      <label className="translate-check">
        <input
          type="checkbox"
          checked={settings[field]}
          disabled={saving === field}
          onChange={(event) => void save(field, event.target.checked)}
        />
        {label}
      </label>
      <p className="translate-help">{help}</p>
    </div>
  );

  return (
    <div className="translate-settings">
      {snapshot.settingsError && (
        <p className="translate-warning" role="alert">
          翻译设置暂无法读取（{snapshot.settingsError}），下面显示的是
          {snapshot.settingsLoaded ? "上次读取到的设置" : "默认值"}。
          <button onClick={() => void translateStore.loadSettings()}>
            重新读取
          </button>
        </p>
      )}
      <fieldset>
        <legend>划词翻译</legend>
        {check(
          "enabled",
          "启用划词翻译",
          "在 PDF 阅读器中选中文本后，可点“翻译”或按快捷键。翻译不经过 Agent，也不写入 Agent 输入框。关闭后“翻译”和快捷键不再出现。",
        )}
        {check(
          "popup",
          "以浮窗显示译文",
          "浮窗出现在选区旁，可拖动、可按“归位”重新避开选区。关闭后译文显示在阅读区底部、选区操作栏上方。",
        )}
        {check(
          "auto",
          "选中文本后自动翻译",
          `每次选中文本都会立即向翻译服务发送请求并占用其额度；超过 ${AUTO_TRANSLATE_MAX_CHARS} 字的选区不会自动发送。`,
        )}
        <div className="translate-grid">
          <label className="translate-field">
            <span>译文字体大小</span>
            <select
              value={settings.fontSize}
              disabled={saving === "fontSize"}
              onChange={(event) =>
                void save("fontSize", Number(event.target.value))
              }
            >
              {Array.from(
                {
                  length: TRANSLATE_FONT_SIZE.max - TRANSLATE_FONT_SIZE.min + 1,
                },
                (_, index) => TRANSLATE_FONT_SIZE.min + index,
              ).map((size) => (
                <option key={size} value={size}>
                  {size} 像素
                  {size === TRANSLATE_FONT_SIZE.fallback ? "（默认）" : ""}
                </option>
              ))}
            </select>
          </label>
          <div className="translate-field">
            <label htmlFor={shortcutId}>翻译快捷键</label>
            <div className="translate-inline">
              <input
                id={shortcutId}
                readOnly
                value={settings.shortcut || "未设置"}
                title="聚焦后按下新的组合键"
                aria-describedby={shortcutId + "-help"}
                onKeyDown={(event) => {
                  if (["Tab", "Escape", "Enter"].includes(event.key)) return;
                  event.preventDefault();
                  event.stopPropagation();
                  if (["Control", "Alt", "Shift", "Meta"].includes(event.key))
                    return;
                  const pressed = shortcutFromEvent(event);
                  const problem = shortcutProblem(pressed || event.key);
                  setShortcutNote(problem);
                  if (pressed && !problem) void save("shortcut", pressed);
                }}
              />
              <button
                disabled={settings.shortcut === DEFAULT_TRANSLATE_SHORTCUT}
                onClick={() => {
                  setShortcutNote("");
                  void save("shortcut", DEFAULT_TRANSLATE_SHORTCUT);
                }}
              >
                恢复默认
              </button>
              <button
                disabled={!settings.shortcut}
                onClick={() => {
                  setShortcutNote("");
                  void save("shortcut", "");
                }}
              >
                停用
              </button>
            </div>
            <p className="translate-help" id={shortcutId + "-help"}>
              点击输入框后按下组合键即可修改。快捷键在 PDF
              阅读区有选中文本时生效。
            </p>
            {shortcutNote && (
              <p className="translate-warning" role="alert">
                {shortcutNote}
              </p>
            )}
          </div>
        </div>
      </fieldset>

      <fieldset>
        <legend>语言与服务</legend>
        <div className="translate-grid">
          <label className="translate-field">
            <span>源语言</span>
            <select
              value={settings.source}
              disabled={saving === "source"}
              onChange={(event) =>
                void save("source", event.target.value as TranslateLanguage)
              }
            >
              <option value="auto">自动检测</option>
              <option value="en">英文</option>
              <option value="zh">简体中文</option>
            </select>
          </label>
          <label className="translate-field">
            <span>目标语言</span>
            <select
              value={settings.target}
              disabled={saving === "target"}
              onChange={(event) =>
                void save("target", event.target.value as TranslateLanguage)
              }
            >
              <option value="auto">自动（英文译为中文，中文译为英文）</option>
              <option value="zh">简体中文</option>
              <option value="en">英文</option>
            </select>
          </label>
          <label className="translate-field">
            <span>默认翻译服务</span>
            <select
              value={settings.provider}
              disabled={saving === "provider"}
              onChange={(event) => void save("provider", event.target.value)}
            >
              {!provider && (
                <option value={settings.provider}>{settings.provider}</option>
              )}
              {translators.map((option) => (
                <option key={option.id} value={option.id}>
                  {option.name}
                  {option.ready ? "" : "（未配置）"}
                </option>
              ))}
            </select>
          </label>
          <label className="translate-field">
            <span>备用翻译服务</span>
            <select
              value={settings.fallback}
              disabled={saving === "fallback"}
              onChange={(event) => void save("fallback", event.target.value)}
            >
              <option value="">不使用</option>
              {settings.fallback && !fallback && (
                <option value={settings.fallback}>{settings.fallback}</option>
              )}
              {translators
                .filter((option) => option.id !== settings.provider)
                .map((option) => (
                  <option key={option.id} value={option.id}>
                    {option.name}
                    {option.ready ? "" : "（未配置）"}
                  </option>
                ))}
            </select>
          </label>
          <label className="translate-field">
            <span>词典服务（单个英文单词）</span>
            <select
              value={settings.dictionary ? settings.dictionaryProvider : ""}
              disabled={
                saving === "dictionary" || saving === "dictionaryProvider"
              }
              onChange={(event) => {
                const id = event.target.value;
                if (!id) return void save("dictionary", false);
                void (async () => {
                  await save("dictionaryProvider", id);
                  await save("dictionary", true);
                })();
              }}
            >
              <option value="">不查词典</option>
              {settings.dictionary && !dictionary && (
                <option value={settings.dictionaryProvider}>
                  {settings.dictionaryProvider}
                </option>
              )}
              {dictionaries.map((option) => (
                <option key={option.id} value={option.id}>
                  {option.name}
                </option>
              ))}
            </select>
          </label>
        </div>
        {unready(provider, "默认翻译服务")}
        {unready(fallback, "备用翻译服务")}
        {settings.source !== "auto" && settings.source === settings.target && (
          <p className="translate-help">
            源语言与目标语言相同时，按互译方向翻译（英文译为中文，中文译为英文）。
          </p>
        )}
        <p className="translate-help">
          当前支持英文与简体中文互译。默认服务失败时会自动改用备用服务一次，并在结果中说明。选中单个英文单词时同时显示词典的音标、词性和释义。
        </p>
      </fieldset>

      <fieldset>
        <legend>术语表</legend>
        <p className="translate-help">
          每行一条“英文术语 =
          中文译名”。翻译时术语按整词匹配（不区分大小写），直接使用这里的译名，翻译服务不会改写；中译英时反向使用。只由术语和公式组成的选区直接给出译名，不发送请求。以
          # 开头的行是备注，不会保存。最多 {GLOSSARY_LIMIT}{" "}
          条。术语和译名不能含希腊字母、数学符号或
          $：这些字符按公式保护，含有它们的术语匹配不到原文，保存时会逐行指出。
        </p>
        <textarea
          className="translate-glossary"
          aria-label="术语表，每行一条：英文术语 = 中文译名"
          rows={6}
          spellCheck={false}
          placeholder={"posterior distribution = 后验分布\nply = 铺层"}
          value={glossaryDraft ?? glossaryText(settings.glossary)}
          onChange={(event) => {
            setGlossaryDraft(event.target.value);
            setGlossaryProblems([]);
          }}
        />
        <div className="translate-inline">
          <button
            className="btn-primary"
            disabled={glossaryDraft === undefined || saving === "glossary"}
            onClick={() => void saveGlossary()}
          >
            {saving === "glossary" ? "正在保存…" : "保存术语表"}
          </button>
          <button
            disabled={glossaryDraft === undefined || saving === "glossary"}
            onClick={() => {
              setGlossaryDraft(undefined);
              setGlossaryProblems([]);
            }}
          >
            放弃修改
          </button>
          <span role="status">
            已保存 {settings.glossary.length} 条
            {glossaryDraft === undefined ? "" : "；有未保存的修改"}
          </span>
        </div>
        {glossaryProblems.length > 0 && (
          <div className="translate-warning" role="alert">
            <span>未保存。请先修正以下各行：</span>
            <ul>
              {glossaryProblems.map((problem, index) => (
                <li key={index}>{problem}</li>
              ))}
            </ul>
          </div>
        )}
      </fieldset>

      <fieldset>
        <legend>结果缓存</legend>
        {check(
          "cache",
          "缓存翻译结果",
          "相同文本、语言方向和服务的译文直接取自本机工作区数据库，不再发送请求，也不占用额度。关闭后既不读取也不保存。",
        )}
        <div className="translate-grid">
          <label className="translate-field">
            <span>最多保留的译文条数</span>
            <select
              value={settings.cacheLimit}
              disabled={saving === "cacheLimit" || !settings.cache}
              onChange={(event) =>
                void save("cacheLimit", Number(event.target.value))
              }
            >
              {[...new Set([...cacheLimits, settings.cacheLimit])]
                .filter(
                  (limit) =>
                    limit >= TRANSLATE_CACHE_LIMIT.min &&
                    limit <= TRANSLATE_CACHE_LIMIT.max,
                )
                .sort((a, b) => a - b)
                .map((limit) => (
                  <option key={limit} value={limit}>
                    {limit} 条
                  </option>
                ))}
            </select>
          </label>
          <div className="translate-field">
            <span>当前缓存</span>
            <div className="translate-inline">
              <span role="status">
                {historyError
                  ? "暂无法读取：" + historyError
                  : history
                    ? `${history.total ?? 0} 条译文，${history.dictionaryEntries ?? 0} 条词典释义`
                    : "正在读取…"}
              </span>
              <button
                disabled={
                  clearing ||
                  !history ||
                  !(Number(history.total) + Number(history.dictionaryEntries))
                }
                onClick={() => void clearCache()}
              >
                {clearing ? "正在清空…" : "清空缓存"}
              </button>
              <button onClick={() => void loadHistory()}>刷新</button>
            </div>
          </div>
        </div>
        {Boolean(history?.items?.length) && (
          <details className="translate-history">
            <summary>最近缓存的译文</summary>
            <ul>
              {(history!.items as Row[]).map((item, index) => (
                <li key={index}>
                  <span title={String(item.text || "")}>
                    {String(item.text || "")}
                  </span>
                  <span title={String(item.translated || "")}>
                    {String(item.translated || "")}
                  </span>
                  <small>
                    {item.providerName || item.provider} ·{" "}
                    {clock(item.createdAt)}
                  </small>
                </li>
              ))}
            </ul>
          </details>
        )}
      </fieldset>

      <fieldset>
        <legend>翻译服务的状态与测试</legend>
        <p className="translate-help">
          翻译时，选中的文本会经网络发送到所用的服务；公式和数学符号先换成占位符，译文返回后再还原。“测试”会发出一次真实请求并显示实际结果，收费服务会因此计入少量用量。密钥与地址在“API
          服务”页面配置。
        </p>
        {snapshot.providersError && (
          <p className="translate-warning" role="alert">
            服务列表暂无法读取：{snapshot.providersError}
          </p>
        )}
        {!snapshot.providersLoaded && !snapshot.providersError && (
          <p className="translate-help" role="status">
            正在读取服务列表…
          </p>
        )}
        <ul className="translate-services">
          {services.map((option) => {
            const state = tests[option.id];
            return (
              <li key={option.id} className="translate-service">
                <div className="translate-service-heading">
                  <strong title={option.name}>{option.name}</strong>
                  <span
                    className="translate-badge"
                    data-ready={option.ready ? "true" : "false"}
                  >
                    {providerStatus(option)}
                  </span>
                  {option.id === settings.provider && (
                    <span className="translate-badge">默认</span>
                  )}
                  {option.id === settings.fallback && (
                    <span className="translate-badge">备用</span>
                  )}
                  {settings.dictionary &&
                    option.id === settings.dictionaryProvider && (
                      <span className="translate-badge">词典</span>
                    )}
                </div>
                <div className="translate-service-actions">
                  <button
                    disabled={state?.status === "running"}
                    title="发出一次真实请求并显示结果"
                    onClick={() => void test(option)}
                  >
                    {state?.status === "running" ? "正在测试…" : "测试"}
                  </button>
                  <button onClick={() => host.openSettings("models")}>
                    配置
                  </button>
                </div>
                <p className="translate-help">{option.costNote}</p>
                {state && state.status !== "running" && (
                  <p
                    className="translate-test"
                    data-status={state.status}
                    role="status"
                  >
                    {state.text}
                    {state.at && <small>（{state.at}）</small>}
                  </p>
                )}
              </li>
            );
          })}
        </ul>
        {snapshot.providersNotice && (
          <p className="translate-help">{snapshot.providersNotice}</p>
        )}
        <p className="translate-help">
          未提供腾讯翻译。词典使用 Free Dictionary；有道智云接口不用于词典查询。
        </p>
      </fieldset>
    </div>
  );
}
