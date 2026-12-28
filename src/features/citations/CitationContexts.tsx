import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { call as coreCall, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { latestOnly, type WorkbenchHost } from "../../shared/contracts";
import { Button } from "../../shared/ui";
import { EvidenceLink } from "../research/EvidenceLink";
import { researchArtifactTask } from "../agents/research-agent-tasks";
import SavedModelRunActivity from "../agents/SavedModelRunActivity";
import { RoutePicker, noRoute, resolveRoute, type RouteChoice } from "../research/RoutePicker";
import { evidenceLocation } from "../research/evidence-ref.ts";
import type { CoreCall } from "../research/types.ts";
import {
  canClassify,
  canSuggest,
  candidateArgs,
  candidateStateLabel,
  classificationLabel,
  classifications,
  edgeBasis,
  originLabel,
  suggestClassification,
  suggestionText,
  verificationLabel,
  type Classification,
} from "./citation-analysis.ts";
import "./citations.css";

type Props = {
  /** The paper whose citations are analysed. */
  target?: string;
  /** Papers the shell lists, to choose a citing paper that is not in the overview yet. */
  papers: Row[];
  /** Shell access for opening pages, choosing attachments and asking a model. */
  host?: WorkbenchHost;
  /** Start expanded. */
  open?: boolean;
  /** Core access; defaults to the desktop bridge. */
  call?: CoreCall;
};
type Pair = { sourcePaperId: string; targetPaperId: string; sourceTitle: string; targetTitle: string };
type Edit = { id: string; quote: string; page: string; checked: boolean };

const COUNT_ORDER = ["supporting", "contrasting", "mentioning", "mixed", "unknown"];

function countsText(counts: Row | undefined): string {
  return COUNT_ORDER.filter((key) => Number(counts?.[key] || 0) > 0)
    .map((key) => `${classificationLabel(key)} ${counts?.[key]}`)
    .join(" · ");
}

/**
 * Citation analysis for one paper: who cites it and whom it cites (as far as the workbench
 * knows), the citing sentences that were recorded, and the classification a person gave
 * each one. Without a verified sentence a relation stays "未知".
 */
export default function CitationContexts({ target, papers, host, open, call = coreCall }: Props) {
  const [expanded, setExpanded] = useState(open === true);
  const [overview, setOverview] = useState<Row>();
  const [pair, setPair] = useState<Pair>();
  const [contexts, setContexts] = useState<Row[]>([]);
  const [found, setFound] = useState<Row>();
  const [candidatePages, setCandidatePages] = useState<Record<string, string>>({});
  const [manualSource, setManualSource] = useState("");
  const [manual, setManual] = useState({ quote: "", page: "", attachmentKey: "" });
  const [edit, setEdit] = useState<Edit>();
  const [classify, setClassify] = useState<Record<string, { value: Classification; basis: string }>>({});
  const [confirmDelete, setConfirmDelete] = useState("");
  const [choice, setChoice] = useState<RouteChoice>(noRoute);
  const [busy, setBusy] = useState("");
  const [error, setError, errorOrigin] = useFeedbackState();
  const [notice, setNotice, noticeOrigin] = useFeedbackState();
  const [suggestionRun, setSuggestionRun] = useState<{ contextId: string; modelRunId: string; activity?: Row }>();
  // Two kinds of request are in flight independently: choosing a pair while the overview
  // is still loading must not discard the overview.
  const overviewGuard = useRef(latestOnly());
  const contextGuard = useRef(latestOnly());

  async function run(name: string, action: () => Promise<void>) {
    setBusy(name);
    setError("");
    setNotice("");
    try {
      await action();
    } catch (failure) {
      setError(`${name}：${errorText(failure)}`);
    } finally {
      setBusy("");
    }
  }
  async function loadOverview(paperId: string) {
    const ticket = overviewGuard.current.next();
    const result = await call("citations.overview", { paperId });
    if (overviewGuard.current.isCurrent(ticket)) setOverview(result);
  }
  async function loadContexts(next: Pair) {
    const ticket = contextGuard.current.next();
    const result = await call("citations.context.list", {
      sourcePaperId: next.sourcePaperId,
      targetPaperId: next.targetPaperId,
    });
    if (contextGuard.current.isCurrent(ticket)) setContexts((result?.items || []) as Row[]);
  }
  async function refresh(next = pair) {
    if (next) await loadContexts(next);
    if (target) await loadOverview(target);
  }

  useEffect(() => {
    const guards = [overviewGuard.current, contextGuard.current];
    setOverview(undefined);
    setPair(undefined);
    setContexts([]);
    setFound(undefined);
    setEdit(undefined);
    setManualSource("");
    setClassify({});
    setConfirmDelete("");
    setError("");
    if (target && expanded) void run("读取引用关系", () => loadOverview(target));
    // Answers for the previous paper must not reach the view of this one.
    return () => guards.forEach((guard) => guard.cancel());
    // Reloads when another paper is analysed or the panel is opened.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target, expanded]);

  function choosePair(next: Pair) {
    setPair(next);
    setFound(undefined);
    setEdit(undefined);
    setManual({ quote: "", page: "", attachmentKey: "" });
    void run("读取引用语境", () => loadContexts(next));
  }
  const title = (paperId: string) =>
    String(papers.find((paper) => paper.id === paperId)?.title || paperId);

  /* ------------------------------------------------------------------- candidates */

  async function locate(attachmentKey?: string) {
    if (!pair) return;
    await run("查找引用位置", async () => {
      let result = await call("citations.context.candidates", {
        sourcePaperId: pair.sourcePaperId,
        targetPaperId: pair.targetPaperId,
        attachmentKey,
      });
      if (result.status === "attachment-unresolved" && host && !attachmentKey) {
        // Several PDFs and no preferred one: the user decides which is searched.
        const picked = await host.pickAttachment(pair.sourcePaperId, "用于在全文中查找引用位置");
        if (!picked) return;
        result = await call("citations.context.candidates", {
          sourcePaperId: pair.sourcePaperId,
          targetPaperId: pair.targetPaperId,
          attachmentKey: picked.attachmentKey,
        });
      }
      setFound(result);
      setCandidatePages({});
    });
  }
  async function keepCandidate(candidate: Row) {
    if (!pair) return;
    const typed = candidatePages[String(candidate.passageId)] || "";
    const built = candidateArgs(candidate, pair, typed ? Number(typed) : undefined);
    if ("problem" in built) return setError(built.problem);
    await run("保存引用语境", async () => {
      await call("citations.context.save", built.args);
      setNotice("已保存为待核验语境。对照 PDF 核对原文与页码后才能分类。");
      await refresh();
    });
  }

  /* --------------------------------------------------------------------- contexts */

  async function addManual() {
    if (!pair) return;
    const page = Number(manual.page);
    if (!manual.quote.trim() || !Number.isInteger(page) || page < 1)
      return setError("请填写引用原文和它所在的 PDF 页码（从 1 开始）。");
    await run("保存引用语境", async () => {
      await call("citations.context.save", {
        sourcePaperId: pair.sourcePaperId,
        targetPaperId: pair.targetPaperId,
        quote: manual.quote,
        page,
        source: "人工摘录",
        sourceParser: "manual-1",
        verification: "pending",
        attachmentKey: manual.attachmentKey || undefined,
        origin: "manual",
      });
      setManual({ quote: "", page: "", attachmentKey: "" });
      await refresh();
    });
  }
  async function verify(context: Row) {
    if (!edit || edit.id !== context.id || !edit.checked) return;
    const page = Number(edit.page);
    if (!edit.quote.trim() || !Number.isInteger(page) || page < 1)
      return setError("核验需要引用原文和它所在的 PDF 页码（从 1 开始）。");
    await run("核验引用语境", async () => {
      await call("citations.context.save", {
        ...context,
        quote: edit.quote,
        page,
        verification: "verified",
        confirmed: true,
        expectedUpdatedAt: context.updatedAt,
      });
      setEdit(undefined);
      await refresh();
    });
  }
  async function decide(context: Row, value: Classification, basis: string, adoptSuggestion = false) {
    await run("引用分类", async () => {
      await call("citations.context.classify", {
        id: context.id,
        classification: value,
        confirmed: true,
        basis,
        adoptSuggestion,
      });
      await refresh();
    });
  }
  async function suggest(context: Row) {
    if (!host) return;
    await run("分类建议", async () => {
      try {
        const resolved = await resolveRoute(host.models, choice);
        if ("problem" in resolved) throw new Error(resolved.problem);
        const requestId = "citation-suggest-" + crypto.randomUUID();
        setSuggestionRun({ contextId: context.id, modelRunId: requestId });
        const outcome = await suggestClassification(
          { call, models: host.models },
          {
            context,
            route: resolved.route,
            generation: resolved.generation,
            costConfirmed: choice.costConfirmed,
            requestId,
          },
        );
        setSuggestionRun({ contextId: context.id, modelRunId: outcome.modelRunId || requestId, activity: outcome.activity });
        if (outcome.status === "unusable") throw new Error(outcome.message);
        if (outcome.status === "model-failed") throw new Error(outcome.failure.message);
        setNotice("模型建议已保存在这条语境旁，等待人工确认；它不计入分类统计。");
        await refresh();
      } finally {
        // Consent to an API service's cost covers one suggestion, however it ended.
        setChoice((current) => ({ ...current, costConfirmed: false }));
      }
    });
  }
  async function remove(context: Row) {
    await run("删除引用语境", async () => {
      await call("citations.context.delete", { id: context.id, confirmed: true });
      setConfirmDelete("");
      await refresh();
    });
  }
  async function pickManualAttachment() {
    if (!pair || !host) return;
    const picked = await host.pickAttachment(pair.sourcePaperId, "用于记录引用语境所在的附件");
    if (picked) setManual((current) => ({ ...current, attachmentKey: picked.attachmentKey }));
  }

  const relationRows = (rows: Row[], direction: "incoming" | "outgoing") =>
    rows.map((row) => {
      const next: Pair =
        direction === "incoming"
          ? { sourcePaperId: String(row.paperId), targetPaperId: String(target), sourceTitle: String(row.title || row.paperId), targetTitle: String(overview?.title || target) }
          : { sourcePaperId: String(target), targetPaperId: String(row.paperId), sourceTitle: String(overview?.title || target), targetTitle: String(row.title || row.paperId) };
      const selected = pair?.sourcePaperId === next.sourcePaperId && pair.targetPaperId === next.targetPaperId;
      return (
        <li key={String(row.paperId)} data-selected={selected}>
          <button type="button" className="link-button" title={String(row.title || row.paperId)} onClick={() => choosePair(next)}>
            {String(row.title || row.paperId)}
          </button>
          <span className="muted">{row.year ? String(row.year) : "年份未知"}</span>
          <span className="citation-class" data-class={String(row.classification)}>
            {classificationLabel(row.classification)}
          </span>
          <span className="muted">{edgeBasis(row)}</span>
        </li>
      );
    });

  return (
    <details
      className="citation-analysis"
      open={expanded}
      onToggle={(event) => setExpanded((event.target as HTMLDetailsElement).open)}
    >
      <summary>引用分析：引用原文、位置与人工分类</summary>
      {!target ? (
        <p className="muted">先选择一篇论文。</p>
      ) : (
        <>
          <p className="muted">
            分类只来自经人工对照 PDF 核验的引用原文。没有引用语境的关系一律为“未知”，被引次数与题目不参与判断。
          </p>
          {error && (
            <p role="alert" className="citation-error">
              {error}
            </p>
          )}
          {notice && <ActionFeedback message={notice} origin={noticeOrigin} />}

          {overview && (
            <div className="citation-overview">
              <h4>
                引用它的论文（{(overview.incoming || []).length}）
                <span className="muted">{countsText(overview.counts?.incoming)}</span>
              </h4>
              {(overview.incoming || []).length ? (
                <ul>{relationRows(overview.incoming as Row[], "incoming")}</ul>
              ) : (
                <p className="muted">工作站还没有取得引用它的论文。可在研究关系图中展开这篇论文。</p>
              )}
              <h4>
                它引用的论文（{(overview.outgoing || []).length}）
                <span className="muted">{countsText(overview.counts?.outgoing)}</span>
              </h4>
              {(overview.outgoing || []).length ? (
                <ul>{relationRows(overview.outgoing as Row[], "outgoing")}</ul>
              ) : (
                <p className="muted">工作站还没有取得它的参考文献。</p>
              )}
              <p className="muted">{String(overview.notice || "")}</p>
            </div>
          )}

          <div className="citation-manual-pair">
            <label>
              分析另一篇引用它的论文
              <select
                value={manualSource}
                onChange={(event) => {
                  const paperId = event.target.value;
                  setManualSource(paperId);
                  if (paperId)
                    choosePair({
                      sourcePaperId: paperId,
                      targetPaperId: target,
                      sourceTitle: title(paperId),
                      targetTitle: String(overview?.title || title(target)),
                    });
                }}
              >
                <option value="">从文献列表中选择引用论文</option>
                {papers
                  .filter((paper) => paper.id && paper.id !== target)
                  .map((paper) => (
                    <option value={String(paper.id)} key={String(paper.id)}>
                      {String(paper.title || paper.id)}
                    </option>
                  ))}
              </select>
            </label>
          </div>

          {pair && (
            <section className="citation-pair" aria-label="引用语境">
              <h4 title={`${pair.sourceTitle} 引用 ${pair.targetTitle}`}>
                《{pair.sourceTitle}》 引用 《{pair.targetTitle}》
              </h4>
              <div className="toolbar">
                <Button icon="search" disabled={!!busy} onClick={() => void locate()}>
                  在全文中查找引用位置
                </Button>
                <span>在引用论文已索引的全文里，按参考文献编号或作者年份定位引用它的句子。</span>
              </div>

              {found && (
                <div className="citation-candidates">
                  <p className={found.status === "found" ? "muted" : "coverage-warning"}>
                    {candidateStateLabel(found)}
                    {found.message ? `：${String(found.message)}` : ""}
                  </p>
                  {found.reference?.entry && (
                    <p className="muted" title={String(found.reference.entry)}>
                      参考文献条目：{String(found.reference.entry).slice(0, 200)}
                    </p>
                  )}
                  {((found.candidates || []) as Row[]).map((candidate) => {
                    const item = { ...candidate, paperId: pair.sourcePaperId };
                    const key = String(candidate.passageId) + String(candidate.quote).slice(0, 24);
                    const kept = contexts.some((context) => context.quote === candidate.quote);
                    return (
                      <article key={key}>
                        <blockquote>{String(candidate.quote)}</blockquote>
                        <div className="citation-meta">
                          <span>标记 {String(candidate.marker)}</span>
                          {candidate.section && <span>{String(candidate.section)}</span>}
                          <EvidenceLink host={host} item={item} />
                          <span className="muted">{evidenceLocation(item).statusText}</span>
                          {candidate.page == null && (
                            <label>
                              页码
                              <input
                                type="number"
                                min={1}
                                value={candidatePages[String(candidate.passageId)] || ""}
                                onChange={(event) =>
                                  setCandidatePages((current) => ({ ...current, [String(candidate.passageId)]: event.target.value }))
                                }
                              />
                            </label>
                          )}
                          {kept ? (
                            <span className="muted">已保存，见下方</span>
                          ) : (
                            <Button small icon="plus" disabled={!!busy} onClick={() => void keepCandidate(candidate)}>
                              保存为待核验语境
                            </Button>
                          )}
                        </div>
                      </article>
                    );
                  })}
                  {found.status === "found" && <p className="muted">{String(found.notice || "")}</p>}
                </div>
              )}

              {host && (
                <details className="citation-route">
                  <summary>分类建议使用的模型</summary>
                  <RoutePicker
                    models={host.models}
                    value={choice}
                    onChange={setChoice}
                    disabled={!!busy}
                    task="每条建议调用模型 1 次。"
                    onOpenSettings={() => host.openSettings("models")}
                  />
                </details>
              )}

              {contexts.length === 0 && (
                <p className="muted">还没有记录引用语境，因此这条引用关系的分类是“未知”。</p>
              )}
              {contexts.map((context) => {
                const item = { ...context, paperId: context.sourcePaperId };
                const suggestion = suggestionText(context);
                const editing = edit?.id === context.id ? edit : undefined;
                const decision = classify[String(context.id)] || {
                  value: (context.classification || "unknown") as Classification,
                  basis: String(context.classificationBasis || ""),
                };
                return (
                  <article key={String(context.id)} className="citation-context">
                    <blockquote>{String(context.quote)}</blockquote>
                    <div className="citation-meta">
                      <span>{originLabel(context)}</span>
                      {context.section && <span>{String(context.section)}</span>}
                      <EvidenceLink host={host} item={item} />
                      <span className="muted">{evidenceLocation(item).statusText}</span>
                      <span className="citation-verification" data-state={String(context.verification)}>
                        {verificationLabel(context)}
                      </span>
                      <span className="citation-class" data-class={String(context.classification)}>
                        {classificationLabel(context.classification)}
                      </span>
                    </div>
                    {context.classificationBasis && (
                      <p className="muted">分类依据：{String(context.classificationBasis)}</p>
                    )}
                    {suggestion && (
                      <div className="citation-suggestion">
                        <p>
                          <strong>{suggestion.state}：{suggestion.label}</strong>
                          {suggestion.model ? `（${suggestion.model}）` : ""}
                        </p>
                        <p>{suggestion.rationale}</p>
                        {canClassify(context) && context.suggestion?.status === "pending-human-review" && (
                          <Button
                            small
                            icon="check"
                            disabled={!!busy}
                            onClick={() => void decide(context, context.suggestion.classification as Classification, "", true)}
                          >
                            我已阅读原文，采纳这个建议
                          </Button>
                        )}
                        {!canClassify(context) && (
                          <p className="muted">先对照 PDF 核验这条语境，才能采纳或另行分类。</p>
                        )}
                      </div>
                    )}
                    {host && <SavedModelRunActivity models={host.models} requestId={suggestionRun && suggestionRun.contextId === context.id ? suggestionRun.modelRunId : context.suggestion?.modelRunId} saved={suggestionRun && suggestionRun.contextId === context.id ? suggestionRun.activity : undefined} module="research" objectId={String(context.sourcePaperId)} title="引用分类执行过程" call={call} live={suggestionRun?.contextId === context.id && busy === "分类建议"} />}

                    {context.verification !== "verified" &&
                      (editing ? (
                        <div className="citation-verify">
                          <label>
                            引用原文（与 PDF 一致）
                            <textarea
                              rows={3}
                              value={editing.quote}
                              onChange={(event) => setEdit({ ...editing, quote: event.target.value })}
                            />
                          </label>
                          <label>
                            PDF 页码
                            <input
                              type="number"
                              min={1}
                              value={editing.page}
                              onChange={(event) => setEdit({ ...editing, page: event.target.value })}
                            />
                          </label>
                          <label className="citation-check">
                            <input
                              type="checkbox"
                              checked={editing.checked}
                              onChange={(event) => setEdit({ ...editing, checked: event.target.checked })}
                            />
                            我已在 PDF 中找到这句话，原文与页码一致
                          </label>
                          <div className="toolbar">
                            <Button icon="check" disabled={!!busy || !editing.checked} onClick={() => void verify(context)}>
                              确认核验
                            </Button>
                            <Button onClick={() => setEdit(undefined)}>取消</Button>
                          </div>
                        </div>
                      ) : (
                        <Button
                          small
                          disabled={!!busy}
                          onClick={() =>
                            setEdit({ id: String(context.id), quote: String(context.quote || ""), page: String(context.page || ""), checked: false })
                          }
                        >
                          对照 PDF 核验
                        </Button>
                      ))}

                    {canClassify(context) && (
                      <div className="citation-decide">
                        <label>
                          人工分类
                          <select
                            value={decision.value}
                            onChange={(event) =>
                              setClassify((current) => ({
                                ...current,
                                [String(context.id)]: { ...decision, value: event.target.value as Classification },
                              }))
                            }
                          >
                            {classifications.map((entry) => (
                              <option key={entry.id} value={entry.id} title={entry.hint}>
                                {entry.label}
                              </option>
                            ))}
                          </select>
                        </label>
                        <label>
                          分类依据
                          <input
                            value={decision.basis}
                            placeholder="例如：句中写明结果一致（agrees with）"
                            onChange={(event) =>
                              setClassify((current) => ({
                                ...current,
                                [String(context.id)]: { ...decision, basis: event.target.value },
                              }))
                            }
                          />
                        </label>
                        <Button
                          small
                          icon="check"
                          disabled={!!busy}
                          onClick={() => void decide(context, decision.value, decision.basis)}
                        >
                          确认分类
                        </Button>
                      </div>
                    )}

                    <div className="toolbar">
                      {host && <Button small disabled={!!busy} onClick={() => void host.openAgentTask(researchArtifactTask(getWorkspaceIdentity() || "", { module: "research", objectId: `citation-context-${context.id}` }, "引用语境 · 解释与核验", { context, pair }, "与用户讨论这条已保存引用语境及其分类依据。只依据实际原句、引用标记和核验状态；未核验来源保持待核查，不根据标题、期刊或引用次数推断支持或质疑。分类修改仍由用户在语境页面明确确认。", { scope: { kind: "papers", items: [context.sourcePaperId, context.targetPaperId].filter(Boolean) } })).catch(failure => setError(errorText(failure)))}>与 Agent 讨论语境</Button>}
                      {host && canSuggest(context) && (
                        <Button small icon="sparkles" disabled={!!busy} onClick={() => void suggest(context)}>
                          {busy === "分类建议" ? "正在等待模型…" : "请模型给出分类建议"}
                        </Button>
                      )}
                      {confirmDelete === context.id ? (
                        <>
                          <span>确认删除这条语境？</span>
                          <Button small variant="danger" disabled={!!busy} onClick={() => void remove(context)}>
                            删除
                          </Button>
                          <Button small onClick={() => setConfirmDelete("")}>
                            取消
                          </Button>
                        </>
                      ) : (
                        <Button small variant="ghost" disabled={!!busy} onClick={() => setConfirmDelete(String(context.id))}>
                          删除
                        </Button>
                      )}
                    </div>
                  </article>
                );
              })}

              <details className="citation-manual">
                <summary>手动录入一条引用语境</summary>
                <label>
                  引用原文
                  <textarea
                    rows={3}
                    value={manual.quote}
                    placeholder="从引用论文的 PDF 中逐字摘录引用被引论文的那句话"
                    onChange={(event) => setManual((current) => ({ ...current, quote: event.target.value }))}
                  />
                </label>
                <div className="citation-meta">
                  <label>
                    PDF 页码
                    <input
                      type="number"
                      min={1}
                      value={manual.page}
                      onChange={(event) => setManual((current) => ({ ...current, page: event.target.value }))}
                    />
                  </label>
                  {host && (
                    <Button small onClick={() => void pickManualAttachment()}>
                      {manual.attachmentKey ? `附件 ${manual.attachmentKey}` : "选择所在附件"}
                    </Button>
                  )}
                  <Button small icon="plus" disabled={!!busy} onClick={() => void addManual()}>
                    保存为待核验语境
                  </Button>
                </div>
              </details>
            </section>
          )}
        </>
      )}
    </details>
  );
}
