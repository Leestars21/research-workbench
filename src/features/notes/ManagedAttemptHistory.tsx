import type { Row } from "../../shared/api";
import { answerStatus, GenerationRecord } from "../agents/ReadingSessionBar";
import { Markdown } from "./Markdown";
import { managedBlockAttempts } from "./managed-session-note";

export function ManagedAttemptHistory({ block, attempts, onLink }: {
  block: Row;
  attempts?: unknown;
  onLink(href: string): void;
}) {
  const records = managedBlockAttempts(block, attempts);
  if (records.length < 2) return null;
  return <details className="attempt-history" data-message-id={block.messageId}>
    <summary>生成尝试历史 ({records.length})</summary>
    <div>{records.map((attempt, index) => <section key={attempt.id || index} data-attempt-id={attempt.id} data-status={attempt.status}>
      <small>{answerStatus(attempt.status)}</small>
      <Markdown text={typeof attempt.text === "string" && attempt.text ? attempt.text : "未生成内容"} onLink={onLink} />
      <GenerationRecord audit={attempt.generation} />
    </section>)}</div>
  </details>;
}
