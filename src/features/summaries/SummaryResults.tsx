import { useEffect, useMemo, useRef, useState } from "react";
import { call, errorText, type Row } from "../../shared/api";
import { latestOnly, type WorkbenchHost } from "../../shared/contracts";
import { Button, EmptyState, Tabs } from "../../shared/ui";
import { SummaryMarkdown } from "./SummaryMarkdown";
import { summaryReadingView, updateSummaryBody } from "./summary-reading-view.ts";
import SavedModelRunActivity from "../agents/SavedModelRunActivity";
import { ZoteroWriteDialog } from "./ZoteroWriteDialog";
import { copyText, saveTextFile } from "./desktop-io.ts";
import { diffLines } from "./summary-diff.ts";
import {
  failureLabel,
  formatTime,
  levelInfo,
  runStatusLabels,
  stepStatusLabels,
  summaryNoticeText,
  versionFlags,
  versionTitle,
} from "./summary-format.ts";

type ContentTab = "preview" | "edit" | "compare" | "steps";

/**
 * Results and history of one paper: every saved version with what it was written from,
 * preview and editing, comparison between versions, notes, export and the Zotero dialog.
 * Unfinished generations and summary notes written by Zotero plugins are listed beside
 * the versions. Editing never changes what the model wrote: the generated text is kept
 * and can be restored, and a regeneration is always a new version.
 */
export function SummaryResults({
  host,
  paperId,
  focusSummaryId,
  focusRequestId,
  refreshToken,
  activeRunIds,
  onRegenerate,
  onContinueRun,
  onPresented,
}: {
  host: WorkbenchHost;
  paperId: string;
  /** The version to show first, for example the one that was just generated. */
  focusSummaryId?: string;
  focusRequestId?: string | number;
  /** Changes whenever a generation saved something, so the list is read again. */
  refreshToken: string | number;
  /** Runs that are being generated right now; they are shown without actions. */
  activeRunIds: string[];
  /** Prepares a new generation for this paper. The result will be a new version. */
  onRegenerate: (paperId: string, attachmentKey: string, title: string) => void;
  /** Continues a generation that was left unfinished. */
  onContinueRun: (paperId: string, run: Row, title: string) => void;
  onPresented?: (summaryId: string) => void;
}) {
  const [loadedData, setData] = useState<Row | null>(null);
  const [error, setError] = useState("");
  const [selectedId, setSelectedId] = useState("");
  const [pluginKey, setPluginKey] = useState("");
  const [tab, setTab] = useState<ContentTab>("preview");
  const [rawEdit, setRawEdit] = useState(false);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [compareId, setCompareId] = useState("");
  const [working, setWorking] = useState("");
  const actionBusy = useRef<{ paperId: string } | undefined>(undefined);
  const [armed, setArmed] = useState("");
  const [noteConflict, setNoteConflict] = useState("");
  const [linking, setLinking] = useState(false);
  const [notes, setNotes] = useState<Row[]>([]);
  const [linkNoteId, setLinkNoteId] = useState("");
  const [linkMode, setLinkMode] = useState<"link" | "append">("link");
  const [zoteroFor, setZoteroFor] = useState("");
  const guard = useRef(latestOnly());
  const focused = useRef("");
  const previewRef = useRef<HTMLDivElement>(null);
  const previewFocused = useRef("");
  const mounted = useRef(true);
  const paperOwner = useRef({ paperId });
  if (paperOwner.current.paperId !== paperId) paperOwner.current = { paperId };
  const owner = paperOwner.current;
  const dataOwner = useRef<typeof owner | undefined>(undefined);
  const data = dataOwner.current === owner ? loadedData : null;
  const ownsPaper = () => mounted.current && paperOwner.current === owner;
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; guard.current.cancel(); };
  }, []);

  async function load() {
    if (!ownsPaper()) return;
    const ticket = guard.current.next();
    try {
      const result = await call("summaries.list", { paperId });
      if (!ownsPaper() || !guard.current.isCurrent(ticket)) return;
      dataOwner.current = owner;
      setData(result);
      setError("");
    } catch (problem) {
      if (ownsPaper() && guard.current.isCurrent(ticket)) setError(errorText(problem));
    }
  }
  useEffect(() => {
    const requests = guard.current;
    void load();
    return () => requests.cancel();
  }, [paperId, refreshToken]);
  // Another paper: nothing of the previous one may stay on screen.
  useEffect(() => {
    setData(null);
    setSelectedId("");
    setPluginKey("");
    setTab("preview");
    setRawEdit(false);
    // Drafts are keyed by summary id and survive switching between papers.
    setCompareId("");
    setWorking("");
    setNotes([]);
    setLinkNoteId("");
    setArmed("");
    setNoteConflict("");
    setLinking(false);
    setZoteroFor("");
  }, [paperId]);

  const versions: Row[] = useMemo(() => data?.items || [], [data]);
  const focusKey = `${focusSummaryId || ""}:${focusRequestId ?? ""}`;
  const runs: Row[] = data?.runs || [];
  const pluginNotes: Row[] = data?.pluginNotes || [];
  useEffect(() => {
    if (!versions.length && !pluginKey && pluginNotes.length) setPluginKey(pluginNotes[0].key);
  }, [versions.length, pluginKey, pluginNotes]);
  useEffect(() => {
    if (!versions.length) return;
    // A newly generated version is shown once; afterwards the user's own choice stays.
    if (focusSummaryId && focused.current !== focusKey && versions.some((v) => v.id === focusSummaryId)) {
      focused.current = focusKey;
      setSelectedId(focusSummaryId);
      setPluginKey("");
      setTab("preview");
      return;
    }
    if (!versions.some((v) => v.id === selectedId) && !pluginKey) setSelectedId(versions[0].id);
  }, [versions, focusSummaryId, focusKey, selectedId, pluginKey]);

  const selected = versions.find((v) => v.id === selectedId);
  const plugin = pluginNotes.find((note) => note.key === pluginKey);
  const draft = selected ? (drafts[selected.id] ?? selected.content ?? "") : "";
  const dirty = Boolean(selected) && draft !== (selected?.content ?? "");
  const delivery = useRef({ owner, selected, dirty, pluginKey, revision: 0 });
  const previousDelivery = delivery.current;
  const changedDelivery = previousDelivery.owner !== owner || previousDelivery.selected?.id !== selected?.id ||
    previousDelivery.selected?.content !== selected?.content || previousDelivery.selected?.updatedAt !== selected?.updatedAt ||
    previousDelivery.dirty !== dirty || previousDelivery.pluginKey !== pluginKey;
  delivery.current = { owner, selected, dirty, pluginKey, revision: previousDelivery.revision + (changedDelivery ? 1 : 0) };
  const deliveryRevision = delivery.current.revision;
  const canDeliver = (summary: Row) => {
    const current = delivery.current;
    return ownsPaper() && current.owner === owner && current.revision === deliveryRevision && !current.pluginKey && !current.dirty &&
      current.selected !== undefined && current.selected.id === summary.id && current.selected.content === summary.content &&
      current.selected.updatedAt === summary.updatedAt;
  };
  useEffect(() => { setZoteroFor(""); setLinking(false); }, [selectedId, pluginKey, dirty]);
  const others = versions.filter((v) => v.id !== selectedId);
  const compared = others.find((v) => v.id === compareId) || others[0];
  const difference = useMemo(
    () => (tab === "compare" && selected && compared ? diffLines(compared.content || "", selected.content || "") : undefined),
    [tab, selected, compared],
  );

  useEffect(() => {
    if (!focusSummaryId || selected?.id !== focusSummaryId || pluginKey || tab !== "preview" || previewFocused.current === focusKey) return;
    const frame = requestAnimationFrame(() => {
      if (!previewRef.current) return;
      previewRef.current.scrollIntoView({ block: "start", behavior: "auto" });
      previewFocused.current = focusKey;
    });
    return () => cancelAnimationFrame(frame);
  }, [focusSummaryId, focusKey, selected?.id, pluginKey, tab]);

  useEffect(() => {
    if (!focusSummaryId || selected?.id !== focusSummaryId || !selected.content?.trim() || pluginKey || tab !== "preview") return;
    const frame = requestAnimationFrame(() => {
      if (ownsPaper() && previewRef.current) onPresented?.(selected.id);
    });
    return () => cancelAnimationFrame(frame);
  }, [focusSummaryId, selected, pluginKey, tab, onPresented]);

  async function act(name: string, action: () => Promise<void>) {
    if (actionBusy.current === owner || !ownsPaper()) return;
    actionBusy.current = owner;
    setWorking(name);
    try {
      await action();
    } catch (problem) {
      if (ownsPaper()) host.error(errorText(problem));
    } finally {
      if (actionBusy.current === owner) actionBusy.current = undefined;
      if (ownsPaper()) { setWorking(""); setArmed(""); }
    }
  }
  const saveEdit = (summary: Row) =>
    act("edit", async () => {
      await call("summaries.update", { id: summary.id, content: draft, expectedUpdatedAt: summary.updatedAt });
      if (!ownsPaper()) return;
      setDrafts(current => {
        if (current[summary.id] !== draft) return current;
        const { [summary.id]: _saved, ...rest } = current;
        return rest;
      });
      host.notice("已保存修改。原始生成内容仍保留，可以恢复。");
      await load();
    });
  const restoreGenerated = (summary: Row) =>
    act("restore", async () => {
      await call("summaries.update", { id: summary.id, restoreGenerated: true });
      if (!ownsPaper()) return;
      setDrafts(current => {
        if (current[summary.id] !== draft) return current;
        const { [summary.id]: _dropped, ...rest } = current;
        return rest;
      });
      host.notice("已恢复为模型生成的内容");
      await load();
    });
  const saveNote = (summary: Row, mode: "auto" | "new") =>
    act("note", async () => {
      if (!canDeliver(summary)) return;
      const result = await call("summaries.note.save", { id: summary.id, mode });
      if (!ownsPaper()) return;
      if (result.status === "conflict") {
        setNoteConflict(result.message || "关联的笔记已被修改，不会被覆盖。");
        return;
      }
      setNoteConflict("");
      host.notice(
        result.status === "unchanged"
          ? "笔记已是最新，没有改动"
          : result.status === "updated"
            ? "已更新之前保存的笔记"
            : "已保存为工作站笔记，并关联到这篇文献",
      );
      await load();
    });
  const openLinking = () =>
    act("notes", async () => {
      if (!selected || !canDeliver(selected)) return;
      const listed = await call("notes.list", { paperId });
      if (!canDeliver(selected)) return;
      const items: Row[] = listed.items || [];
      setNotes(items);
      setLinkNoteId(items[0]?.id || "");
      setLinking(true);
    });
  const linkNote = (summary: Row) =>
    act("link", async () => {
      if (!canDeliver(summary)) return;
      const result = await call("summaries.note.save", { id: summary.id, mode: linkMode, noteId: linkNoteId });
      if (!ownsPaper()) return;
      host.notice(result.status === "appended" ? "已追加到所选笔记的末尾" : "已关联到所选笔记，笔记内容没有改动");
      setLinking(false);
      await load();
    });
  const copyMarkdown = (summary: Row) =>
    act("copy", async () => {
      if (!canDeliver(summary)) return;
      const exported = await call("summaries.export", { id: summary.id });
      if (!canDeliver(summary)) return;
      await copyText(exported.markdown);
      if (ownsPaper()) host.notice("已复制 Markdown（含来源说明）");
    });
  const exportMarkdown = (summary: Row) =>
    act("export", async () => {
      if (!canDeliver(summary)) return;
      const exported = await call("summaries.export", { id: summary.id });
      if (!canDeliver(summary)) return;
      const path = await saveTextFile(exported.filename, exported.markdown, "md", () => canDeliver(summary));
      if (path && ownsPaper()) host.notice("已导出：" + path);
    });
  const remove = (summary: Row) =>
    act("delete", async () => {
      await call("summaries.delete", { id: summary.id, confirmed: true });
      if (!ownsPaper()) return;
      host.notice("已删除这个版本。已保存的笔记和 Zotero 子笔记不受影响。");
      setSelectedId("");
      await load();
    });
  const discardRun = (run: Row) =>
    act("discard", async () => {
      await call("summaries.run.discard", { runId: run.id });
      if (!ownsPaper()) return;
      await load();
    });

  if (error && !data) return <p className="summary-callout" data-tone="danger" role="alert">{error}</p>;
  if (!data) return <p className="muted" role="status">正在读取总结…</p>;
  const paper: Row = data.paper || {};
  const source: Row = selected?.source || {};
  const coverage: Row = selected?.coverage || {};
  const level = levelInfo(selected?.sourceLevel);
  return (
    <div className="summary-results">
      <aside className="summary-versions" aria-label="版本与历史">
        <h3 title={paper.title || paperId}>{paper.title || paperId}</h3>
        <p className="muted">
          {(paper.authors || []).slice(0, 3).join("、")}
          {paper.year ? `（${paper.year}）` : ""}
        </p>
        <div className="toolbar">
          <Button small onClick={() => host.openPaper(paperId)}>
            打开文献详情
          </Button>
          <Button small icon="refresh" onClick={() => void load()}>
            刷新
          </Button>
        </div>
        {data.warning && (
          <p className="summary-callout" data-tone="warn">
            没有从 Zotero 取得最新的笔记列表，下面的 Zotero 插件笔记来自工作站缓存：{String(data.warning)}
          </p>
        )}
        <h4>已保存的版本（{versions.length}）</h4>
        {!versions.length && <p className="muted">还没有保存的版本。</p>}
        <ul>
          {versions.map((version) => (
            <li key={version.id}>
              <button
                type="button"
                className="summary-version"
                aria-current={version.id === selectedId && !plugin ? "true" : undefined}
                onClick={() => {
                  setSelectedId(version.id);
                  setPluginKey("");
                  setArmed("");
                  setNoteConflict("");
                  setLinking(false);
                }}
              >
                <strong title={versionTitle(version)}>{versionTitle(version)}</strong>
                <span className="muted">
                  {formatTime(version.createdAt)} · {version.model || "模型未报告"}
                  {drafts[version.id] !== undefined && drafts[version.id] !== version.content ? " · 有未保存的修改" : ""}
                </span>
                <span className="summary-flags">
                  <span className="summary-badge" data-tone={levelInfo(version.sourceLevel).tone}>
                    {levelInfo(version.sourceLevel).label}
                  </span>
                  {versionFlags(version)
                    .filter((flag) => flag !== "仅依据摘要")
                    .map((flag) => (
                      <span className="summary-badge" data-tone={flag === "不完整" || flag === "部分覆盖" ? "warn" : "muted"} key={flag}>
                        {flag}
                      </span>
                    ))}
                </span>
              </button>
            </li>
          ))}
        </ul>
        {runs.length > 0 && (
          <>
            <h4>未完成的生成（{runs.length}）</h4>
            <ul>
              {runs.map((run) => {
                const active = activeRunIds.includes(run.id);
                return (
                  <li key={run.id} className="summary-run">
                    <strong>{run.template?.name || "总结"}</strong>
                    <span className="muted">
                      {active ? "正在生成" : runStatusLabels[run.status] || run.status} · 已完成 {run.stepsDone}/{run.stepsTotal} 步 · {formatTime(run.updatedAt)}
                    </span>
                    <ol>
                      {(run.steps || []).map((step: Row) => (
                        <li key={step.id}>
                          {step.title}：{!active && step.status === "running" ? "已中断" : stepStatusLabels[step.status] || step.status}
                          {step.error?.message ? `（${failureLabel(step.error.category)}：${step.error.message}）` : ""}
                          <SavedModelRunActivity models={host.models} requestId={step.modelRunId} saved={step.activity} text={step.text} module="summaries" objectId={run.id} title="总结步骤执行过程" />
                          {step.text && ["failed", "cancelled"].includes(step.status) && <details><summary>本步骤返回的未完成正文</summary><SummaryMarkdown text={step.text} onLink={href => host.openLink(href)} /></details>}
                        </li>
                      ))}
                    </ol>
                    {!active && (
                      <div className="toolbar">
                        <Button small onClick={() => onContinueRun(paperId, run, paper.title || "")}>
                          继续生成
                        </Button>
                        {armed === "run:" + run.id ? (
                          <>
                            <Button small variant="danger" disabled={Boolean(working)} onClick={() => discardRun(run)}>
                              确认丢弃
                            </Button>
                            <Button small variant="ghost" onClick={() => setArmed("")}>
                              取消
                            </Button>
                          </>
                        ) : (
                          <Button small variant="ghost" onClick={() => setArmed("run:" + run.id)}>
                            丢弃
                          </Button>
                        )}
                      </div>
                    )}
                  </li>
                );
              })}
            </ul>
          </>
        )}
        {pluginNotes.length > 0 && (
          <>
            <h4>Zotero 插件生成的总结（只读）</h4>
            <ul>
              {pluginNotes.map((note) => (
                <li key={note.key}>
                  <button
                    type="button"
                    className="summary-version"
                    aria-current={note.key === pluginKey ? "true" : undefined}
                    onClick={() => setPluginKey(note.key)}
                  >
                    <strong title={note.title}>{note.title}</strong>
                    <span className="muted">
                      {note.label}
                      {note.model ? ` · ${note.model}` : ""}
                      {note.generatedAt ? ` · ${formatTime(note.generatedAt)}` : ""}
                    </span>
                    <span className="summary-flags">
                      <span className="summary-badge" data-tone={note.reusable ? "ok" : "warn"}>
                        {note.reusable ? "可作为已有总结" : "不完整，不作为已有总结"}
                      </span>
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
      </aside>

      <section className="summary-detail" aria-label="总结内容">
        {plugin ? (
          <>
            <h3>{plugin.title}</h3>
            <p className="summary-callout" data-tone="muted">
              这是 Zotero 中由插件生成的笔记，只读显示，工作站不会修改它。{plugin.label}
              。
              它没有记录读取了哪个附件和哪些章节，工作站无法核对其来源等级。
              {(plugin.incompleteReasons || []).length > 0 ? ` 未完成的迹象：${plugin.incompleteReasons.join("；")}。` : ""}
            </p>
            <div className="toolbar">
              <Button onClick={() => onRegenerate(paperId, "", paper.title || "")}>用工作站模板另行生成</Button>
            </div>
            {(plugin.model || plugin.generatedAt) && <details className="summary-provenance"><summary>插件生成记录</summary><dl><dt>模型</dt><dd>{plugin.model || "未记录"}</dd><dt>生成时间</dt><dd>{plugin.generatedAt ? formatTime(plugin.generatedAt) : "未记录"}</dd></dl></details>}
            <div className="summary-content">
              <SummaryMarkdown text={plugin.markdown || ""} onLink={(href) => host.openLink(href)} />
            </div>
          </>
        ) : !selected ? (
          <EmptyState
            icon="sparkles"
            title="这篇文献还没有 AI 总结"
            description="选择模板和模型路线后生成。结果会记录实际读取的附件、来源等级和覆盖范围。"
            action={
              <Button variant="primary" onClick={() => onRegenerate(paperId, "", paper.title || "")}>
                生成总结
              </Button>
            }
          />
        ) : (
          <>
            <h3>
              {versionTitle(selected)}
              {selected.latest ? "" : "（旧版本）"}
            </h3>
            {summaryNoticeText(selected) && <p className="summary-reading-warning" role="note">{summaryNoticeText(selected)}</p>}
            <details className="summary-provenance" key={selected.id}>
              <summary>来源与生成记录 · {level.label}</summary>
              {(selected.notices || []).map((notice: string) => <p className="summary-provenance-notice" key={notice}>{notice}</p>)}
            <dl className="summary-meta">
              <div>
                <dt>来源等级</dt>
                <dd>
                  <span className="summary-badge" data-tone={level.tone}>
                    {level.label}
                  </span>{" "}
                  {level.hint}
                </dd>
              </div>
              <div>
                <dt>实际使用的附件</dt>
                <dd>
                  {source.attachmentKey ? (
                    <>
                      {source.attachmentFilename || source.attachmentTitle || source.attachmentLabel || "附件"}（{source.attachmentKey}）{" "}
                      <Button small onClick={() => host.openAttachment({ paperId, attachmentKey: source.attachmentKey })}>
                        打开附件
                      </Button>
                    </>
                  ) : (
                    <>没有读取附件。{source.reason || ""}</>
                  )}
                </dd>
              </div>
              <div>
                <dt>覆盖范围</dt>
                <dd>
                  {selected.coverageText}
                  {(coverage.sections || []).length > 0 && (
                    <details>
                      <summary>各章节的读取情况</summary>
                      <div className="table-scroll">
                        <table>
                          <thead>
                            <tr>
                              <th>编号</th>
                              <th>章节</th>
                              <th>读取</th>
                              <th>字符</th>
                            </tr>
                          </thead>
                          <tbody>
                            {coverage.sections.map((part: Row, index: number) => (
                              <tr key={index}>
                                <td>{part.reference || "—"}</td>
                                <td>{part.heading}</td>
                                <td>
                                  {part.included
                                    ? part.complete
                                      ? "完整"
                                      : "只读取了开头"
                                    : part.reason === "back-matter"
                                      ? "后置部分，不读取"
                                      : "因篇幅未读取"}
                                </td>
                                <td>
                                  {part.characters}/{part.totalCharacters}
                                </td>
                              </tr>
                            ))}
                          </tbody>
                        </table>
                      </div>
                    </details>
                  )}
                </dd>
              </div>
              <div>
                <dt>模型</dt>
                <dd>
                  {selected.model || "路线没有报告模型名称"}（{selected.routeLabel || (selected.route === "provider" ? "API 服务" : "Agent")}）
                </dd>
              </div>
              <div>
                <dt>模板</dt>
                <dd>
                  {selected.templateName} v{selected.templateVersion} · {selected.template?.modeLabel || ""}
                  {selected.template?.overridden ? " · 修改过的内置模板" : ""}
                </dd>
              </div>
              <div>
                <dt>生成时间</dt>
                <dd>{formatTime(selected.createdAt)}</dd>
              </div>
              <div>
                <dt>人工修改</dt>
                <dd>
                  {selected.edited
                    ? `已修改（${formatTime(selected.editedAt)}）。重新生成会保存为新版本，不会覆盖这里的内容。`
                    : "未修改"}
                </dd>
              </div>
              <div>
                <dt>研究问题</dt>
                <dd>{selected.variables?.researchQuestion || "（未指定）"}</dd>
              </div>
              {selected.noteId && (
                <div>
                  <dt>关联笔记</dt>
                  <dd>
                    <Button small onClick={() => host.openNote(selected.noteId)}>
                      打开笔记
                    </Button>
                  </dd>
                </div>
              )}
              {(selected.zotero?.writes || []).length > 0 && (
                <div>
                  <dt>Zotero 子笔记</dt>
                  <dd>
                    {selected.zotero.writes.map((written: Row) => `${written.noteKey}（${formatTime(written.writtenAt)}）`).join("、")}
                  </dd>
                </div>
              )}
            </dl>
            </details>

            <div className="toolbar" aria-label="总结操作">
              {selected.runId && host.openSummaryConversation && <Button disabled={Boolean(working)} onClick={() => host.openSummaryConversation?.(selected.runId)}>查看 / 继续总结对话</Button>}
              <Button disabled={Boolean(working)} icon="save" onClick={() => saveNote(selected, "auto")}>
                保存为笔记
              </Button>
              <Button disabled={Boolean(working)} icon="link" onClick={openLinking}>
                关联已有笔记
              </Button>
              <Button disabled={Boolean(working)} onClick={() => copyMarkdown(selected)}>
                复制 Markdown
              </Button>
              <Button disabled={Boolean(working)} icon="export" onClick={() => exportMarkdown(selected)}>
                导出 Markdown
              </Button>
              <Button disabled={Boolean(working)} onClick={() => { if (actionBusy.current !== owner && canDeliver(selected)) setZoteroFor(selected.id); }}>
                保存到 Zotero…
              </Button>
              <Button disabled={Boolean(working)} icon="refresh" onClick={() => onRegenerate(paperId, source.consideredAttachmentKey || source.attachmentKey || "", paper.title || "")}>
                重新生成为新版本
              </Button>
              {armed === "delete" ? (
                <>
                  <Button variant="danger" disabled={Boolean(working)} onClick={() => remove(selected)}>
                    确认删除 v{selected.version}
                  </Button>
                  <Button variant="ghost" onClick={() => setArmed("")}>
                    取消
                  </Button>
                </>
              ) : (
                <Button variant="ghost" disabled={Boolean(working)} onClick={() => setArmed("delete")}>
                  删除此版本
                </Button>
              )}
            </div>
            {dirty && (
              <p className="summary-callout" data-tone="warn">
                这个版本有未保存的修改。请先保存修改，或放弃修改后，再复制、导出、保存为笔记或写入 Zotero。
              </p>
            )}
            {noteConflict && (
              <div className="summary-callout" data-tone="warn" role="status">
                <p>{noteConflict}</p>
                <Button small disabled={Boolean(working)} onClick={() => saveNote(selected, "new")}>
                  另存为新笔记
                </Button>
              </div>
            )}
            {linking && (
              <div className="summary-callout" data-tone="muted">
                {notes.length ? (
                  <>
                    <label className="summary-field">
                      <span>这篇文献的工作站笔记</span>
                      <select value={linkNoteId} onChange={(event) => setLinkNoteId(event.target.value)}>
                        {notes.map((note) => (
                          <option key={note.id} value={note.id}>
                            {note.title || note.id}（{formatTime(note.updatedAt)}）
                          </option>
                        ))}
                      </select>
                    </label>
                    <label className="summary-check">
                      <input type="radio" name="summary-link-mode" checked={linkMode === "link"} onChange={() => setLinkMode("link")} />
                      只关联，不改动笔记内容
                    </label>
                    <label className="summary-check">
                      <input type="radio" name="summary-link-mode" checked={linkMode === "append"} onChange={() => setLinkMode("append")} />
                      把这份总结追加到笔记末尾
                    </label>
                    <div className="toolbar">
                      <Button small variant="primary" disabled={!linkNoteId || Boolean(working)} onClick={() => linkNote(selected)}>
                        确定
                      </Button>
                      <Button small variant="ghost" onClick={() => setLinking(false)}>
                        取消
                      </Button>
                    </div>
                  </>
                ) : (
                  <>
                    <p>这篇文献还没有工作站笔记。可以先“保存为笔记”。</p>
                    <Button small variant="ghost" onClick={() => setLinking(false)}>
                      关闭
                    </Button>
                  </>
                )}
              </div>
            )}

            <Tabs
              label="总结内容视图"
              active={tab}
              onChange={(id) => setTab(id as ContentTab)}
              items={[
                { id: "preview", label: "预览" },
                { id: "edit", label: dirty ? "编辑（未保存）" : "编辑" },
                { id: "compare", label: "版本对比" },
                { id: "steps", label: `生成步骤（${(selected.steps || []).length}）` },
              ]}
            />
            {tab === "preview" && (
              <div className="summary-content" ref={previewRef}>
                <SummaryMarkdown text={selected.content || ""} onLink={(href) => host.openLink(href)} />
              </div>
            )}
            {tab === "edit" && (
              <div className="summary-edit">
                <div className="toolbar">
                  <Button aria-pressed={!rawEdit} onClick={() => setRawEdit(false)}>编辑正文</Button>
                  <Button aria-pressed={rawEdit} onClick={() => setRawEdit(true)}>完整原始 Markdown</Button>
                </div>
                <textarea
                  key={rawEdit ? "raw" : "body"}
                  aria-label={rawEdit ? "完整总结原文（Markdown）" : "总结正文（Markdown）"}
                  value={rawEdit ? draft : summaryReadingView(draft).body}
                  spellCheck={false}
                  onChange={(event) => setDrafts({ ...drafts, [selected.id]: rawEdit ? event.target.value : updateSummaryBody(draft, event.target.value) })}
                />
                <div className="toolbar">
                  <Button variant="primary" disabled={!dirty || !draft.trim() || Boolean(working)} onClick={() => saveEdit(selected)}>
                    保存修改
                  </Button>
                  <Button disabled={!dirty || Boolean(working)} onClick={() => { if (actionBusy.current !== owner) setDrafts(({ [selected.id]: _dropped, ...rest }) => rest); }}>
                    放弃未保存的修改
                  </Button>
                  {selected.edited && (
                    <Button disabled={Boolean(working)} onClick={() => restoreGenerated(selected)}>
                      恢复为模型生成的内容
                    </Button>
                  )}
                  <span>修改只保存在这个版本中；模型生成的原文仍保留。</span>
                </div>
              </div>
            )}
            {tab === "compare" &&
              (compared && difference ? (
                <div className="summary-compare">
                  <label className="summary-field">
                    <span>与哪个版本比较</span>
                    <select value={compared.id} onChange={(event) => setCompareId(event.target.value)}>
                      {others.map((version) => (
                        <option key={version.id} value={version.id}>
                          {versionTitle(version)} · {formatTime(version.createdAt)}
                          {version.edited ? " · 已人工修改" : ""}
                        </option>
                      ))}
                    </select>
                  </label>
                  <p className="muted">
                    相对于 {versionTitle(compared)}：新增 {difference.added} 行，删除 {difference.removed} 行。
                    {difference.unaligned ? " 文本过长，未逐行对齐。" : ""}
                    {difference.added + difference.removed === 0 ? " 两个版本的内容相同。" : ""}
                  </p>
                  <div className="summary-diff" tabIndex={0} aria-label="版本差异">
                    {difference.lines.map((line, index) => (
                      <div key={index} className={"summary-diff-line " + line.kind}>
                        <span aria-hidden="true">{line.kind === "added" ? "+" : line.kind === "removed" ? "−" : " "}</span>
                        <span className="summary-visually-hidden">{line.kind === "added" ? "新增：" : line.kind === "removed" ? "删除：" : ""}</span>
                        <span>{line.text || " "}</span>
                      </div>
                    ))}
                  </div>
                </div>
              ) : (
                <p className="muted">这篇文献只有一个版本，没有可以比较的对象。</p>
              ))}
            {tab === "steps" && (
              <ol className="summary-step-list">
                {(selected.steps || []).map((step: Row) => (
                  <li key={step.id}>
                    <strong>{step.title}</strong>
                    <SavedModelRunActivity models={host.models} requestId={step.modelRunId} saved={step.activity} text={step.text} module="summaries" objectId={selected.runId || ""} title="已保存的总结步骤执行过程" />
                    <span className="muted">
                      {" "}
                      {stepStatusLabels[step.status] || step.status} · 模型 {step.model || "未报告"} · 尝试 {step.attempts} 次
                      {step.truncated ? " · 输出被截断" : ""}
                    </span>
                    <details className="summary-step-provenance"><summary>这一步的来源</summary><p className="muted">
                      {step.kind === "merge"
                        ? "整合步骤：只读取各阶段的结果，不读取文献。"
                        : `读取的证据：${(step.references || []).join("、") || "无"}（${step.evidenceCharacters || 0} 个字符）${step.focusFallback ? "；指定的章节没有识别到，读取了全部章节" : ""}`}
                    </p></details>
                    <details>
                      <summary>这一步的输出</summary>
                      <div className="summary-content">
                        <SummaryMarkdown text={step.text || ""} onLink={(href) => host.openLink(href)} />
                      </div>
                    </details>
                  </li>
                ))}
              </ol>
            )}
          </>
        )}
      </section>
      {zoteroFor && selected?.id === zoteroFor && !dirty && (
        <ZoteroWriteDialog host={host} summaryId={zoteroFor} canWrite={() => canDeliver(selected)} onClose={() => setZoteroFor("")} onChanged={() => void load()} />
      )}
    </div>
  );
}
