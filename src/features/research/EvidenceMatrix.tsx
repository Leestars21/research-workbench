import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { call as coreCall, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { latestOnly, type WorkbenchHost } from "../../shared/contracts";
import { evidenceWorkbook } from "../../shared/exporters";
import { Button, EmptyState, ErrorState, Icon, Progress, Tabs } from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import HelpTip from "../../shared/ui/HelpTip";
import AgentObjectReview from "../agents/AgentObjectReview";
import ModelRunActivity from "../agents/ModelRunActivity";
import SavedModelRunActivity from "../agents/SavedModelRunActivity";
import { researchArtifactTask } from "../agents/research-agent-tasks";
import { EvidenceLink } from "./EvidenceLink";
import { RoutePicker, noRoute, resolveRoute, type RouteChoice } from "./RoutePicker";
import { evidenceLocation } from "./evidence-ref.ts";
import {
  buildMatrix,
  cellStatuses,
  cellUpdate,
  exportRows,
  formatFieldLines,
  methodLabel,
  parseFieldLines,
  protectionOf,
  runExtraction,
  statusInfo,
  statusOf,
  summaryLines,
  type CellStatus,
  type ExtractionProgress,
  type ExtractionSummary,
  type FieldSpec,
} from "./evidence-matrix.ts";
import type { CoreCall, PaperBrief } from "./types.ts";
import "./research.css";

type Props = {
  host: WorkbenchHost;
  /** Papers ticked in the library list: the rows extraction works on. */
  checkedPaperIds: string[];
  /** Papers the shell knows, for titles. */
  papers?: PaperBrief[];
  /** Saves bytes through the shell's save dialog; without it the XLSX export is hidden. */
  exportFile?: (name: string, data: Uint8Array) => Promise<void>;
  /** Core access; defaults to the desktop bridge. */
  call?: CoreCall;
};

type Selection = { paperId: string; field: string; cellId?: string };
type Draft = { value: string; quote: string; page: string; attachmentKey: string };

const PAPER_STATES: Record<string, string> = {
  applied: "已提取",
  failed: "模型调用失败",
  skipped: "全部字段已有人工内容，未提取",
  "no-source": "没有可读的全文或摘要",
  "no-match": "全文中没有匹配的段落",
  unavailable: "无法读取",
  "not-run": "尚未处理",
};

function draftOf(cell: Row | undefined): Draft {
  return {
    value: cell?.value == null ? "" : String(cell.value),
    quote: cell?.quote == null ? "" : String(cell.quote),
    page: cell?.page == null ? "" : String(cell.page),
    attachmentKey: typeof cell?.attachmentKey === "string" ? cell.attachmentKey : "",
  };
}
function pageOf(text: string): { page: number | null } | { problem: string } {
  if (!text.trim()) return { page: null };
  const page = Number(text);
  return Number.isInteger(page) && page >= 1
    ? { page }
    : { problem: "页码必须是从 1 开始的整数；不知道页码时留空。" };
}

/**
 * The evidence matrix: papers × fields. A cell holds a value, the passage it rests on,
 * where that passage is, and one of six states. Keyword excerpts and AI extraction only
 * fill cells nobody has reviewed, edited or entered.
 */
export default function EvidenceMatrix({
  host,
  checkedPaperIds,
  papers = [],
  exportFile,
  call = coreCall,
}: Props) {
  const [cells, setCells] = useState<Row[]>([]);
  const [view, setView] = useState("matrix");
  const [loaded, setLoaded] = useState(false);
  const [fieldsText, setFieldsText] = useState("");
  const [savedFieldsText, setSavedFieldsText] = useState("");
  const [onlyChecked, setOnlyChecked] = useState(true);
  const [filter, setFilter] = useState<CellStatus | "all">("all");
  const [selection, setSelection] = useState<Selection>();
  const [draft, setDraft] = useState<Draft>(draftOf(undefined));
  const [base, setBase] = useState<Draft>(draftOf(undefined));
  const [confirmVerify, setConfirmVerify] = useState(false);
  const [absenceNote, setAbsenceNote] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState("");
  const [agentSaving, setAgentSaving] = useState(false);
  const [error, setError] = useState("");
  const [choice, setChoice] = useState<RouteChoice>(noRoute);
  const [rerun, setRerun] = useState<"unreviewed" | "missing">("unreviewed");
  const [progress, setProgress] = useState<ExtractionProgress>();
  const [summary, setSummary] = useState<ExtractionSummary>();
  const [extractionHistory, setExtractionHistory] = useState<Row[]>();
  const [historicalExtraction, setHistoricalExtraction] = useState<Row>();
  const [keywordReport, setKeywordReport] = useState<Row>();
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<Row[]>();
  const [hitField, setHitField] = useState("");
  const valueId = useId();
  const quoteId = useId();
  const loads = useRef(latestOnly());
  const stopRequested = useRef(false);
  const activeRequest = useRef("");
  const fieldDraft = useRef({ text: fieldsText, saved: savedFieldsText });
  fieldDraft.current = { text: fieldsText, saved: savedFieldsText };

  const fields: FieldSpec[] = useMemo(() => parseFieldLines(fieldsText), [fieldsText]);
  const checked = useMemo(() => [...new Set(checkedPaperIds.filter(Boolean))], [checkedPaperIds]);
  const titles = useMemo(
    () => Object.fromEntries(papers.filter((paper) => paper.title).map((paper) => [paper.id, String(paper.title)])),
    [papers],
  );

  const reload = useCallback(async () => {
    const ticket = loads.current.next();
    const result = await call("evidence.list");
    if (!loads.current.isCurrent(ticket)) return;
    setCells((result?.items || []) as Row[]);
    setLoaded(true);
  }, [call]);
  async function run<T>(name: string, action: () => Promise<T>): Promise<T | undefined> {
    setBusy(name);
    setError("");
    try {
      return await action();
    } catch (failure) {
      setError(`${name}：${errorText(failure)}`);
      return undefined;
    } finally {
      setBusy("");
    }
  }

  useEffect(() => {
    const guard = loads.current;
    void run("读取证据矩阵", async () => {
      const template = await call("evidence.fields.get");
      const text = formatFieldLines((template?.fields || []) as FieldSpec[]);
      setFieldsText(text);
      setSavedFieldsText(text);
      await reload();
    });
    return () => {
      guard.cancel();
      stopRequested.current = true;
      if (activeRequest.current) void host.models.cancel(activeRequest.current).catch(() => undefined);
    };
    // Runs once per mount; the shell remounts the view when the workspace changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const restricted = onlyChecked && checked.length > 0;
  const visibleCells = useMemo(
    () => (restricted ? cells.filter((cell) => checked.includes(String(cell.paperId))) : cells),
    [cells, restricted, checked],
  );
  const matrix = useMemo(
    () => buildMatrix(visibleCells, { fields: fields.map((field) => field.name), paperIds: checked, titles }),
    [visibleCells, fields, checked, titles],
  );
  const rows = matrix.rows.filter(
    (row) =>
      filter === "all" ||
      matrix.fields.some((field) => row.cells[field] && statusOf(row.cells[field] as Row) === filter),
  );
  const selectedRow = selection && matrix.rows.find((row) => row.paperId === selection.paperId);
  const selectedCell = selection
    ? cells.find((cell) => cell.id === selection.cellId) || selectedRow?.cells[selection.field]
    : undefined;
  const others = selection && selectedRow ? selectedRow.others[selection.field] || [] : [];
  // `base` is the stored content the draft started from; the draft is dirty once the user
  // changed it. A cell that is rewritten underneath (by an extraction) must never leave a
  // stale draft that looks like an edit.
  const dirty = !!selection && JSON.stringify(draft) !== JSON.stringify(base);
  useEffect(() => {
    const owner = getWorkspaceIdentity();
    let listening = true;
    const changed = (event: Event) => {
      const detail = (event as CustomEvent).detail;
      if (detail?.workspaceId !== owner || owner !== getWorkspaceIdentity() || detail.kind !== "evidence-matrix") return;
      void reload().catch(failure => setError(errorText(failure)));
      const draft = fieldDraft.current;
      if (draft.text !== draft.saved) return;
      void call("evidence.fields.get").then(template => {
        if (!listening || owner !== getWorkspaceIdentity() || fieldDraft.current.text !== draft.text || fieldDraft.current.saved !== draft.saved) return;
        const text = formatFieldLines((template.fields || []) as FieldSpec[]);
        setFieldsText(text); setSavedFieldsText(text);
      }).catch(failure => { if (listening && owner === getWorkspaceIdentity()) setError(errorText(failure)); });
    };
    window.addEventListener("rwb-business-artifact-saved", changed);
    return () => { listening = false; window.removeEventListener("rwb-business-artifact-saved", changed); };
  }, [call, reload]);
  const stored = JSON.stringify(draftOf(selectedCell));
  const changedUnderneath = !!selection && stored !== JSON.stringify(base);
  useEffect(() => {
    if (!selection || !changedUnderneath || dirty) return;
    // Nothing typed: follow the stored content.
    const fresh = draftOf(selectedCell);
    setBase(fresh);
    setDraft(fresh);
    setConfirmVerify(false);
    // `stored` stands for the content of the selected cell.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stored, changedUnderneath, dirty]);

  function select(next: Selection | undefined, cell?: Row) {
    const fresh = draftOf(cell);
    setSelection(next);
    setBase(fresh);
    setDraft(fresh);
    setConfirmVerify(false);
    setConfirmDelete(false);
    setAbsenceNote("");
  }
  function discardDraft() {
    const fresh = draftOf(selectedCell);
    setBase(fresh);
    setDraft(fresh);
    setConfirmVerify(false);
  }

  /* ----------------------------------------------------------------------- templates */

  async function saveFields() {
    await run("保存字段模板", async () => {
      const saved = await call("evidence.fields.set", { fields });
      const text = formatFieldLines((saved?.fields || []) as FieldSpec[]);
      setFieldsText(text);
      setSavedFieldsText(text);
      host.notice("字段模板已保存。");
    });
  }

  /* ---------------------------------------------------------------------- extraction */

  async function keywordExcerpts() {
    await run("关键词摘录", async () => {
      if (!checked.length) throw new Error("请先在文献库中勾选文献。");
      if (!fields.length) throw new Error("请先填写至少一个字段。");
      const result = await call("evidence.extract", { paperIds: checked, fields });
      setKeywordReport(result);
      await reload();
    });
  }
  async function aiExtraction() {
    if (progress) return;
    if (!checked.length) return setError("请先在文献库中勾选文献。");
    if (!fields.length) return setError("请先填写至少一个字段。");
    setError("");
    setSummary(undefined);
    stopRequested.current = false;
    try {
      const resolved = await resolveRoute(host.models, choice);
      if ("problem" in resolved) return setError(resolved.problem);
      setProgress({ phase: "preparing" });
      const done = await runExtraction(
        { call, models: host.models },
        {
          papers: checked,
          fields,
          route: resolved.route,
          generation: resolved.generation,
          costConfirmed: choice.costConfirmed,
          rerun,
          requestId: "evidence-ai-" + crypto.randomUUID(),
          shouldStop: () => stopRequested.current,
          onProgress: (next) => {
            activeRequest.current = next.phase === "extracting" ? next.requestId : "";
            setProgress(next);
          },
        },
      );
      setSummary(done);
    } catch (failure) {
      setError("AI 字段提取：" + errorText(failure));
    } finally {
      activeRequest.current = "";
      setProgress(undefined);
      // Consent to an API service's cost covers this batch only.
      setChoice((current) => ({ ...current, costConfirmed: false }));
      await reload().catch(() => undefined);
    }
  }
  function stopExtraction() {
    stopRequested.current = true;
    if (activeRequest.current) void host.models.cancel(activeRequest.current).catch(() => undefined);
  }

  /* --------------------------------------------------------------------------- cells */

  async function saveDraft(): Promise<Row | undefined> {
    if (!selection) return undefined;
    const parsed = pageOf(draft.page);
    if ("problem" in parsed) {
      setError(parsed.problem);
      return undefined;
    }
    return run("保存证据", async () => {
      const saved = await call(
        "evidence.save",
        cellUpdate(selectedCell, selection, {
          value: draft.value,
          quote: draft.quote,
          page: parsed.page,
          attachmentKey: draft.attachmentKey,
        }),
      );
      await reload();
      select({ paperId: selection.paperId, field: selection.field, cellId: saved.id }, saved);
      return saved as Row;
    });
  }
  async function review(action: "verify" | "not-reported" | "reopen") {
    if (!selection) return;
    // What is confirmed is what is on screen: unsaved edits are saved first.
    const cell = dirty || !selectedCell ? await saveDraft() : selectedCell;
    if (!cell?.id) return;
    await run("证据核验", async () => {
      const reviewed = await call("evidence.review", {
        id: cell.id,
        action,
        confirmed: true,
        note: action === "not-reported" ? absenceNote : undefined,
      });
      await reload();
      select({ paperId: selection.paperId, field: selection.field, cellId: reviewed.id }, reviewed);
    });
  }
  async function remove() {
    if (!selectedCell?.id) return;
    await run("删除证据", async () => {
      await call("evidence.delete", { id: selectedCell.id, confirmed: true });
      await reload();
      select(undefined);
    });
  }
  async function chooseAttachment() {
    if (!selection) return;
    const picked = await host.pickAttachment(selection.paperId, "用于记录这条证据的来源附件");
    if (picked) setDraft((current) => ({ ...current, attachmentKey: picked.attachmentKey }));
  }

  /* -------------------------------------------------------------------------- search */

  async function search() {
    await run("全文证据检索", async () => {
      if (!query.trim()) throw new Error("请输入检索词。");
      const found = await call("evidence.search", {
        query,
        paperIds: checked.length ? checked : undefined,
        limit: 12,
      });
      setHits((found?.items || []) as Row[]);
      if (!hitField && fields.length) setHitField(fields[0].name);
    });
  }
  async function addHit(hit: Row) {
    const field = hitField || fields[0]?.name;
    if (!field) return setError("请先填写至少一个字段。");
    await run("加入矩阵", async () => {
      const saved = await call("evidence.save", {
        paperId: hit.paperId,
        attachmentKey: hit.attachmentKey || undefined,
        field,
        value: "",
        quote: hit.quote,
        page: hit.page ?? null,
        parserPage: hit.parserPage ?? null,
        passageId: hit.id,
        section: hit.section,
        source: hit.source,
        parserVersion: hit.parserVersion,
        method: "manual",
        verification: "pending",
      });
      await reload();
      setOnlyChecked(false);
      select({ paperId: String(hit.paperId), field, cellId: saved.id }, saved);
      host.notice("原文已加入矩阵，请填写值。");
    });
  }

  /* -------------------------------------------------------------------------- export */

  async function exportTo(format: "csv" | "markdown" | "json" | "xlsx") {
    await run("导出证据", async () => {
      if (format === "xlsx") {
        if (!exportFile) return;
        await exportFile("evidence.xlsx", await evidenceWorkbook(exportRows(visibleCells)));
        return;
      }
      const result = await call("evidence.export", { format });
      host.notice(`已导出全部 ${result.count} 条证据：${result.path}`);
    });
  }

  const extracting = !!progress;
  const locked = extracting || !!busy || agentSaving;
  const modelCalls = checked.length;
  const progressText = !progress
    ? ""
    : progress.phase === "preparing"
      ? "正在检索各篇文献中与字段有关的原文…"
      : progress.phase === "extracting"
        ? `第 ${progress.index} / ${progress.total} 篇：等待模型提取《${progress.title}》`
        : `第 ${progress.index} / ${progress.total} 篇：正在核对并保存《${progress.title}》`;
  const progressValue =
    progress && progress.phase !== "preparing" && progress.total
      ? ((progress.index - (progress.phase === "saving" ? 0.3 : 1)) / progress.total) * 100
      : undefined;
  const info = selectedCell ? statusInfo(selectedCell) : undefined;
  const protection = selectedCell ? protectionOf(selectedCell) : undefined;

  return (
    <div className="section evidence-matrix">
      <div className="workspace-heading">
        <div>
          <h2>证据矩阵 <HelpTip label="证据矩阵">每个单元格保留值、原文摘录、附件、页码及核验状态。自动提取只填写没有人工内容的单元格。</HelpTip></h2>
        </div>
        <ActionMenu label="矩阵更多操作" iconOnly disabled={locked} actions={[{ id: "refresh", label: "刷新", icon: "refresh", run: () => void run("刷新", reload) }, ...(["csv", "markdown", "json"] as const).map(format => ({ id: format, label: `导出 ${format.toUpperCase()}`, icon: "export" as const, disabled: !cells.length, run: () => void exportTo(format) })), ...(exportFile ? [{ id: "xlsx", label: "导出当前显示为 XLSX", icon: "export" as const, disabled: !visibleCells.length, run: () => void exportTo("xlsx") }] : [])]} />
      </div>

      <div className="toolbar"><Button small disabled={locked} onClick={() => void host.openAgentTask(researchArtifactTask(getWorkspaceIdentity() || "", { module: "research", objectId: "evidence-matrix" }, "证据矩阵 · 提取字段", { fields, fieldsText, cells, checkedPaperIds: checked }, "与用户制定证据提取字段。说明字段定义、适用来源与检索词；准备采纳时按每行一个字段的“名称 | 说明 | 检索词”格式返回。字段和单元格只通过页面手工编辑、保存与核验，不直接改写。", { scope: { kind: "papers", items: checked } })).catch(failure => setError(errorText(failure)))}>使用 Agent 制定字段</Button><Button small disabled={locked || !cells.length} onClick={() => void host.openAgentTask(researchArtifactTask(getWorkspaceIdentity() || "", { module: "research", objectId: "evidence-matrix" }, "证据矩阵 · 证据差异", { fields, cells, checkedPaperIds: checked }, "分析当前证据矩阵的差异、一致性、缺口与后续核查。区分已核验原文、未审核的模型提取、人工摘要及未报告项；数值结论必须关联单元格来源，不把空值当成零。修改单元格需用户在页面核对保存。", { scope: { kind: "papers", items: checked } })).catch(failure => setError(errorText(failure)))}>与 Agent 分析证据差异</Button></div>
      <Tabs label="证据矩阵页面" active={view} onChange={setView} items={[{ id: "matrix", label: "矩阵与核验" }, { id: "extract", label: "提取" }, { id: "fields", label: "字段" }, { id: "search", label: "原文检索" }, { id: "review", label: "审核与历史" }]} />
      <section hidden={view !== "review"}><AgentObjectReview host={host} origin={{ module: "research", objectId: "evidence-matrix" }} disabled={locked || dirty || fieldsText !== savedFieldsText} onSavingChange={setAgentSaving} /></section>

      <section className="matrix-fields" hidden={view !== "fields"}>
        <h3>
          字段模板（{fields.length} 个字段）
          {fieldsText !== savedFieldsText && <span className="muted"> · 有未保存的修改</span>}
        </h3>
        <label htmlFor="evidence-fields">
          每行一个字段：名称 | 说明 | 检索词。说明告诉模型要提取什么；检索词（英文）用于在原文中定位，留空时按名称和说明自动生成。
        </label>
        <textarea
          id="evidence-fields"
          rows={Math.min(10, Math.max(4, fields.length + 1))}
          value={fieldsText}
          disabled={locked}
          onChange={(event) => setFieldsText(event.target.value)}
          spellCheck={false}
        />
        <div className="toolbar">
          <Button
            small
            icon="save"
            disabled={locked || !fields.length || fieldsText === savedFieldsText}
            onClick={() => void saveFields()}
          >
            保存字段模板
          </Button>
        </div>
      </section>

      <section hidden={view !== "extract"} className="matrix-actions" aria-label="提取">
        <p className="muted">
          提取范围：文献库中已勾选的 {checked.length} 篇文献 × {fields.length} 个字段。
        </p>
        <div className="toolbar">
          <Button icon="search" disabled={locked || !checked.length || !fields.length} onClick={() => void keywordExcerpts()}>
            关键词摘录候选
          </Button>
          <span>按检索词取最匹配的一段原文作为候选，不调用模型。</span>
        </div>
        <div className="matrix-ai">
          <RoutePicker
            models={host.models}
            value={choice}
            onChange={setChoice}
            disabled={locked}
            task={`本次最多调用模型 ${modelCalls} 次（每篇文献一次）。`}
            onOpenSettings={() => host.openSettings("models")}
          />
          <label>
            重新提取
            <select value={rerun} disabled={locked} onChange={(event) => setRerun(event.target.value as typeof rerun)}>
              <option value="unreviewed">所有未经人工处理的单元格</option>
              <option value="missing">只补还没有提取结果的字段</option>
            </select>
          </label>
          <div className="toolbar">
            <Button
              variant="primary"
              icon="sparkles"
              disabled={locked || !checked.length || !fields.length}
              onClick={() => void aiExtraction()}
            >
              {extracting ? "正在提取" : "AI 字段提取"}
            </Button>
            {extracting && (
              <Button icon="stop" onClick={stopExtraction}>
                停止
              </Button>
            )}
            <span>模型只读取为各字段检索到的原文片段；它给出的值要能在片段中找到依据，否则记为“来源不足”。</span>
          </div>
        </div>
        {progress && (
          <div className="matrix-progress" role="status">
            <Progress label={progressText} value={progressValue} />
            <p className="muted">{progressText}</p>
          </div>
        )}
        {summary && (
          <div className="matrix-summary" role="status">
            {summaryLines(summary).map((line) => (
              <p key={line}>{line}</p>
            ))}
            <details>
              <summary>逐篇结果（{summary.papers.length} 篇，调用模型 {summary.modelCalls} 次）</summary>
              <ul>
                {summary.papers.map((paper) => (
                  <li key={paper.paperId}>
                    <strong title={paper.title}>{paper.title}</strong>
                    <span>{PAPER_STATES[paper.state] || paper.state}</span>
                    {paper.failure && <span className="muted">{paper.failure.message}</span>}
                    {paper.parseError && <span className="muted">模型输出无法解析：{paper.parseError}</span>}
                    <SavedModelRunActivity models={host.models} requestId={paper.modelRunId} saved={paper.activity} module="research" objectId={paper.paperId} title="此文献提取执行过程" call={call} />
                    {paper.state !== "applied" && paper.reason && <span className="muted">{paper.reason}</span>}
                    {paper.skippedFields.length > 0 && (
                      <span className="muted">
                        保持不变：
                        {paper.skippedFields.map((field) => `${field.field}（${field.reason}）`).join("、")}
                      </span>
                    )}
                  </li>
                ))}
              </ul>
            </details>
          </div>
        )}
        {progress?.phase === "extracting" && <ModelRunActivity models={host.models} requestId={progress.requestId} title="当前文献提取执行过程" />}
        <details><summary>字段提取任务历史</summary><Button small disabled={locked} onClick={() => void run("读取提取历史", async () => { const result = await call("evidence.ai.status"); setExtractionHistory(result.items || []); })}>查看已保存任务</Button>
          <ul>{(extractionHistory || []).map(item => <li key={item.id}><button disabled={locked} onClick={() => void run("读取原提取任务", async () => setHistoricalExtraction(await call("evidence.ai.status", { runId: item.id })))}>{item.createdAt ? new Date(item.createdAt).toLocaleString("zh-CN") : item.id}</button></li>)}</ul>
          {historicalExtraction && <ul>{(historicalExtraction.tasks || []).map((task: Row) => <li key={task.paperId}><strong>{task.title || titles[task.paperId] || task.paperId}</strong> · {PAPER_STATES[task.state] || task.state}{task.failure?.message && <p>{task.failure.message}</p>}<SavedModelRunActivity models={host.models} requestId={task.modelRunId} module="research" objectId={task.paperId} title="已保存的文献提取执行过程" call={call} /></li>)}</ul>}
        </details>
        {keywordReport && (
          <div className="matrix-summary" role="status">
            <p>
              关键词摘录完成：{(keywordReport.items || []).length} 个单元格
              {(keywordReport.skipped || []).length
                ? `，其中 ${(keywordReport.skipped || []).length} 个已有人工内容，保持不变`
                : ""}
              。
            </p>
            {(keywordReport.failures || []).length > 0 && (
              <details>
                <summary>{(keywordReport.failures || []).length} 篇文献没有可用的解析索引</summary>
                <ul>
                  {((keywordReport.failures || []) as Row[]).map((failure) => (
                    <li key={String(failure.paperId)}>
                      <strong>{titles[String(failure.paperId)] || String(failure.paperId)}</strong>
                      <span className="muted">{String(failure.error)}</span>
                    </li>
                  ))}
                </ul>
              </details>
            )}
          </div>
        )}
      </section>

      {error && <ErrorState message={error} />}
      {extracting && view !== "extract" && <p role="status">{progressText}<Button onClick={() => setView("extract")}>查看提取进度</Button></p>}
      <section hidden={view !== "matrix"}>
      <div className="matrix-filter" role="group" aria-label="按状态筛选">
        <button type="button" aria-pressed={filter === "all"} onClick={() => setFilter("all")}>
          全部 {matrix.total}
        </button>
        {cellStatuses.map((status) => (
          <button
            key={status.id}
            type="button"
            aria-pressed={filter === status.id}
            data-tone={status.tone}
            title={status.hint}
            onClick={() => setFilter(filter === status.id ? "all" : status.id)}
          >
            {status.label} {matrix.counts[status.id]}
          </button>
        ))}
        {checked.length > 0 && (
          <label>
            <input type="checkbox" checked={onlyChecked} onChange={(event) => setOnlyChecked(event.target.checked)} />
            只看已勾选的文献
          </label>
        )}
      </div>

      {rows.length > 0 && matrix.fields.length > 0 ? (
        <div className="table-scroll matrix-scroll">
          <table className="matrix-table">
            <caption>
              {rows.length} 篇文献 × {matrix.fields.length} 个字段。选择单元格查看原文、页码并核验。
            </caption>
            <thead>
              <tr>
                <th scope="col">文献</th>
                {matrix.fields.map((field) => (
                  <th scope="col" key={field} title={field}>
                    {field}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <tr key={row.paperId}>
                  <th scope="row">
                    <button type="button" className="link-button" title={`${row.title}（打开文献详情）`} onClick={() => host.openPaper(row.paperId)}>
                      {row.title}
                    </button>
                  </th>
                  {matrix.fields.map((field) => {
                    const cell = row.cells[field];
                    const selected = selection?.paperId === row.paperId && selection.field === field;
                    if (!cell)
                      return (
                        <td key={field}>
                          <button
                            type="button"
                            className="matrix-cell matrix-cell-empty"
                            data-selected={selected}
                            aria-label={`添加 ${field} · ${row.title}`}
                            title="尚无内容，点击人工录入"
                            onClick={() => select({ paperId: row.paperId, field })}
                          >
                            <Icon name="plus" size={14} />
                          </button>
                        </td>
                      );
                    const state = statusInfo(cell);
                    return (
                      <td key={field}>
                        <button
                          type="button"
                          className="matrix-cell"
                          data-tone={state.tone}
                          data-selected={selected}
                          data-dim={filter !== "all" && state.id !== filter}
                          aria-label={`${field} · ${row.title}：${state.label}`}
                          onClick={() => select({ paperId: row.paperId, field, cellId: String(cell.id) }, cell)}
                        >
                          <span className="cell-status">{state.label}</span>
                          <span className="cell-value">{String(cell.value || "") || "（无值）"}</span>
                          <span className="cell-page">{evidenceLocation(cell).pageText}</span>
                        </button>
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        loaded && (
          <EmptyState
            icon="matrix"
            title={cells.length ? "没有符合筛选条件的单元格" : "为研究问题建立证据矩阵"}
            description={
              cells.length
                ? "更换状态筛选，或取消“只看已勾选的文献”。"
                : "在文献库勾选文献，填写要提取的字段，然后做关键词摘录或 AI 字段提取。也可以直接在单元格中人工录入。"
            }
          />
        )
      )}

      {selection && (
        <section className="matrix-detail" aria-label="单元格详情">
          <div className="matrix-detail-head">
            <h3 title={`${selection.field} · ${selectedRow?.title || selection.paperId}`}>
              {selection.field} · {selectedRow?.title || titles[selection.paperId] || selection.paperId}
            </h3>
            <Button small variant="ghost" icon="close" onClick={() => select(undefined)}>
              关闭
            </Button>
          </div>
          {selectedCell && info ? (
            <p className="matrix-detail-state">
              <span className="state-badge" data-tone={info.tone} title={info.hint}>
                {info.label}
              </span>
              <span>{methodLabel(selectedCell)}</span>
              {protection && <span title="自动提取不会改动这个单元格">受保护：{protection}</span>}
            </p>
          ) : (
            <p className="muted">这个单元格还没有内容。人工录入的内容不会被自动提取覆盖。</p>
          )}
          {selectedCell?.reason && <p className="muted">{String(selectedCell.reason)}</p>}
          {selectedCell && <SavedModelRunActivity models={host.models} requestId={selectedCell.modelRunId} module="research" objectId={String(selectedCell.paperId)} title="生成此单元格的执行过程" call={call} />}
          {selectedCell?.modelValue && (
            <p className="muted">
              模型原始值：{String(selectedCell.modelValue)}
              {selectedCell.modelQuote ? `（它引用的原文：“${String(selectedCell.modelQuote)}”）` : ""}
            </p>
          )}
          {selectedCell?.reviewResetReason && <p className="coverage-warning">{String(selectedCell.reviewResetReason)}</p>}
          {dirty && changedUnderneath && (
            <div className="coverage-warning" role="status">
              <Icon name="warning" size={15} />
              <span>这个单元格在你编辑期间被更新了。保存将以你输入的内容为准。</span>
              <Button small onClick={discardDraft}>
                放弃修改，载入最新内容
              </Button>
            </div>
          )}
          <label htmlFor={valueId}>值</label>
          <textarea
            id={valueId}
            rows={2}
            value={draft.value}
            disabled={locked}
            onChange={(event) => setDraft((current) => ({ ...current, value: event.target.value }))}
          />
          <label htmlFor={quoteId}>原文摘录</label>
          <textarea
            id={quoteId}
            rows={4}
            value={draft.quote}
            disabled={locked}
            onChange={(event) => setDraft((current) => ({ ...current, quote: event.target.value }))}
          />
          <div className="matrix-detail-source">
            <label>
              页码
              <input
                type="number"
                min={1}
                value={draft.page}
                disabled={locked}
                placeholder="未知"
                onChange={(event) => setDraft((current) => ({ ...current, page: event.target.value }))}
              />
            </label>
            {selectedCell && !dirty && <EvidenceLink host={host} item={selectedCell} />}
            {selectedCell && !dirty && <span className="muted">{evidenceLocation(selectedCell).statusText}</span>}
            {selectedCell?.section && <span title={String(selectedCell.section)}>{String(selectedCell.section)}</span>}
            <span className="muted">
              {draft.attachmentKey ? `附件 ${draft.attachmentKey}` : "未指定附件"}
            </span>
            <Button small disabled={locked} onClick={() => void chooseAttachment()}>
              选择来源附件
            </Button>
          </div>
          {selectedCell?.reviewNote && <p className="muted">核对说明：{String(selectedCell.reviewNote)}</p>}
          <div className="toolbar">
            <Button icon="save" disabled={locked || !dirty} onClick={() => void saveDraft()}>
              保存修改
            </Button>
            {selectedCell && selectedCell.verification !== "verified" && (
              <>
                <label className="matrix-confirm">
                  <input type="checkbox" checked={confirmVerify} onChange={(event) => setConfirmVerify(event.target.checked)} />
                  我已对照原文核对了值、摘录和页码
                </label>
                <Button icon="check" disabled={locked || !confirmVerify} onClick={() => void review("verify")}>
                  标记为已人工核验
                </Button>
              </>
            )}
            {selectedCell && selectedCell.verification === "verified" && (
              <Button disabled={locked} onClick={() => void review("reopen")}>
                撤销核验
              </Button>
            )}
            {selectedCell &&
              (confirmDelete ? (
                <>
                  <span>确认删除这条证据？</span>
                  <Button variant="danger" disabled={locked} onClick={() => void remove()}>
                    删除
                  </Button>
                  <Button onClick={() => setConfirmDelete(false)}>取消</Button>
                </>
              ) : (
                <Button variant="ghost" disabled={locked} onClick={() => setConfirmDelete(true)}>
                  删除
                </Button>
              ))}
          </div>
          {selectedCell && selectedCell.verification !== "verified" && (
            <details>
              <summary>确认“原文明确未报告”</summary>
              <p className="muted">
                只有通读了相关章节、确认论文没有给出这一项时才使用。“未检索到”只说明检索没有命中。
              </p>
              <label>
                核对说明（必填）
                <input
                  value={absenceNote}
                  disabled={locked}
                  placeholder="例如：通读第 2、3 节与附录，未给出先验分布"
                  onChange={(event) => setAbsenceNote(event.target.value)}
                />
              </label>
              <Button disabled={locked || absenceNote.trim().length < 4} onClick={() => void review("not-reported")}>
                确认原文未报告
              </Button>
            </details>
          )}
          {others.length > 0 && (
            <details>
              <summary>这个字段的其他记录（{others.length}）</summary>
              <ul className="matrix-others">
                {others.map((other) => (
                  <li key={String(other.id)}>
                    <button
                      type="button"
                      className="link-button"
                      onClick={() => select({ paperId: selection.paperId, field: selection.field, cellId: String(other.id) }, other)}
                    >
                      {statusInfo(other).label} · {methodLabel(other)}
                    </button>
                    <span className="muted">{String(other.value || other.quote || "").slice(0, 120)}</span>
                  </li>
                ))}
              </ul>
            </details>
          )}
        </section>
      )}

      </section>
      <section className="matrix-search" hidden={view !== "search"}>
        <h3>原文检索与摘录</h3>
        <div className="toolbar">
          <input
            aria-label="全文检索词"
            placeholder="例如 likelihood Gaussian measurement error"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") void search();
            }}
          />
          <Button icon="search" disabled={locked || !query.trim()} onClick={() => void search()}>
            检索
          </Button>
          <Button
            icon="agent"
            disabled={!query.trim() || !checked.length}
            title="把检索词和已勾选的文献交给 Agent 面板提问"
            onClick={() => void host.openAgentTask(researchArtifactTask(getWorkspaceIdentity() || "", { module: "research", objectId: "evidence-matrix" }, "证据矩阵 · 来源检索", { fields, cells, query: query.trim() }, "依据本次范围与矩阵来源回答问题，并继续讨论需要核验的证据。", { scope: { kind: "papers", items: checked }, question: query.trim() })).catch(failure => setError(errorText(failure)))}
          >
            在 Agent 面板提问
          </Button>
          <span>{checked.length ? `范围：已勾选的 ${checked.length} 篇` : "范围：全部已索引的文献"}</span>
        </div>
        {hits && hits.length === 0 && <p className="muted">没有词面命中。可以换用英文术语；没有命中不代表论文没有相关内容。</p>}
        {hits && hits.length > 0 && (
          <>
            <label className="matrix-hit-field">
              加入到字段
              <select value={hitField} onChange={(event) => setHitField(event.target.value)}>
                {fields.map((field) => (
                  <option key={field.name} value={field.name}>
                    {field.name}
                  </option>
                ))}
              </select>
            </label>
            <ul className="matrix-hits">
              {hits.map((hit) => (
                <li key={String(hit.id)}>
                  <div className="qa-evidence-head">
                    <button type="button" className="link-button" onClick={() => host.openPaper(String(hit.paperId))}>
                      {titles[String(hit.paperId)] || String(hit.paperId)}
                    </button>
                    {hit.section && <span>{String(hit.section)}</span>}
                    <EvidenceLink host={host} item={hit} />
                    <span className="muted">{evidenceLocation(hit).statusText}</span>
                    <Button small icon="plus" disabled={locked || !fields.length} onClick={() => void addHit(hit)}>
                      加入矩阵
                    </Button>
                  </div>
                  <blockquote>{String(hit.quote)}</blockquote>
                </li>
              ))}
            </ul>
          </>
        )}
      </section>

    </div>
  );
}
