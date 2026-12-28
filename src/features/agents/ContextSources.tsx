import { useEffect, useMemo, useRef, useState } from "react";
import { paperLink } from "../../shared/attachments";
import type { AttachmentRef, ProjectContextBundle, WorkbenchHost } from "../../shared/contracts";
import ProjectContextSources from "../projects/ProjectContextSources";
import { projectReadEvidenceRecord } from "../projects/project-read-evidence";
import { Icon, Progress } from "../../shared/ui";
import type { ContextRecord } from "./agent-context";
import {
  describeContext,
  type ContextNotice,
  type PassageView,
  type SourceAction,
  type SourceView,
} from "./context-view";
import "./agent-context.css";

/** Sections of one attachment the user wants read in depth. */
export type SectionRequest = {
  ref: AttachmentRef;
  title: string;
  sections: Array<{ sectionId: string; heading: string }>;
};

type Props = {
  /** What a question was, or would be, given. */
  record: ContextRecord;
  /** Historical answer evidence is read-only and keeps routine process details folded. */
  mode?: "prepare" | "answer";
  host: Pick<WorkbenchHost, "openAttachment" | "openPaper" | "openLink">;
  /**
   * Carries out a step that changes the context of the next question: choosing an
   * attachment, leaving a source out, restoring it. Absent: those steps are not offered.
   */
  onAction?: (action: SourceAction) => void;
  /** Reacts to "提高预算" / "仅用选区" next to a notice. Absent: not offered. */
  onNotice?: (action: NonNullable<ContextNotice["action"]>) => void;
  /** Asks for sections of a document to be read in depth. Absent: not offered. */
  onReadSections?: (request: SectionRequest) => void;
  /** A citation mark to bring into view, e.g. after the user clicked `[E3]` in an answer. */
  reveal?: { reference: string; at: number };
  /** Controls that change state are inert while the agent is busy. */
  disabled?: boolean;
  /** Only set for an audited answer; omitted for scope checks and preparation. */
  citedReferences?: string[];
};

/** Passages up to this length are shown whole; longer ones open on request. */
const QUOTE_PREVIEW = 240;

/**
 * The sources and passages of one context: which paper and attachment, at what level and
 * how it was read, and for every passage its citation mark, section, text and page. A page
 * is a button only when the workbench confirmed it for the current PDF.
 */
export default function ContextSources(props: Props) {
  const record = projectReadEvidenceRecord(props.record);
  return record.context?.bundleKind === "project"
    ? <ProjectContextSources bundle={record.context as unknown as ProjectContextBundle} host={props.host} historical={props.mode === "answer"} reveal={props.reveal} citedReferences={props.citedReferences} />
    : <LiteratureContextSources {...props} />;
}

function LiteratureContextSources({
  record,
  mode = "prepare",
  host,
  onAction,
  onNotice,
  onReadSections,
  reveal,
  disabled = false,
  citedReferences,
}: Props) {
  const readOnly = mode === "answer";
  const view = useMemo(() => describeContext(record), [record]);
  const sourceCited = (source: SourceView) => source.passages.some(passage => citedReferences?.includes(passage.reference));
  const orderedSources = readOnly && citedReferences ? [...view.sources].sort((a, b) => Number(sourceCited(b)) - Number(sourceCited(a))) : view.sources;
  const citedSources = orderedSources.filter(sourceCited).length;
  const [openSources, setOpenSources] = useState<Record<string, boolean>>({});
  const [openQuotes, setOpenQuotes] = useState<Record<string, boolean>>({});
  const root = useRef<HTMLDivElement>(null);
  // Few sources are shown with their passages; many start collapsed.
  const openByDefault = view.sources.length <= 2;
  const isOpen = (source: SourceView) => openSources[source.key] ?? openByDefault;

  useEffect(() => {
    if (!reveal) return;
    const source = view.sources.find((entry) =>
      entry.passages.some((passage) => passage.reference === reveal.reference),
    );
    if (!source) return;
    setOpenSources((previous) => ({ ...previous, [source.key]: true }));
    // After the passage list has rendered.
    const frame = requestAnimationFrame(() => {
      const target = root.current?.querySelector<HTMLElement>(
        `[data-reference="${reveal.reference}"]`,
      );
      target?.scrollIntoView({ block: "nearest" });
      target?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
  }, [reveal, view]);

  function run(action: SourceAction) {
    if (action.kind === "open-attachment") host.openAttachment(action.ref);
    else if (action.kind === "open-paper") host.openPaper(action.paperId);
    else if (!readOnly) onAction?.(action);
  }
  function openPage(passage: PassageView) {
    if (!passage.linkable || passage.page === null) return;
    if (passage.attachmentKey)
      host.openAttachment(
        { paperId: passage.paperId, attachmentKey: passage.attachmentKey },
        { page: passage.page, quote: passage.quote },
      );
    // A selection that does not name its attachment: the shell resolves the open PDF.
    else host.openLink(paperLink(passage.paperId, passage.page));
  }

  if (view.empty)
    return (
      <div className="acx-sources" ref={root}>
        <div className="acx-empty">
          {view.headline}。{!readOnly && view.promptLabel}
        </div>
      </div>
    );

  const used = view.totals.maxCharacters
    ? (view.totals.characters / view.totals.maxCharacters) * 100
    : undefined;
  const renderNotices = (items: ContextNotice[]) => items.length > 0 && (
    <ul className="acx-notices" aria-label="覆盖与降级提示">
      {items.map((notice) => (
        <li key={notice.code} data-tone={notice.tone}>
          <span>{notice.text}</span>
          {notice.action && onNotice && !readOnly && (
            <button
              type="button"
              disabled={disabled}
              onClick={() => onNotice(notice.action!)}
            >
              {notice.action === "raise-budget" ? "提高预算" : "仅用选区"}
            </button>
          )}
        </li>
      ))}
    </ul>
  );
  const technicalCodes = ["budget-cut", "document-truncated", "index-not-on-demand"];
  const technicalNotices = view.notices.filter(notice => technicalCodes.includes(notice.code));
  const ordinaryNotices = view.notices.filter(notice => !technicalCodes.includes(notice.code));
  const notices = renderNotices(view.notices);
  return (
    <div className={readOnly ? "acx-sources acx-answer-sources" : "acx-sources"} ref={root}>
      <div className="acx-headline">
        <strong>{view.headline}</strong>
      </div>
      {readOnly ? (
        (view.retrievalNote || view.notices.length > 0) && (
          <details className="acx-source-process">
            <summary>资料状态与检索详情</summary>
            {view.retrievalNote && <div className="acx-note">{view.retrievalNote}</div>}
            {notices}
          </details>
        )
      ) : (
        <>
          {renderNotices(ordinaryNotices)}
          {technicalNotices.length > 0 && <p className="acx-source-problem">部分原文未提供，请查看读取详情；可缩小资料范围或调整读取上限。</p>}
          {(view.budgetLabel || view.promptLabel || view.retrievalNote || technicalNotices.length > 0) && <details className="acx-source-process acx-advanced">
            <summary>高级读取详情</summary>
            {view.budgetLabel && <div className="acx-meter">
              <span title="按原文字符数计，每段另计 200 字符的来源信息">{view.budgetLabel}</span>
              <Progress label={view.budgetLabel} value={used} />
            </div>}
            {view.totals.estimatedTokens > 0 && <div className="acx-note" title="按字符粗略估算；不同模型的计数方式不同">原文约 {view.totals.estimatedTokens.toLocaleString("en-US")} tokens（估算）</div>}
            {view.promptLabel && <div className="acx-note">{view.promptLabel}</div>}
            {view.retrievalNote && <div className="acx-note">{view.retrievalNote}</div>}
            {renderNotices(technicalNotices)}
          </details>}
        </>
      )}

      <ul className="acx-list" aria-label="资料来源">
        {orderedSources.map((source, index) => {
          const open = isOpen(source);
          const actions = source.actions.filter(
            (action) =>
              action.kind === "open-attachment" || action.kind === "open-paper" || (!readOnly && onAction),
          );
          const facts = [
            source.indexLabel && `索引：${source.indexLabel}`,
            source.pageNote,
            source.candidates.length > 0 && `可选的 PDF：${source.candidates.join("、")}`,
            source.reason,
          ].filter(Boolean);
          return (
            <li key={source.key} className="acx-source" data-tone={source.tone}>
              {readOnly && citedReferences && (index === 0 || sourceCited(source) !== sourceCited(orderedSources[index - 1])) && <h4 className="acx-citation-group">{sourceCited(source) ? `回答已引用的来源 (${citedSources})` : `本轮提供但未引用的来源 (${orderedSources.length - citedSources})`}</h4>}
              <div className="acx-source-head">
                <button
                  type="button"
                  className="acx-toggle"
                  aria-expanded={open}
                  title={source.title}
                  onClick={() =>
                    setOpenSources((previous) => ({ ...previous, [source.key]: !open }))
                  }
                >
                  <Icon name={open ? "chevronDown" : "chevron"} size={13} />
                  <span>{source.title}</span>
                </button>
                <span className="acx-level" data-tone={source.tone}>
                  {source.levelLabel}
                </span>
              </div>
              <div className="acx-meta">
                {source.attachmentLabel && (
                  <span title={source.attachmentLabel}>
                    附件：{source.attachmentLabel}
                    {source.chosenByLabel && `（${source.chosenByLabel}）`}
                  </span>
                )}
                {source.retrievalLabel && (!readOnly || open) && <span>{source.retrievalLabel}</span>}
                {source.countLabel && <span>{source.countLabel}</span>}
              </div>
              {source.problem && <div className="acx-source-problem">{source.problem}</div>}
              {source.missingFacets.length > 0 && (!readOnly || open) && (
                <div className="acx-source-problem">
                  没有检出的要点：{source.missingFacets.join("、")}
                </div>
              )}
              {actions.length > 0 && (
                <div className="acx-actions">
                  {actions.map((action) => (
                    <button
                      key={action.kind + action.label}
                      type="button"
                      disabled={
                        disabled &&
                        action.kind !== "open-attachment" &&
                        action.kind !== "open-paper"
                      }
                      onClick={() => run(action)}
                    >
                      {action.label}
                    </button>
                  ))}
                </div>
              )}
              {open && (
                <>
                  {facts.map((fact) => (
                    <div key={String(fact)} className="acx-facts">
                      {fact}
                    </div>
                  ))}
                  {source.passages.length > 0 && (
                    <ol className="acx-passages">
                      {source.passages.map((passage) => {
                        const long = passage.quote.length > QUOTE_PREVIEW;
                        const quoteOpen = openQuotes[passage.reference] ?? false;
                        return (
                          <li
                            key={passage.reference}
                            className="acx-passage"
                            data-reference={passage.reference}
                            data-revealed={reveal?.reference === passage.reference}
                            tabIndex={-1}
                          >
                            <div className="acx-passage-head">
                              <span className="acx-ref">{passage.reference}</span>
                              {passage.kindLabel && (
                                <span className="acx-chip">{passage.kindLabel}</span>
                              )}
                              {passage.facetLabel && (
                                <span className="acx-chip" title="这段原文是为这个要点检索的">
                                  {passage.facetLabel}
                                </span>
                              )}
                              <span className="acx-section" title={passage.section}>
                                {passage.section}
                              </span>
                              {passage.linkable ? (
                                <button
                                  type="button"
                                  title={`${passage.pageStatusDetail}在阅读器中打开这一页。`}
                                  onClick={() => openPage(passage)}
                                >
                                  {passage.pageLabel}
                                </button>
                              ) : (
                                <span className="acx-page-plain" title={passage.pageStatusDetail}>
                                  {passage.pageLabel}
                                </span>
                              )}
                            </div>
                            {/* Only a long passage is cut to a few lines, and it can be opened. */}
                            <div className={!long || quoteOpen ? "acx-quote open" : "acx-quote"}>
                              {passage.quote}
                              {passage.shortened && "…"}
                            </div>
                            {long && (
                              <button
                                type="button"
                                className="btn-ghost"
                                aria-expanded={quoteOpen}
                                onClick={() =>
                                  setOpenQuotes((previous) => ({
                                    ...previous,
                                    [passage.reference]: !quoteOpen,
                                  }))
                                }
                              >
                                {quoteOpen
                                  ? "收起"
                                  : "展开这段原文"}
                              </button>
                            )}
                            <div className="acx-version" title={passage.pageStatusDetail}>
                              {[passage.pageStatusLabel, passage.versionLabel]
                                .filter(Boolean)
                                .join(" · ")}
                            </div>
                          </li>
                        );
                      })}
                    </ol>
                  )}
                </>
              )}
            </li>
          );
        })}
      </ul>

      {!readOnly && view.document && onReadSections && view.document.sections.length > 0 && (
        <details>
          <summary>没有读完的章节（{view.document.sections.length}）</summary>
          <ul className="acx-list">
            {view.document.sections.map((section) => (
              <li key={section.sectionId} className="acx-source">
                <div className="acx-source-head">
                  <span className="acx-section" title={section.heading}>
                    {section.heading}
                  </span>
                  <span className="acx-page-plain">
                    {section.state === "partial" ? "只读了开头" : "未读取"} ·{" "}
                    {section.totalCharacters.toLocaleString("en-US")} 字符
                  </span>
                  <button
                    type="button"
                    disabled={disabled}
                    onClick={() =>
                      onReadSections({
                        ref: view.document!.ref,
                        title: view.document!.title,
                        sections: [{ sectionId: section.sectionId, heading: section.heading }],
                      })
                    }
                  >
                    精读这一章节
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}
