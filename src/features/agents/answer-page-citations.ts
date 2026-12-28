import type { AttachmentRef } from "../../shared/contracts.ts";
import type { Row } from "../../shared/api.ts";
import type { ContextRecord } from "./agent-context.ts";
import { auditCitations, citePrefix, resolveCitation } from "./citations.ts";
import { contextSnapshots } from "../../shared/source-version.ts";
import { projectReadEvidenceRecord } from "../projects/project-read-evidence.ts";

export type AnswerPageCitation = {
  reference: string;
  ref: AttachmentRef;
  page: number;
  quote: string;
  sourceSnapshot: Row;
};

/** Shortcuts beside an answer use only sent, versioned evidence; full audits stay in details. */
export function answerPageCitations(
  answer: string | undefined,
  record: ContextRecord,
  earlier: ContextRecord[] = [],
): AnswerPageCitation[] {
  if (!answer?.trim() || !record.receipt?.sentAt) return [];
  const evidence = projectReadEvidenceRecord(record)!;
  const budget = record.receipt.readingBudget;
  const citations: AnswerPageCitation[] = [];
  for (const reference of auditCitations(answer, evidence, earlier).cited) {
    if (budget?.omittedReferences?.includes(reference) ||
      (budget?.providedReferences && !budget.providedReferences.includes(reference))) continue;
    const target = resolveCitation(citePrefix + reference, evidence, earlier);
    if (target.kind !== "passage" || !target.ref || !Number.isInteger(target.page) || !target.page ||
      !target.sourceSnapshot?.libraryIdentity || !target.sourceSnapshot?.contentSha256) continue;
    const versions = contextSnapshots(evidence).filter(snapshot => snapshot.paperId === target.ref!.paperId && snapshot.attachmentKey === target.ref!.attachmentKey);
    if (new Set(versions.map(snapshot => JSON.stringify([snapshot.libraryIdentity, snapshot.contentSha256]))).size > 1) continue;
    citations.push({ reference, ref: target.ref, page: target.page, quote: target.quote, sourceSnapshot: target.sourceSnapshot });
  }
  return citations;
}
