/**
 * Citations in an answer: turning the marks an answer uses (`[E3]`, `[D4]`, `[S1]`) and its
 * `rwb://paper/...` links back into the attachment and page they stand for.
 *
 * A page is followed only when the workbench itself provided it as a confirmed physical
 * page, in this turn or an earlier one of the conversation. A page link the model wrote on
 * its own is shown as text: an answer cannot mint a PDF jump the evidence did not contain.
 *
 * No JSX, React or Tauri imports: tests import this file directly.
 */
import { parsePaperLink } from "../../shared/attachments.ts";
import type { AttachmentRef, ContextItem } from "../../shared/contracts.ts";
import type { Row } from "../../shared/api.ts";
import { snapshotForAttachment } from "../../shared/source-version.ts";
import type { ContextRecord } from "./agent-context.ts";
import { answerBlocks, findCitations, proseParts } from "../research/model-output.ts";
import { projectReadEvidenceRecord } from "../projects/project-read-evidence.ts";
import { projectFileTarget, projectFileLink, projectFileLinkIsKnown, type ProjectFileTarget } from "../projects/project-source.ts";

/** Scheme of the links `annotateAnswer` writes for bare citation marks. */
export const citePrefix = "rwb://cite/";
const MARK = /^[SEDP]\d{1,4}$/;

export type CitationTarget =
  /** A passage of the evidence. `ref` and `page` are set only for a confirmed page. */
  | {
      kind: "passage";
      reference: string;
      paperId: string;
      attachmentKey: string | null;
      /** The attachment to open; absent when the passage has no attachment (an abstract). */
      ref?: AttachmentRef;
      /** Confirmed physical page; absent when the page is unknown or unverified. */
      page?: number;
      quote: string;
      section: string;
      sourceSnapshot?: Row;
      /** Project code/note location recorded by the read tool, never inferred from an answer. */
      locator?: Row;
      projectFile?: ProjectFileTarget;
    }
  /** A mark the evidence of this turn does not contain. */
  | { kind: "unknown-reference"; reference: string }
  /** A page link that matches a confirmed page of the evidence. */
  | { kind: "page"; paperId: string; ref?: AttachmentRef; page: number; quote: string; reference: string; sourceSnapshot?: Row }
  /** A page link the evidence does not confirm. */
  | { kind: "unconfirmed-page"; paperId: string; page: number; reason: string }
  /** Not a citation: a note link, a web address ... */
  | { kind: "other"; href: string };

const refOf = (item: ContextItem): AttachmentRef | undefined =>
  item.attachmentKey ? { paperId: item.paperId, attachmentKey: item.attachmentKey } : undefined;
const confirmed = (item: ContextItem) =>
  Boolean(item.paperId && item.attachmentKey) && item.pageLinkable === true && typeof item.page === "number" && item.page > 0;

function sameVersion(snapshot: Row | undefined, expected: Row | undefined): boolean {
  return !expected || Boolean(snapshot?.contentSha256 === expected.contentSha256 && snapshot?.libraryIdentity === expected.libraryIdentity);
}

function passageTarget(item: ContextItem, record?: ContextRecord): CitationTarget {
  const target: CitationTarget = {
    kind: "passage",
    reference: String(item.reference),
    paperId: item.paperId,
    attachmentKey: item.attachmentKey ?? null,
    quote: String(item.quote ?? ""),
    section: String(item.section ?? ""),
  };
  const ref = refOf(item);
  if (item.locator) target.locator = structuredClone(item.locator);
  const code = projectFileTarget(item);
  if (code) target.projectFile = code;
  if (ref) target.ref = ref;
  if (confirmed(item)) target.page = item.page as number;
  const snapshot = ref && snapshotForAttachment(record, ref);
  if (snapshot?.contentSha256 && snapshot.libraryIdentity) target.sourceSnapshot = snapshot;
  return target;
}

/**
 * What a link of an answer stands for. `record` is the evidence of the turn the answer
 * belongs to; `earlier` are the records of the turns before it.
 */
export function resolveCitation(
  href: string,
  record: ContextRecord | undefined,
  earlier: ContextRecord[] = [],
): CitationTarget {
  record = projectReadEvidenceRecord(record);
  earlier = earlier.map(owner => projectReadEvidenceRecord(owner));
  if (href.startsWith(citePrefix)) {
    const reference = href.slice(citePrefix.length);
    // Marks are numbered per turn, so a mark is only looked up in its own turn.
    const item = record?.context?.items.find((entry) => entry.reference === reference);
    return item ? passageTarget(item, record) : { kind: "unknown-reference", reference };
  }
  const link = parsePaperLink(href);
  // Without any record of what was provided there is nothing to judge a link against.
  if (!link || (!record && !earlier.length)) return { kind: "other", href };
  const parameters = new URLSearchParams(href.split("?")[1]?.split("#")[0] || "");
  const versioned = parameters.has("sha") || parameters.has("lib");
  const candidates = [record, ...[...earlier].reverse()].flatMap(owner => (owner?.context?.items ?? []).map(item => ({ owner, item, snapshot: item.attachmentKey ? snapshotForAttachment(owner, { paperId: item.paperId, attachmentKey: item.attachmentKey }) : undefined })))
    .filter(({ item, snapshot }) => item.paperId === link.paperId && confirmed(item) && item.page === link.page
      && (!versioned || Boolean(parameters.get("sha") && parameters.get("lib") && snapshot?.contentSha256 === parameters.get("sha") && snapshot?.libraryIdentity === parameters.get("lib"))));
  const items = candidates.map(candidate => candidate.item);
  // "local" is the attachment of an imported PDF; its links carry no attachment.
  const named = (item: ContextItem) =>
    link.attachmentKey
      ? item.attachmentKey === link.attachmentKey
      : !item.attachmentKey || item.attachmentKey === "local";
  const exact = items.find(named);
  const attachments = new Set(items.map((item) => item.attachmentKey ?? ""));
  // A link without an attachment is accepted when only one attachment has that page.
  const match = exact ?? (!link.attachmentKey && attachments.size === 1 ? items[0] : undefined);
  if (match) {
    const target: CitationTarget = {
      kind: "page",
      paperId: link.paperId,
      page: link.page,
      quote: String(match.quote ?? ""),
      reference: String(match.reference ?? ""),
    };
    const ref = refOf(match);
    if (ref) target.ref = ref;
    const snapshot = candidates.find(candidate => candidate.item === match)?.snapshot;
    if (snapshot?.contentSha256 && snapshot.libraryIdentity) target.sourceSnapshot = snapshot;
    return target;
  }
  const reason = items.length
    ? link.attachmentKey
      ? "提供的资料中，这一页属于这篇文献的另一个附件。"
      : "这篇文献有多个附件提供了这一页，链接没有指明是哪一个。"
    : versioned ? "这个页码的附件内容版本不在已保存并核对过的资料中。" : "这个页码不在工作站提供并核对过的资料中。";
  return { kind: "unconfirmed-page", paperId: link.paperId, page: link.page, reason };
}

const LINK = /\[([^\]\n]*)\]\((rwb:\/\/paper\/[^)\s]+)\)/g;

/**
 * The answer as it is displayed. Bare citation marks of this turn become links to their
 * passage; page links the evidence does not confirm lose their target and say so. The
 * stored answer is not changed. Without a record nothing is rewritten.
 */
export function annotateAnswer(
  text: string,
  record: ContextRecord | undefined,
  earlier: ContextRecord[] = [],
): string {
  record = projectReadEvidenceRecord(record);
  earlier = earlier.map(owner => projectReadEvidenceRecord(owner));
  if (!record && !earlier.length) return text;
  const known = new Set((record?.context?.items ?? []).map((item) => String(item.reference)));
  return proseParts(text)
    .map((part) => {
      if (part.code) return part.text;
      let linked = part.text;
      for (const citation of findCitations(part.text).reverse()) {
        if (citation.href && citation.labels.length === 1) {
          const target = resolveCitation(citation.href, record, earlier);
          // An explicit confirmed page can identify a prior turn; bare labels cannot.
          if (target.kind === "page" && target.reference === citation.labels[0]) continue;
        }
        if (!citation.labels.some(mark => known.has(mark)) && !citation.href) continue;
        if (citation.href && citation.labels.length === 1 && known.has(citation.labels[0])) {
          const target = resolveCitation(citation.href, record, earlier);
          if (target.kind === "passage" && target.reference === citation.labels[0]) continue;
          if (target.kind === "page" && target.reference === citation.labels[0]) continue;
        }
        const marks = citation.labels.map(mark => known.has(mark) ? `[${mark}](${citePrefix}${mark})` : `\\[${mark}\\]`).join(" ");
        linked = linked.slice(0, citation.index) + marks + linked.slice(citation.index + citation.raw.length);
      }
      return linked.replace(LINK, (whole, label: string, href: string) => {
        const target = resolveCitation(href, record, earlier);
        return target.kind === "unconfirmed-page" ? `${label || `第 ${target.page} 页`}（页码未核对）` : whole;
      }).replace(/\[([^\]\n]*)\]\((rwb:\/\/project-file\/[^)\s]+)\)/g, (whole, label: string, href: string) =>
        projectFileLinkIsKnown(href, record?.context?.items || []) ? whole : `${label || "代码来源"}（代码来源未核验）`);
    })
    .join("");
}

export type CitationAudit = {
  /** Marks of this turn's evidence the answer uses, in order of first use. */
  cited: string[];
  /** Marks the answer uses that the evidence does not contain. */
  unknown: string[];
  /** Passages that were provided and are not cited. */
  unused: string[];
  /** Page links whose page the evidence does not confirm. */
  unconfirmedPages: number;
  /** Page links that match a confirmed page. */
  confirmedPages: number;
  /** Substantive paragraphs/list items without evidence marks, using the QA heuristic. */
  uncitedClaims: number;
  /** Only abstracts actually cited in this answer. */
  abstractLabels: string[];
};

/** How an answer used its evidence. An empty answer has nothing to audit. */
export function auditCitations(
  text: string,
  record: ContextRecord | undefined,
  earlier: ContextRecord[] = [],
): CitationAudit {
  record = projectReadEvidenceRecord(record);
  earlier = earlier.map(owner => projectReadEvidenceRecord(owner));
  const audit: CitationAudit = { cited: [], unknown: [], unused: [], unconfirmedPages: 0, confirmedPages: 0, uncitedClaims: 0, abstractLabels: [] };
  const items = record?.context?.items ?? [];
  const known = new Set(items.map((item) => String(item.reference)));
  const prose = proseParts(text)
    .filter((part) => !part.code)
    .map((part) => part.text)
    .join("\n");
  const note = (mark: string) => {
    const list = known.has(mark) ? audit.cited : audit.unknown;
    if (!list.includes(mark)) list.push(mark);
  };
  for (const citation of findCitations(text)) {
    const target = citation.href ? resolveCitation(citation.href, record, earlier) : undefined;
    citation.labels.forEach(mark => {
      if (target?.kind === "page" && target.reference === mark) {
        const own = items.find(item => item.reference === mark && item.paperId === target.paperId && item.page === target.page && item.attachmentKey === target.ref?.attachmentKey);
        const snapshot = own?.attachmentKey ? snapshotForAttachment(record, { paperId: own.paperId, attachmentKey: own.attachmentKey }) : undefined;
        if (!own || !sameVersion(snapshot, target.sourceSnapshot)) return;
      }
      note(mark);
    });
  }
  for (const match of prose.matchAll(LINK)) {
    const target = resolveCitation(match[2], record, earlier);
    if (target.kind === "page") {
      audit.confirmedPages++;
      // A link given for a passage counts as citing that passage.
      const own = items.find(
        (item) =>
          item.paperId === target.paperId &&
          item.page === target.page &&
          (item.attachmentKey ?? "") === (target.ref?.attachmentKey ?? "") &&
          sameVersion(item.attachmentKey ? snapshotForAttachment(record, { paperId: item.paperId, attachmentKey: item.attachmentKey }) : undefined, target.sourceSnapshot),
      );
      if (own && MARK.test(String(own.reference))) note(String(own.reference));
    } else if (target.kind === "unconfirmed-page") audit.unconfirmedPages++;
  }
  audit.unused = items.map((item) => String(item.reference)).filter((mark) => !audit.cited.includes(mark));
  audit.uncitedClaims = answerBlocks(text).filter(block => block.uncited && ![...block.text.matchAll(LINK)].some(match => resolveCitation(match[2], record, earlier).kind === "page")).length;
  audit.abstractLabels = items.filter(item => audit.cited.includes(String(item.reference)) && item.level === "metadata-abstract").map(item => String(item.reference));
  return audit;
}

/** One line on how the answer used its evidence; empty when there is nothing to say. */
export function auditLine(audit: CitationAudit, provided: number): string {
  if (!provided) return "";
  const parts = [`回答引用了 ${provided} 条资料中的 ${audit.cited.length} 条`];
  if (audit.unknown.length)
    parts.push(`提到的 ${audit.unknown.join("、")} 不在本次提供的资料中`);
  if (audit.unconfirmedPages)
    parts.push(`${audit.unconfirmedPages} 个页码链接没有对应的已核对来源，已显示为普通文字`);
  return parts.join("；") + "。";
}

/** The part of `WorkbenchHost` a link of an answer needs. */
export type CitationHost = {
  openAttachment(ref: AttachmentRef, target?: { page?: number; quote?: string; sourceSnapshot?: Row }): void;
  openLink(href: string): void;
  notice(message: string): void;
};

/**
 * Follows a link the user clicked in an answer. A page link opens exactly the attachment
 * and page the workbench provided, with the passage to highlight. A citation mark returns
 * the reference to bring into view in the record of that answer (pass it to
 * `AgentContextUsed` as `reveal`). A page the evidence does not confirm opens nothing and
 * says why. Any other link is handed to the shell unchanged.
 */
export function followCitation(
  href: string,
  record: ContextRecord | undefined,
  earlier: ContextRecord[],
  host: CitationHost,
): { reveal?: string } {
  const target = resolveCitation(href, record, earlier);
  switch (target.kind) {
    case "passage":
      if (target.projectFile) { host.openLink(projectFileLink(target.projectFile)); return {}; }
      if (target.ref && target.page && target.sourceSnapshot) { host.openAttachment(target.ref, { page: target.page, quote: target.quote, sourceSnapshot: target.sourceSnapshot }); return {}; }
      return { reveal: target.reference };
    case "unknown-reference":
      host.notice(`${target.reference} 不在这条回答所依据的资料中，无法定位。`);
      return {};
    case "page":
      if (target.ref) host.openAttachment(target.ref, { page: target.page, quote: target.quote, ...(target.sourceSnapshot ? { sourceSnapshot: target.sourceSnapshot } : {}) });
      // A selection that did not name its attachment: the shell resolves the open PDF.
      else host.openLink(href);
      return {};
    case "unconfirmed-page":
      host.notice(`没有打开第 ${target.page} 页：${target.reason}`);
      return {};
    default:
      host.openLink(href);
      return {};
  }
}
