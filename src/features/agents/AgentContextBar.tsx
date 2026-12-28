import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { latestOnly, type WorkbenchHost } from "../../shared/contracts";
import { StatusIndicator } from "../../shared/ui";
import { PAPER_MATERIALS_CHANGED, materialChangeAffects, type PaperMaterialsChange } from "../../shared/material-events";
import { getWorkspaceIdentity } from "../../shared/api";
import {
  ContextEmptyError,
  askInput,
  budgetPresets,
  contextBudget,
  maxCharacterChoices,
  perPaperChoices,
  checkScope,
  choiceId,
  paperToPickFor,
  parseBudgetId,
  prepareAsk,
  resolveScope,
  restoreSource,
  scopeChoices,
  specifyAttachment,
  withReceipt,
  withoutSelection,
  type AgentContextValue,
  type ContextRecord,
  type CoreCall,
  type PreparedAsk,
  type ScopeOptions,
} from "./agent-context";
import ContextSources from "./ContextSources";
import { contextHeadingSummary, selectionFullTextValue, selectionScopeState } from "./context-controls";
import {
  materialCoverage,
  performSourceAction,
  summaryLine,
  type ContextNotice,
  type SourceAction,
} from "./context-view";
import "./agent-context.css";

export type AgentContextBarProps = {
  /** Scope, attachment choices, exclusions and budget. Owned by the shell. */
  value: AgentContextValue;
  onChange: (value: AgentContextValue) => void;
  /** What is in front of the user right now. */
  options: ScopeOptions;
  /** The question being typed; a preview is made for it. */
  question: string;
  /** `call` of `src/shared/api`. */
  call: CoreCall;
  host: Pick<
    WorkbenchHost,
    "pickAttachment" | "openAttachment" | "openPaper" | "openLink" | "notice" | "error"
  >;
  /** True while the agent prepares or answers: the context of a running turn is fixed. */
  disabled?: boolean;
  /** A finished preview. Pass it to `prepareForSend` so that what was shown is what is sent. */
  onPrepared?: (prepared: PreparedAsk) => void;
  /** Drops the reader selection from the context. Absent: no such control. */
  onClearSelection?: () => void;
  /** Check a narrow scope as soon as it is chosen (default). Wide scopes are checked on request. */
  autoCheck?: boolean;
};

type Props = AgentContextBarProps;
type Shown = { kind: "check" | "preview"; record: ContextRecord; question: string };

const PURPOSE = "用于询问 Agent";
const messageOf = (error: unknown) =>
  typeof error === "string" ? error : error instanceof Error ? error.message : String(error);
const short = (text: string, length: number) => {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > length ? flat.slice(0, length - 1) + "…" : flat;
};

export function AgentContextHeading({ value, options }: Pick<Props, "value" | "options">) {
  const summary = contextHeadingSummary(value, options);
  const selectionOnly = selectionScopeState(value, options).onlySelection;
  return (
    <span className="acx-scope-heading">
      <span className="acx-heading-scope" title={summary.detail}>
        {summary.scope}{summary.selectionIncluded && !selectionOnly ? " + 已加入选区" : ""}
      </span>
      {summary.exclusionLabel && <span className="acx-heading-adjustment" title={summary.exclusionDetail}>{summary.exclusionLabel}</span>}
      {summary.problem && <span className="acx-heading-problem" title={summary.problem}>范围异常</span>}
    </span>
  );
}

/** The existing editor floats above its summary and closes after the shell changes its send/session key. */
export function AgentContextDisclosure({ closeKey, children, ...props }: Props & { closeKey?: string | number; children?: ReactNode }) {
  const disclosure = useRef<HTMLDetailsElement>(null);
  const lastCloseKey = useRef(closeKey);
  const close = (focus = false) => {
    if (!disclosure.current) return;
    disclosure.current.open = false;
    if (focus) disclosure.current.querySelector<HTMLElement>("summary")?.focus();
  };
  useEffect(() => {
    if (lastCloseKey.current === closeKey) return;
    lastCloseKey.current = closeKey;
    close();
  }, [closeKey]);
  useEffect(() => {
    const outside = (event: PointerEvent) => {
      if (event.target instanceof Node && !disclosure.current?.contains(event.target)) close();
    };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  }, []);
  return <details className="agent-context-disclosure" ref={disclosure} onKeyDown={event => {
    if (event.key !== "Escape" || !disclosure.current?.open) return;
    event.preventDefault(); event.stopPropagation(); close(true);
  }}>
    <summary><AgentContextHeading value={props.value} options={props.options} /></summary>
    <div className="agent-context-popover" role="region" aria-label="本次任务资料">
      <div className="agent-context-popover-heading"><strong>本次任务资料</strong><button type="button" aria-label="关闭本次任务资料" onClick={() => close(true)}>×</button></div>
      {children}
      <AgentContextBar {...props} />
    </div>
  </details>;
}

export function AgentMaterialsSummary({ record }: { record: ContextRecord }) {
  const coverage = materialCoverage(record);
  return <section className="acx-material-summary" aria-label="本次资料完整度" data-tone={coverage.partial ? "warn" : undefined}>
    <dl>
      <div><dt>已关联文献</dt><dd>{coverage.linkedPapers} 篇</dd></div>
      <div><dt>可检索全文</dt><dd>{coverage.searchablePapers} 篇</dd></div>
      <div><dt>本次提供正文片段</dt><dd>{coverage.providedTextPapers} 篇</dd></div>
      <div><dt>{coverage.checkedOnly ? "仅有摘要" : "本次摘要"}</dt><dd>{coverage.abstractPapers} 篇</dd></div>
      <div><dt>读取失败</dt><dd>{coverage.failedPapers} 篇</dd></div>
      <div><dt>未提供资料</dt><dd>{coverage.unprovidedPapers} 篇</dd></div>
    </dl>
    <p>{coverage.detail}</p>
  </section>;
}

function positionSelectionPreview(disclosure: HTMLDetailsElement | null) {
  if (!disclosure?.open) return;
  const panel = disclosure.querySelector<HTMLElement>(".agent-selection-options");
  if (!panel) return;
  const anchor = disclosure.getBoundingClientRect();
  const above = anchor.top - 8, below = window.innerHeight - anchor.bottom - 8;
  const up = above >= Math.min(panel.scrollHeight, 240) || above > below;
  disclosure.dataset.side = up ? "up" : "down";
  panel.style.maxHeight = `${Math.max(0, Math.min(240, up ? above : below))}px`;
}

export function AgentSelectionShortcut({
  value, options, onChange, disabled = false,
  onLocate, onClear,
}: Pick<Props, "value" | "options" | "onChange" | "disabled"> & { onLocate?(): void; onClear?(): void }) {
  const disclosure = useRef<HTMLDetailsElement>(null);
  useEffect(() => {
    const position = () => positionSelectionPreview(disclosure.current);
    const outside = (event: PointerEvent) => {
      if (event.target instanceof Node && disclosure.current && !disclosure.current.contains(event.target)) disclosure.current.open = false;
    };
    window.addEventListener("resize", position);
    document.addEventListener("pointerdown", outside);
    return () => { window.removeEventListener("resize", position); document.removeEventListener("pointerdown", outside); };
  }, []);
  const resolved = resolveScope(value, options);
  const selection = options.selection;
  if (!selection) return null;
  const selectedScope = selectionScopeState(value, options);
  const fullText = selectionFullTextValue(value, options);
  const page = Number.isInteger(selection.page) && selection.page > 0 ? `第 ${selection.page} 页` : "页码未知";
  const close = () => {
    if (!disclosure.current) return;
    disclosure.current.open = false;
    disclosure.current.querySelector<HTMLElement>("summary")?.focus();
  };
  return (
    <div className="agent-selection-shortcut" role="status">
      <details ref={disclosure} className="agent-selection-preview" onToggle={() => positionSelectionPreview(disclosure.current)} onKeyDown={event => {
        if (event.key !== "Escape" || event.nativeEvent.isComposing || !disclosure.current?.open) return;
        event.preventDefault(); event.stopPropagation(); close();
      }}>
      <summary title={selection.quote}>{resolved.mode === "none" ? "保留的选区" : "已加入选区"}：{page} · {short(selection.quote, 48)}</summary>
      <div className="agent-selection-options">
      <p>{selection.quote}</p>
      <div className="agent-selection-scope-switch" role="group" aria-label="选区提问范围">
        <button type="button" disabled={disabled} aria-pressed={selectedScope.onlySelection}
          title="只使用已加入的原文选区，保留其他资料设置"
          onClick={() => { if (!disabled) { onChange({ ...value, scope: { mode: "selection" } }); close(); } }}>只问这段</button>
        <button type="button" disabled={disabled || !fullText} aria-pressed={selectedScope.fullText}
          title={fullText ? `结合此选区所属附件的全文：${selection.title || selection.paperId} · ${selection.attachmentKey}；恢复使用该附件。` : "选区没有保存附件标识；重新选择这篇原文的段落后可结合全文。"}
          onClick={() => { if (fullText && !disabled) { onChange(fullText); close(); } }}>结合全文</button>
      </div>
      </div>
      </details>
      {onLocate && <button type="button" onClick={onLocate}>原文</button>}
      {onClear && <button type="button" aria-label="移除已加入的选区" disabled={disabled} onClick={onClear}>×</button>}
    </div>
  );
}

/**
 * The controls above the question box: what the question is asked about, how much may be
 * sent, and — before sending — which sources that means and what would be provided.
 */
export default function AgentContextBar({
  value,
  onChange,
  options,
  question,
  call,
  host,
  disabled = false,
  onPrepared,
  onClearSelection,
  autoCheck = true,
}: Props) {
  const [shown, setShown] = useState<Shown>();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState<"" | "check" | "preview">("");
  const [failure, setFailure] = useState("");
  const [refresh, setRefresh] = useState(0);
  const guard = useRef(latestOnly());
  const latest = useRef({ value, options, question, onChange, disabled });
  latest.current = { value, options, question, onChange, disabled };

  const resolved = resolveScope(value, options);
  const choices = scopeChoices(value, options);
  const selection = resolved.mode === "none" ? undefined : options.selection;
  // The scope itself, without the adjustments made to it (exclusions, choices, budget).
  const scopeIdentity = JSON.stringify([
    resolved.scope ?? null,
    selection ? [selection.paperId, selection.attachmentKey, selection.page, selection.quote] : null,
  ]);
  // Everything a scope check depends on. A change makes what is shown obsolete.
  const scopeKey = JSON.stringify([
    scopeIdentity,
    value.excluded.map((entry) => `${entry.paperId}::${entry.attachmentKey ?? ""}`),
    value.picks,
    value.budget,
    value.readingBudget,
  ]);
  // Which list was open, and for which scope: an adjustment of that scope shows its result.
  const seen = useRef<{ identity: string; view: "" | "check" | "preview" }>({
    identity: scopeIdentity,
    view: "",
  });
  const scope = resolved.scope;
  const narrow =
    scope?.kind === "attachment" || (scope?.kind === "papers" && scope.items.length <= 3);
  const checkable = Boolean(scope) && scope?.kind !== "selection";

  async function runCheck() {
    const current = latest.current;
    if (current.disabled) return;
    const ticket = guard.current.next();
    setBusy("check");
    setFailure("");
    try {
      const record = await checkScope(call, askInput(current.value, current.options, ""));
      if (guard.current.isCurrent(ticket) && !latest.current.disabled) setShown({ kind: "check", record, question: "" });
    } catch (error) {
      if (guard.current.isCurrent(ticket) && !latest.current.disabled) setFailure(messageOf(error));
    } finally {
      if (guard.current.isCurrent(ticket)) setBusy("");
    }
  }

  async function runPreview() {
    const current = latest.current;
    if (current.disabled) return;
    const asked = current.question.trim();
    const ticket = guard.current.next();
    setBusy("preview");
    setFailure("");
    try {
      const prepared = await prepareAsk(
        call,
        askInput(current.value, current.options, current.question),
      );
      if (!guard.current.isCurrent(ticket) || latest.current.disabled) return;
      let record = prepared.record;
      try {
        // The runtime composes the prompt; its count is the size that will be sent.
        record = withReceipt(
          record,
          await call("agent.prompt", { text: prepared.text, context: prepared.context }),
        );
      } catch {
        // Without the runtime the evidence is still shown, without the prompt size.
      }
      if (!guard.current.isCurrent(ticket) || latest.current.disabled) return;
      setShown({ kind: "preview", record, question: asked });
      setOpen(true);
      onPrepared?.({ ...prepared, record });
    } catch (error) {
      if (!guard.current.isCurrent(ticket) || latest.current.disabled) return;
      // Nothing to provide: the sources and the reasons are shown, with their next steps.
      if (error instanceof ContextEmptyError) {
        setShown({ kind: "preview", record: error.record, question: asked });
        setOpen(true);
      }
      setFailure(messageOf(error));
    } finally {
      if (guard.current.isCurrent(ticket)) setBusy("");
    }
  }

  useEffect(() => {
    // Whatever was shown belongs to another scope now; an answer still on its way is dropped.
    guard.current.cancel();
    setShown(undefined);
    setOpen(false);
    setFailure("");
    setBusy("");
    if (disabled) {
      seen.current = { identity: scopeIdentity, view: "" };
      return;
    }
    // The same scope with a source left out, an attachment chosen or another budget: the
    // list that was open is made again, so the step shows its result. Another scope starts over.
    const repeat = seen.current.identity === scopeIdentity ? seen.current.view : "";
    seen.current = { identity: scopeIdentity, view: repeat };
    if (repeat === "preview" && latest.current.question.trim()) {
      void runPreview();
      return;
    }
    if (!checkable || !(repeat || (autoCheck && narrow))) return;
    if (repeat) setOpen(true);
    const timer = setTimeout(() => void runCheck(), repeat ? 0 : 400);
    return () => clearTimeout(timer);
  }, [scopeKey, refresh, autoCheck, disabled]);
  // Declared after the effect above, which reads what was open before the change.
  useEffect(() => {
    if (shown) seen.current = { identity: scopeIdentity, view: open ? shown.kind : "" };
  }, [shown, open]);
  useEffect(() => () => guard.current.cancel(), []);
  useEffect(() => {
    const changed = (event: Event) => {
      const change = (event as CustomEvent<PaperMaterialsChange>).detail;
      const scope = resolveScope(latest.current.value, latest.current.options).scope;
      if (change && (!change.workspaceId || change.workspaceId === getWorkspaceIdentity()) && materialChangeAffects(scope, change.paperId)) setRefresh(count => count + 1);
    };
    window.addEventListener(PAPER_MATERIALS_CHANGED, changed);
    return () => window.removeEventListener(PAPER_MATERIALS_CHANGED, changed);
  }, []);

  async function chooseScope(id: string) {
    if (latest.current.disabled) return;
    if (id !== "pick-attachment") {
      const choice = choices.find((entry) => entry.id === id);
      if (choice?.mode) onChange({ ...value, scope: choice.mode });
      return;
    }
    const paper = paperToPickFor(options);
    if (!paper) {
      host.error("先打开或选中一篇文献，再指定附件。");
      return;
    }
    try {
      const ref = await host.pickAttachment(paper.paperId, PURPOSE);
      const current = latest.current;
      if (ref && !current.disabled) current.onChange(specifyAttachment(current.value, ref, paper.title));
    } catch (error) {
      host.error(messageOf(error));
    } finally {
      // The selector shows the scope in effect again when nothing was picked.
      setRefresh((count) => count + 1);
    }
  }

  async function act(action: SourceAction) {
    if (latest.current.disabled) return;
    try {
      const outcome = await performSourceAction(
        action,
        { call, pickAttachment: host.pickAttachment, current: () => latest.current },
        PURPOSE,
      );
      if (outcome.notice) host.notice(outcome.notice);
      if (outcome.value && !latest.current.disabled) latest.current.onChange(outcome.value);
      if (outcome.settingChanged) setRefresh((count) => count + 1);
    } catch (error) {
      host.error(messageOf(error));
    }
  }

  function noticeAction(action: NonNullable<ContextNotice["action"]>) {
    if (latest.current.disabled) return;
    if (action === "selection-only") {
      onChange({ ...value, scope: { mode: "selection" } });
      return;
    }
    const current = contextBudget(value);
    const maxCharacters = maxCharacterChoices.find(amount => amount > current.maxCharacters) ?? current.maxCharacters;
    const perPaper = perPaperChoices.find(amount => amount > current.perPaper) ?? current.perPaper;
    if (maxCharacters === current.maxCharacters && perPaper === current.perPaper) host.notice("已经是最大的资料预算；可以缩小范围或排除不需要的来源。");
    else onChange({ ...value, readingBudget: { maxCharacters, perPaper } });
  }

  const line = useMemo(() => (shown ? summaryLine(shown.record) : ""), [shown]);
  const questionChanged = shown?.kind === "preview" && shown.question !== question.trim();
  const picked = Object.keys(value.picks).length;
  return (
    <section className="acx-bar" aria-label="提供给 AI 的资料">
      <div className="acx-row">
        <label className="acx-scope">
          <span>使用资料</span>
          <select
            key={refresh}
            value={choiceId(value.scope)}
            disabled={disabled}
            onChange={(event) => void chooseScope(event.target.value)}
          >
            {choices.map((choice) => (
              <option key={choice.id} value={choice.id}>
                {choice.label}
                {choice.available ? "" : "（暂不可用）"}
              </option>
            ))}
          </select>
        </label>
      </div>
      <details className="acx-advanced">
        <summary>高级设置</summary>
        <label>
          <span>原文读取上限</span>
          <select
            aria-label="原文读取上限"
            value={value.budget}
            disabled={disabled}
            title="一次提问最多提供多少字符的原文，以及每篇文献最多几段"
            onChange={(event) =>
              onChange({ ...value, budget: parseBudgetId(event.target.value), readingBudget: undefined })
            }
          >
            {budgetPresets.map((preset) => (
              <option key={preset.id} value={preset.id}>
                {preset.label} · {preset.maxCharacters / 1000}k 字符 · 每篇 {preset.perPaper} 段
              </option>
            ))}
          </select>
        </label>
        <label>
          <span>每篇片段上限</span>
          <select aria-label="每篇片段上限" value={contextBudget(value).perPaper} disabled={disabled}
            onChange={event => onChange({ ...value, readingBudget: { ...value.readingBudget, perPaper: Number(event.target.value) } })}>
            {!perPaperChoices.some(amount => amount === contextBudget(value).perPaper) && <option value={contextBudget(value).perPaper}>继承预设 · {contextBudget(value).perPaper} 段</option>}
            {perPaperChoices.map(amount => <option key={amount} value={amount}>{amount} 段</option>)}
          </select>
        </label>
        <label>
          <span>原文字符上限</span>
          <select aria-label="原文字符上限" value={contextBudget(value).maxCharacters} disabled={disabled}
            onChange={event => onChange({ ...value, readingBudget: { ...value.readingBudget, maxCharacters: Number(event.target.value) } })}>
            {maxCharacterChoices.map(amount => <option key={amount} value={amount}>{amount / 1000}k 字符</option>)}
          </select>
        </label>
        <p>两项上限可独立调整，实际提供内容以资料预览为准。选择预设可恢复该预设的组合。</p>
      </details>

      {resolved.problem ? (
        <div className="acx-problem" role="status">
          {resolved.problem}
        </div>
      ) : (
        resolved.detail && (
          <div className="acx-detail" title={resolved.detail}>
            {resolved.detail}
          </div>
        )
      )}

      {selection && (
        <div className="acx-selection">
          <span title={selection.quote}>
            选区（第 {selection.page}
            {selection.endPage && selection.endPage !== selection.page
              ? `–${selection.endPage}`
              : ""}{" "}
            页）：{short(selection.quote, 80)}
          </span>
          {resolved.mode !== "selection" && (
            <button
              type="button"
              disabled={disabled}
              title="只把选中的原文交给 AI，不检索其他内容"
              onClick={() => onChange({ ...value, scope: { mode: "selection" } })}
            >
              仅用选区
            </button>
          )}
          {onClearSelection && (
            <button
              type="button"
              disabled={disabled}
              onClick={() => {
                // A selection-only scope has nothing left to refer to.
                const next = withoutSelection(value);
                if (next !== value) onChange(next);
                onClearSelection();
              }}
            >
              移除选区
            </button>
          )}
        </div>
      )}

      {(value.excluded.length > 0 || picked > 0) && (
        <ul className="acx-chips" aria-label="本次对来源的调整">
          {value.excluded.map((entry) => {
            const name = short(entry.title || entry.attachmentKey || entry.paperId, 28);
            return (
              <li key={`${entry.paperId}::${entry.attachmentKey ?? ""}`}>
                <span title={entry.title}>已排除：{name}</span>
                <button
                  type="button"
                  disabled={disabled}
                  aria-label={`恢复使用 ${name}`}
                  title="恢复使用"
                  onClick={() => onChange(restoreSource(value, entry))}
                >
                  ×
                </button>
              </li>
            );
          })}
          {picked > 0 && (
            <li>
              <span>已为 {picked} 篇文献指定附件</span>
              <button
                type="button"
                disabled={disabled}
                aria-label="清除指定的附件"
                title="清除指定的附件"
                onClick={() => onChange({ ...value, picks: {} })}
              >
                ×
              </button>
            </li>
          )}
        </ul>
      )}

      <div className="acx-row">
        <button
          type="button"
          disabled={disabled || !checkable || Boolean(resolved.problem) || busy !== ""}
          title="列出范围内的来源，以及每个来源能读到全文还是只有摘要；不需要先写问题"
          onClick={() => {
            setOpen(true);
            void runCheck();
          }}
        >
          检查范围
        </button>
        <button
          type="button"
          disabled={
            disabled || !question.trim() || Boolean(resolved.problem) || busy !== "" || resolved.mode === "none"
          }
          title="按当前问题检索，查看将提供给 AI 的原文；不会发送"
          onClick={() => void runPreview()}
        >
          预览将提供的资料
        </button>
        {busy && (
          <StatusIndicator
            status="loading"
            label={busy === "check" ? "正在检查范围" : "正在检索原文"}
          />
        )}
      </div>

      {failure && (
        <div className="acx-problem" role="alert">
          {failure}
        </div>
      )}

      {shown && (
        <>
          <AgentMaterialsSummary record={shown.record} />
          <div className="acx-status">
            <button type="button" aria-expanded={open} onClick={() => setOpen((state) => !state)}>
              {open ? "收起来源" : "查看来源"}
            </button>
            <span>
              {shown.kind === "preview" ? "预览" : "范围"}：{line}
            </span>
          </div>
          {questionChanged && (
            <div className="acx-stale">
              问题已经修改，下面是修改前的预览。发送时会按新的问题重新检索。
            </div>
          )}
          {open && (
            <div className="acx-preview">
              <ContextSources
                record={shown.record}
                host={host}
                onAction={(action) => void act(action)}
                onNotice={noticeAction}
                disabled={disabled}
              />
            </div>
          )}
        </>
      )}
    </section>
  );
}
