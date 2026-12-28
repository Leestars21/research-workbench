import { paperLink } from "../../shared/attachments.ts";

export function annotationCanRender(annotation: { attachmentKey?: unknown; attachmentSha256?: unknown; attachmentStatus?: unknown; anchorVerification?: unknown; origin?: unknown }, loaded?: { attachmentKey: string; sha256: string }) {
  if (!loaded?.sha256 || annotation.attachmentKey !== loaded.attachmentKey || annotation.attachmentSha256 !== loaded.sha256) return false;
  if (annotation.attachmentStatus === "attachment-content-changed" || annotation.anchorVerification === "legacy-unverified") return false;
  return annotation.origin !== "zotero" || ["user-reanchored", "pdf-anchor-verified"].includes(String(annotation.anchorVerification));
}

export type ReaderPosition = {
  scale: number;
  scrollTop: number;
  scrollLeft: number;
  page: number;
};

export function readerPosition(value: unknown): ReaderPosition {
  const input =
    value && typeof value === "object"
      ? (value as Partial<ReaderPosition>)
      : {};
  const number = (value: unknown, fallback: number) =>
    typeof value === "number" && Number.isFinite(value) ? value : fallback;
  return {
    scale: Math.max(0.4, Math.min(3, number(input.scale, 1.15))),
    scrollTop: Math.max(0, number(input.scrollTop, 0)),
    scrollLeft: Math.max(0, number(input.scrollLeft, 0)),
    page: Math.max(1, Math.trunc(number(input.page, 1))),
  };
}

export function flattenOutline(
  items: any[],
  depth = 0,
): { title: string; dest: any; depth: number }[] {
  return items.flatMap((item) => [
    { title: String(item.title || "未命名章节"), dest: item.dest, depth },
    ...flattenOutline(item.items || [], depth + 1),
  ]);
}

export function textMatchRanges(
  parts: string[],
  query: string,
  separator = " ",
): number[] {
  const term = query.replace(/\s+/g, " ").trim().toLocaleLowerCase();
  if (!term) return [];
  let joined = "";
  const owners: (number | undefined)[] = [];
  const append = (text: string, owner?: number) => {
    for (const character of text) {
      if (/\s/.test(character)) {
        if (!joined.endsWith(" ")) {
          joined += " ";
          owners.push(owner);
        }
        continue;
      }
      const normalized = character.toLocaleLowerCase();
      joined += normalized;
      for (let i = 0; i < normalized.length; i++) owners.push(owner);
    }
  };
  parts.forEach((part, index) => {
    if (index) append(separator);
    append(part, index);
  });
  const spans = new Set<number>();
  for (
    let found = joined.indexOf(term);
    found !== -1;
    found = joined.indexOf(term, found + Math.max(1, term.length))
  ) {
    for (let offset = found; offset < found + term.length; offset++) {
      const owner = owners[offset];
      if (owner !== undefined) spans.add(owner);
    }
  }
  return [...spans];
}

/**
 * A quoted selection with a link back to its page. The link names the attachment the
 * selection was made in, so it opens that PDF and not another one of the same paper.
 */
export function selectionNote(
  paperId: string,
  title: string,
  page: number,
  quote: string,
  attachmentKey?: string,
  version?: { contentSha256: string; libraryIdentity: string },
): string {
  const safeTitle = title.replace(/[\[\]]/g, "");
  return `${quote
    .split("\n")
    .map((line) => "> " + line)
    .join(
      "\n",
    )}\n\n[${safeTitle} · 第 ${page} 页](${paperLink(paperId, page, attachmentKey, version)})\n`;
}

/** "第 3 页", or "第 3–4 页" for a selection that runs over a page break. */
export function selectionPageLabel(page: number, endPage?: number): string {
  return endPage && endPage !== page
    ? `第 ${page}–${endPage} 页`
    : `第 ${page} 页`;
}

type SelectionIdentity = {
  paperId: string;
  attachmentKey?: string;
  page: number;
  endPage?: number;
  quote: string;
};
/** True when two selections are the same passage of the same attachment. */
export function sameSelection(
  first: SelectionIdentity | undefined,
  second: SelectionIdentity | undefined,
): boolean {
  return Boolean(
    first &&
    second &&
    first.paperId === second.paperId &&
    (first.attachmentKey || "") === (second.attachmentKey || "") &&
    first.page === second.page &&
    (first.endPage ?? first.page) === (second.endPage ?? second.page) &&
    first.quote === second.quote,
  );
}

/** What the translation window is doing: waiting for the user, asking, showing, or failed. */
export type TranslationWindowPhase = "idle" | "loading" | "done" | "failed";
/**
 * What asking for the translation of `wanted` does to the window that is shown. While the
 * window is fetching or showing the translation of the same passage it is kept: a second
 * window would send a second request for the same text, and the first, already on the
 * wire, is still charged. A window that waits for the user or has failed is replaced when
 * a translation is asked for (`start`); "重新翻译" inside the window is the way to ask a
 * service again on purpose.
 */
export function translationOpening(
  shown: { selection: SelectionIdentity; phase: TranslationWindowPhase } | undefined,
  wanted: SelectionIdentity,
  start: boolean,
): "keep" | "open" {
  if (!shown || !sameSelection(shown.selection, wanted)) return "open";
  if (shown.phase === "loading" || shown.phase === "done") return "keep";
  return start ? "open" : "keep";
}
/**
 * What a press of the translation shortcut does. A key that is held down repeats; only the
 * first press asks for a translation.
 */
export function shortcutPress(
  event: { repeat?: boolean },
  hasSelection: boolean,
): "ignore" | "translate" | "no-selection" {
  if (event.repeat) return "ignore";
  return hasSelection ? "translate" : "no-selection";
}

type DelayTimers = {
  set: (run: () => void, delay: number) => unknown;
  clear: (handle: unknown) => void;
};
/**
 * Opens something for a selection once it has stopped changing: a selection extended with
 * Shift and the arrow keys arrives key by key. When the delay ends, `open` runs only if the
 * reader still holds that selection (`current`). One that was dismissed in the meantime,
 * with Esc, "收起", a page jump or a zoom, opens nothing and sends nothing.
 */
export function createDelayedOpen(
  delay: number,
  current: () => SelectionIdentity | undefined,
  timers: DelayTimers = {
    set: (run, wait) => setTimeout(run, wait),
    clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
  },
) {
  let pending: unknown;
  function cancel() {
    if (pending !== undefined) timers.clear(pending);
    pending = undefined;
  }
  return {
    /** Replaces a selection that was waiting. */
    schedule(selection: SelectionIdentity, open: () => void) {
      cancel();
      pending = timers.set(() => {
        pending = undefined;
        if (sameSelection(current(), selection)) open();
      }, delay);
    },
    cancel,
  };
}

/**
 * The reason Core gave when it would not choose between several PDFs of a paper
 * (`附件选择：…`), without the prefix. `undefined` for every other error.
 */
export function attachmentChoiceIssue(message: string): string | undefined {
  const match = message.match(
    /^(?:PDF 读取失败 · )?附件选择[：:]\s*([\s\S]*)$/,
  );
  if (!match) return;
  return match[1].trim() || "需要先选择要阅读的附件。";
}

/** Shown when the file behind an attachment is not the one that was read last time. */
export function versionChangeNotice(versionChange: unknown): string {
  if (!versionChange || typeof versionChange !== "object") return "";
  const previous = (versionChange as { previousReadAt?: unknown })
    .previousReadAt;
  const date = typeof previous === "string" ? new Date(previous) : undefined;
  const when =
    date && !Number.isNaN(date.getTime())
      ? `（上次阅读：${date.toLocaleString("zh-CN", { hour12: false })}）`
      : "";
  return `文件自上次阅读后已变化，阅读位置和旧批注可能不再对应${when}。请核对后再引用页码或批注。`;
}

export type AnnotationRecord = Record<string, any>;
export type AnnotationListing = {
  /** Annotations of the attachment that is open. */
  items: AnnotationRecord[];
  /** Annotations saved before attachments were tracked; the user decides where they belong. */
  unassigned: AnnotationRecord[];
  /** How many of `items` were drawn on an earlier version of the file. */
  outdated: number;
};
/** Reads `reader.annotation.list`, with or without an attachment key in the request. */
export function annotationListing(result: unknown): AnnotationListing {
  const list = (value: unknown): AnnotationRecord[] =>
    Array.isArray(value)
      ? value.filter((item) => item && typeof item === "object")
      : [];
  const record = (result && typeof result === "object" ? result : {}) as {
    items?: unknown;
    unassigned?: unknown;
  };
  const items = list(Array.isArray(result) ? result : record.items);
  return {
    items,
    unassigned: list(record.unassigned),
    outdated: items.filter(
      (item) => item.attachmentStatus === "attachment-content-changed",
    ).length,
  };
}
/** "3 条旧批注（第 2、5 页）" for the notice about annotations without an attachment. */
export function unassignedSummary(unassigned: AnnotationRecord[]): string {
  const pages = [
    ...new Set(
      unassigned
        .map((item) => Number(item.page))
        .filter((page) => Number.isInteger(page) && page >= 1),
    ),
  ].sort((a, b) => a - b);
  const shown = pages.slice(0, 6).join("、");
  const where = pages.length
    ? `（第 ${shown} 页${pages.length > 6 ? "等" : ""}）`
    : "";
  return `${unassigned.length} 条旧批注${where}`;
}
