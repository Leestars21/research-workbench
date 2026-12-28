import { useState } from "react";
import type { Row } from "../../shared/api";
import { Markdown } from "./Markdown";
import { ZoteroNoteBody } from "./ZoteroNoteBody";
import { managedBlockPresentation, managedBlockQuestion } from "./managed-session-note";
import { ManagedAttemptHistory } from "./ManagedAttemptHistory";
import { answerStatus, GenerationRecord } from "../agents/ReadingSessionBar";
import type { NoteDocument as Document } from "./note-reader-state";
import "./note-reader.css";

function ReadBlock({
  block,
  attempts,
  latest,
  onLink,
}: {
  block: Row;
  attempts?: unknown;
  latest: boolean;
  onLink(href: string): void;
}) {
  const [shown, setShown] = useState(latest);
  const [open, setOpen] = useState(latest);
  const question = managedBlockQuestion(block);
  const shortQuestion = Array.from(question).slice(0, 48).join("");
  const presentation = managedBlockPresentation(block);
  const unchanged = block.content === block.baseContent;
  const evidence = unchanged
    ? /^\*\*对应证据\*\*\s*$/m.exec(presentation.before)
    : null;
  const body = evidence
    ? presentation.before.slice(0, evidence.index)
    : presentation.before;
  const source = evidence ? presentation.before.slice(evidence.index) : "";
  let audit: Row | undefined;
  if (presentation.audit) {
    try {
      const value = JSON.parse(
        presentation.audit.match(/```json\s*\n([\s\S]*?)\n```/)?.[1] || "null",
      );
      if (value && typeof value === "object") {
        audit = { requested: {}, sent: {}, confirmed: {} };
        for (const group of ["requested", "sent", "confirmed"])
          for (const key of [
            "model",
            "reasoningEffort",
            "timeoutSeconds",
            "temperature",
            "maxTokens",
          ]) {
            const entry = value[group]?.[key];
            if (
              typeof entry === "string" ||
              typeof entry === "number" ||
              entry === null
            )
              audit[group][key] = entry;
          }
      }
    } catch {
      /* The original saved text remains unchanged. */
    }
  }
  return (
    <details
      className="note-reader-block"
      open={open}
      onToggle={(event) => {
        if (event.target !== event.currentTarget) return;
        setOpen(event.currentTarget.open);
        if (event.currentTarget.open) setShown(true);
      }}
    >
      <summary>
        <span>问答 · {answerStatus(block.status)}</span>
        {!open && question && <span className="note-reader-block-question" title={question}>{shortQuestion}{Array.from(question).length > 48 ? "…" : ""}</span>}
      </summary>
      {shown && (
        <div className="note-markdown">
          <Markdown text={body} onLink={onLink} />
          {source && (
            <details className="note-reader-sources">
              <summary>原文与来源</summary>
              <Markdown text={source} onLink={onLink} />
            </details>
          )}
          <GenerationRecord audit={audit} />
          {presentation.after && (
            <Markdown text={presentation.after} onLink={onLink} />
          )}
          <ManagedAttemptHistory block={block} attempts={attempts} onLink={onLink} />
        </div>
      )}
    </details>
  );
}

export default function NoteDocument({
  document,
  call,
  onLink,
}: {
  document: Document;
  call(op: string, args?: Row): Promise<any>;
  onLink(href: string): void;
}) {
  const { note, target, card } = document;
  if (target.source === "zotero" && card)
    return (
      <ZoteroNoteBody
        call={call}
        paperId={target.paperId!}
        noteKey={target.noteKey!}
        markdown={card.markdown}
        images={card.images}
        revision={card.contentSha256}
        onLink={onLink}
      />
    );
  const blocks = Array.isArray(note.managedBlocks) ? note.managedBlocks : [];
  if (!note.manualDocument && blocks.length)
    return (
      <div className="note-reader-managed">
        {blocks.map((block: Row, index: number) => (
          <ReadBlock
            key={block.id || index}
            block={block}
            attempts={note.attempts}
            latest={index === blocks.length - 1}
            onLink={onLink}
          />
        ))}
        {note.humanContent && (
          <section className="note-markdown">
            <h2>我的补充</h2>
            <Markdown text={note.humanContent} onLink={onLink} />
          </section>
        )}
      </div>
    );
  return (
    <article className="note-markdown">
      <Markdown text={note.content || ""} onLink={onLink} />
    </article>
  );
}
