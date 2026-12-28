import { useEffect, useMemo, useRef, useState } from "react";
import type { Row } from "../../shared/api";
import { Button, Icon } from "../../shared/ui";
import { Markdown } from "../notes/Markdown";
import { useNoteImages } from "../notes/ZoteroNoteBody";
import type { CoreCall } from "./attachment-picker";
import { quickView, type QuickAspect } from "./detail-model";
import { Badge, Banner, Section } from "./detail-parts";

export type QuickHandlers = {
  /** Opens the AI summary view for this paper. Nothing is generated from this page. */
  summarize(): void;
  /** Unfolds a note in the notes block of the page (`NoteCard.id`). */
  showNote(noteCardId: string): void;
  /** Opens a workbench note in the editor. */
  openNote(noteId: string): void;
  openLink(href: string): void;
};

/**
 * B: what an existing summary says about the seven questions a first reading asks. The
 * block only reads summaries that already exist, names which one it shows and what that
 * one was written from, and leaves a question empty when the summary does not answer it.
 */
export function QuickSection({
  anchor,
  detail,
  paperId,
  call,
  defaultOpen = [],
  handlers,
}: {
  anchor: string;
  detail: Row;
  paperId: string;
  call: CoreCall;
  /** Aspects unfolded from the start (their ids); "full" unfolds the whole summary. */
  defaultOpen?: string[];
  handlers: QuickHandlers;
}) {
  const [sourceId, setSourceId] = useState("");
  const [open, setOpen] = useState<string[]>(defaultOpen);
  const view = useMemo(() => quickView(detail, sourceId), [detail, sourceId]);
  const selected = view.selected;
  // A summary without sections cannot be shown aspect by aspect: its text is shown whole.
  const whole = !!selected && !view.structured;
  // Pictures of a plugin note are read only once something of it is unfolded.
  const images = useNoteImages({
    call,
    paperId,
    noteKey: selected?.noteKey || "",
    images: selected?.images,
    revision: selected?.revision,
    enabled: open.length > 0 || whole,
  });
  // Another summary was chosen: what was unfolded belonged to the previous one.
  const shownSource = useRef(selected?.id);
  useEffect(() => {
    if (shownSource.current === selected?.id) return;
    shownSource.current = selected?.id;
    setOpen([]);
  }, [selected?.id]);
  const toggle = (id: string) =>
    setOpen((ids) =>
      ids.includes(id) ? ids.filter((item) => item !== id) : [...ids, id],
    );
  const body = (text: string) => (
    <div className="note-markdown">
      <Markdown text={text} images={images} onLink={handlers.openLink} />
    </div>
  );
  // Generated notes that exist but are not used here, so that their absence is explained.
  const skipped = view.skipped.length > 0 && (
    <Banner tone="muted">
      有 {view.skipped.length} 条插件生成的笔记没有被采用：
      {view.skipped
        .map((item) => `“${item.title}”（${item.reason}）`)
        .join("；")}
      。它们仍可在下方“笔记”中阅读。
    </Banner>
  );

  if (!selected)
    return (
      <Section anchor={anchor} title="快速了解">
        <div className="lit-empty">
          <p>
            <strong>尚未生成总结</strong>
          </p>
          <p className="lit-hint">
            这里显示已有 AI
            总结的各部分；详细总结按基本信息、整体概括、方法、实验设置、结果分析、局限、启发、术语和一句话展示。工作站不会在你没有要求时调用模型。
          </p>
          <Button
            small
            variant="primary"
            icon="sparkles"
            onClick={handlers.summarize}
          >
            生成 AI 总结
          </Button>
        </div>
        {skipped}
      </Section>
    );

  const aspect = (item: QuickAspect) => {
    const id = anchor + "-" + item.id;
    const shown = open.includes(item.id);
    if (!item.markdown?.trim()) return null;
    return (
      <li key={item.id} className="lit-aspect">
        <button
          type="button"
          className="lit-fold lit-aspect-head"
          aria-expanded={shown}
          aria-controls={id}
          onClick={() => toggle(item.id)}
        >
          <Icon name={shown ? "chevronDown" : "chevron"} size={14} />
          <span className="lit-aspect-label">{item.label}</span>
          {!shown && <span className="lit-aspect-preview">{item.preview}</span>}
        </button>
        <div id={id} hidden={!shown} className="lit-aspect-body">
          {shown && body(item.markdown)}
          {shown && item.headings.length > 0 && (
            <p className="lit-hint">
              取自总结的小节：{item.headings.join("、")}
            </p>
          )}
        </div>
      </li>
    );
  };
  const fullShown = whole || open.includes("full");
  return (
    <Section
      anchor={anchor}
      title="快速了解"
      actions={
        <Button small icon="sparkles" onClick={handlers.summarize}>
          生成 / 管理 AI 总结
        </Button>
      }
    >
      <div className="lit-quick-source">
        {view.sources.length > 1 ? (
          <label>
            <span>总结来源</span>
            <select
              aria-label="总结来源"
              value={selected.id}
              onChange={(event) => setSourceId(event.target.value)}
            >
              {view.sources.map((source) => (
                <option key={source.id} value={source.id}>
                  {source.originLabel} · {source.levelLabel} · {source.title}
                </option>
              ))}
            </select>
          </label>
        ) : (
          <span className="lit-quick-title" title={selected.title}>
            {selected.title}
          </span>
        )}
        <Badge tone="accent">{selected.originLabel}</Badge>
        <Badge
          tone={selected.levelTone}
          title="这份总结是依据什么写成的。仅摘要的总结不代表全文结论。"
        >
          依据：{selected.levelLabel}
        </Badge>
        {selected.detail && <span className="lit-hint">{selected.detail}</span>}
        {selected.noteKey && (
          <Button
            small
            variant="ghost"
            onClick={() => handlers.showNote("zotero:" + selected.noteKey)}
          >
            查看原笔记
          </Button>
        )}
        {selected.noteId && (
          <Button
            small
            variant="ghost"
            onClick={() => handlers.openNote(selected.noteId)}
          >
            打开关联笔记
          </Button>
        )}
      </div>
      {selected.warnings.map((warning, index) => (
        <Banner key={index} tone="warn">
          {warning}
        </Banner>
      ))}
      {whole ? (
        <p className="lit-hint">这份总结没有按要点分节，以下是它的全文。</p>
      ) : (
        <ul className="lit-aspects">{view.aspects.map(aspect)}</ul>
      )}
      <div className="lit-quick-full">
        {!whole && (
          <button
            type="button"
            className="lit-fold"
            aria-expanded={fullShown}
            aria-controls={anchor + "-full"}
            onClick={() => toggle("full")}
          >
            <Icon name={fullShown ? "chevronDown" : "chevron"} size={14} />
            <span>总结全文</span>
          </button>
        )}
        <div id={anchor + "-full"} hidden={!fullShown}>
          {fullShown && body(selected.markdown)}
        </div>
      </div>
      {skipped}
    </Section>
  );
}
