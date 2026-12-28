/**
 * Reading what a model wrote. A reply may wrap JSON in prose or code fences and cites
 * evidence as `[E1]`. Nothing here trusts the content: it only finds the structure, and
 * the callers check every reference against the evidence that was actually provided.
 *
 * No React and no Tauri imports: tests import this file directly.
 */
import { isModelError } from "../../shared/contracts.ts";

/** The balanced `{…}` or `[…]` that starts at `from`, or undefined. Strings are skipped. */
function balanced(text: string, from: number): string | undefined {
  const open = text[from];
  const close = open === "{" ? "}" : "]";
  let depth = 0;
  let inString = false;
  for (let i = from; i < text.length; i += 1) {
    const c = text[i];
    if (inString) {
      if (c === "\\") i += 1;
      else if (c === '"') inString = false;
      continue;
    }
    if (c === '"') inString = true;
    else if (c === "{" || c === "[") depth += 1;
    else if (c === "}" || c === "]") {
      depth -= 1;
      if (depth === 0) return c === close ? text.slice(from, i + 1) : undefined;
    }
  }
  return undefined;
}

/**
 * The first JSON object or array in a model reply. Code fences are tried first, then the
 * whole text; a reply without parsable JSON yields an error the user can read.
 */
export function extractJson(
  text: string,
): { value: unknown } | { error: string } {
  const source = (text || "").trim();
  if (!source) return { error: "模型没有返回内容" };
  const candidates = [
    ...[...source.matchAll(/```[a-zA-Z]*\s*\n?([\s\S]*?)```/g)].map(
      (match) => match[1],
    ),
    source,
  ];
  let lastError = "没有找到 JSON 对象";
  for (const candidate of candidates) {
    let attempts = 0;
    for (let i = 0; i < candidate.length && attempts < 8; i += 1) {
      if (candidate[i] !== "{" && candidate[i] !== "[") continue;
      attempts += 1;
      const found = balanced(candidate, i);
      if (!found) continue;
      try {
        return { value: JSON.parse(found) };
      } catch (failure) {
        lastError = failure instanceof Error ? failure.message : String(failure);
      }
    }
  }
  return { error: lastError };
}

/** `E1`, `S1`: the labels Core gives the passages of a context. */
const LABEL = "[SEDP]\\d{1,4}";
/**
 * One bracketed citation: `[E1]`, `[E1, E3]`, `[E2-E4]`, `【E1】`, and the linked form an
 * agent may write, `[E1：第 3 页](rwb://…)`. Group 1 is the content of the brackets,
 * group 2 the link target when there is one.
 */
const CITATION = new RegExp(
  `[\\[【]\\s*((?:${LABEL})(?:\\s*[,，、;；]\\s*(?:${LABEL})|\\s*[-–—~]\\s*(?:${LABEL}))*)\\s*(?:[：:][^\\]】]{0,40})?[\\]】](?:\\(([^)\\s]*)\\))?`,
  "g",
);

/** The labels named inside one pair of brackets, ranges expanded (`E2-E4` → E2, E3, E4). */
export function labelsOf(inner: string): string[] {
  const out: string[] = [];
  for (const part of inner.split(/[,，、;；]/)) {
    const range = part.trim().match(/^([SEDP])(\d{1,4})\s*[-–—~]\s*([SEDP])(\d{1,4})$/);
    if (range && range[1] === range[3]) {
      const from = Number(range[2]);
      const to = Number(range[4]);
      if (to >= from && to - from <= 30) {
        for (let n = from; n <= to; n += 1) out.push(range[1] + n);
        continue;
      }
    }
    for (const label of part.match(new RegExp(LABEL, "g")) || []) out.push(label);
  }
  return out;
}

export type CitationMatch = {
  /** Position of the opening bracket in the text. */
  index: number;
  /** The whole match, including a link target when one follows. */
  raw: string;
  labels: string[];
  /** Link target the model wrote after the brackets, if any. Never trusted. */
  href?: string;
};

export function findCitations(text: string): CitationMatch[] {
  const out: CitationMatch[] = [];
  let offset = 0;
  for (const part of proseParts(text)) {
    if (!part.code) for (const match of part.text.matchAll(CITATION)) {
      out.push({ index: offset + (match.index ?? 0), raw: match[0], labels: labelsOf(match[1]), href: match[2] || undefined });
    }
    offset += part.text.length;
  }
  return out;
}

/** Code examples never become evidence citations or unreferenced research claims. */
export function proseParts(text: string): Array<{ text: string; code: boolean }> {
  const parts: Array<{ text: string; code: boolean }> = [];
  const pattern = /(```[\s\S]*?(?:```|$)|`[^`\n]*`)/g;
  let last = 0;
  for (const match of text.matchAll(pattern)) {
    if (match.index! > last) parts.push({ text: text.slice(last, match.index), code: false });
    parts.push({ text: match[0], code: true });
    last = match.index! + match[0].length;
  }
  if (last < text.length) parts.push({ text: text.slice(last), code: false });
  return parts;
}

const ABSENCE = /未找到|没有找到|未检出|未提及|未提供|没有提供|无法确定|无法判断|没有涉及|not found|no evidence|not provided/i;

/** The QA and sidebar share one paragraph/list heuristic; this is a citation check. */
export function answerBlocks(text: string): Array<{ text: string; labels: string[]; uncited: boolean }> {
  const prose = proseParts(text || "").filter(part => !part.code).map(part => part.text).join("");
  const blocks: string[] = [];
  for (const chunk of prose.split(/\n\s*\n/)) {
    const lines = chunk.split("\n").filter(line => line.trim());
    const list = lines.some(line => /^\s*(?:[-*+]|\d+[.)、])\s+/.test(line));
    const table = lines.every(line => line.trim().startsWith("|"));
    if (!list || table) { if (chunk.trim()) blocks.push(chunk.trim()); continue; }
    let current = "";
    for (const line of lines) {
      if (/^\s*(?:[-*+]|\d+[.)、])\s+/.test(line) && current) { blocks.push(current.trim()); current = ""; }
      current += (current ? "\n" : "") + line;
    }
    if (current.trim()) blocks.push(current.trim());
  }
  return blocks.map(block => {
    const labels = [...new Set(findCitations(block).flatMap(citation => citation.labels))];
    const body = block.replace(/^\s*(?:[-*+]|\d+[.)、])\s+/, "").trim();
    const substantive = !/^#{1,6}\s|^\|?\s*:?-{3,}/.test(body) && !/[：:]\s*$/.test(body) && !ABSENCE.test(body)
      && body.replace(/[\s*_`>#|.,;:!?，。；：！？、（）()[\]【】"“”'-]/g, "").length >= 16;
    return { text: block, labels, uncited: !labels.length && substantive };
  });
}

/** Every label cited in the text, once each, in order of first use. */
export function citedLabels(text: string): string[] {
  const seen = new Set<string>();
  for (const citation of findCitations(text))
    for (const label of citation.labels) seen.add(label);
  return [...seen];
}

/** User-facing text of a failed model call, and whether the same call may be retried. */
export function modelFailure(failure: unknown): {
  category: string;
  message: string;
  retryable: boolean;
} {
  if (isModelError(failure))
    return {
      category: failure.category,
      message: failure.message,
      retryable: failure.retryable,
    };
  return {
    category: "unknown",
    message:
      typeof failure === "string"
        ? failure
        : failure instanceof Error
          ? failure.message
          : "模型调用失败",
    retryable: false,
  };
}
/**
 * Failures that will repeat for every further request of a batch: going on would only
 * spend time or quota. Timeouts and service errors are per-request and may be skipped.
 */
export function stopsBatch(category: string): boolean {
  return [
    "cancelled",
    "not-ready",
    "busy",
    "needs-confirmation",
    "auth",
    "quota",
    "config",
  ].includes(category);
}
