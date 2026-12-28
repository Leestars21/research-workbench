// URL and image policy of the Markdown renderer, and the state of the images of one Zotero
// note. Pure logic only: imported directly by Node tests.

/** `zotero-image:<attachment key>` or `zotero-inline:<n>`, as written by Core into note Markdown. */
const noteImageReference = /^zotero-(?:image:[A-Z0-9]{8}|inline:\d{1,4})$/;

export function isNoteImageReference(url: string) {
  return noteImageReference.test(url);
}

/**
 * What may stay in a link or image target; everything else is emptied.
 *
 * `rwb:` links are internal. http(s) links are handed to the shell on click, never followed
 * by the WebView. `data:image/` is an embedded picture and `#` an anchor on the page.
 * A note image reference is only meaningful as the source of an image; as a link target it
 * is dropped like `javascript:`, `file:` or `data:text/html`.
 */
export function transformUrl(
  url: string,
  attribute?: string,
  tagName?: string,
) {
  if (url.startsWith("rwb:")) return url;
  if (/^(https?:|data:image\/|#)/.test(url)) return url;
  if (attribute === "src" && tagName === "img" && isNoteImageReference(url))
    return url;
  return "";
}

/** Images of one Zotero note: what `library.note.images` resolved and what it could not. */
export type NoteImages = {
  /** Reference → `data:image/…` URL. */
  resolved: Record<string, string>;
  /** Reference → why the image is not shown, in user terms. */
  failed: Record<string, string>;
  /** True while the images are being read. */
  loading: boolean;
};

export type ImageDecision =
  | { kind: "show"; src: string }
  | { kind: "placeholder"; tone: "muted" | "warn"; text: string };

/**
 * Whether an image is displayed. Only embedded `data:image/` content ever reaches an `<img>`:
 * a remote address is never loaded, and a note image reference is shown once Core has read
 * the file that belongs to the note.
 */
export function imageDecision(
  src: string | undefined,
  alt: string | undefined,
  images?: NoteImages,
): ImageDecision {
  const label = (alt || "").trim();
  if (src?.startsWith("data:image/")) return { kind: "show", src };
  if (src && isNoteImageReference(src)) {
    const name = label || "Zotero 笔记图片";
    const url = images?.resolved[src];
    if (url?.startsWith("data:image/")) return { kind: "show", src: url };
    const reason = images?.failed[src];
    if (reason)
      return {
        kind: "placeholder",
        tone: "warn",
        text: `〔图片未能显示：${name}（${reason}）〕`,
      };
    if (images?.loading)
      return {
        kind: "placeholder",
        tone: "muted",
        text: `〔正在读取图片：${name}〕`,
      };
    return {
      kind: "placeholder",
      tone: "muted",
      text: images
        ? `〔图片未读取：${name}〕`
        : `〔Zotero 笔记图片：${name}；在文献详情页的 Zotero 笔记中查看〕`,
    };
  }
  return {
    kind: "placeholder",
    tone: "muted",
    text: `[外部图片：${label || "未加载"}；请先在可信来源查看]`,
  };
}

type ImageRecord = { ref?: unknown; kind?: unknown; dataUrl?: unknown };

function records(value: unknown): ImageRecord[] {
  return Array.isArray(value)
    ? value.filter((item) => item && typeof item === "object")
    : [];
}

/**
 * What is known from the note record itself (`zoteroNotes[].images`). Pictures embedded in
 * the note text are complete; pictures stored as Zotero attachments of the note still have
 * to be read with `library.note.images`.
 */
export function initialNoteImages(noteImages: unknown): {
  state: NoteImages;
  /** References that need `library.note.images`. */
  pending: string[];
  /** Remote pictures the note points to; they are never loaded. */
  remote: number;
} {
  const state: NoteImages = { resolved: {}, failed: {}, loading: false };
  const pending: string[] = [];
  let remote = 0;
  for (const image of records(noteImages)) {
    const reference = typeof image.ref === "string" ? image.ref : "";
    if (image.kind === "remote-not-loaded") remote += 1;
    if (!isNoteImageReference(reference)) continue;
    if (image.kind === "inline") {
      if (
        typeof image.dataUrl === "string" &&
        image.dataUrl.startsWith("data:image/")
      )
        state.resolved[reference] = image.dataUrl;
      else state.failed[reference] = "内嵌图片数据无效";
    } else if (image.kind === "attachment" && !pending.includes(reference))
      pending.push(reference);
  }
  return { state, pending, remote };
}

/** Applies a `library.note.images` result. A reference it did not answer is reported, not left loading. */
export function mergeLoadedImages(
  state: NoteImages,
  pending: string[],
  result: unknown,
): NoteImages {
  const next: NoteImages = {
    resolved: { ...state.resolved },
    failed: { ...state.failed },
    loading: false,
  };
  const value = (result && typeof result === "object" ? result : {}) as {
    images?: unknown;
    failures?: unknown;
  };
  const images =
    value.images && typeof value.images === "object"
      ? (value.images as Record<string, unknown>)
      : {};
  for (const [reference, url] of Object.entries(images)) {
    if (!isNoteImageReference(reference)) continue;
    if (typeof url === "string" && url.startsWith("data:image/")) {
      next.resolved[reference] = url;
      delete next.failed[reference];
    }
  }
  for (const failure of records(value.failures) as {
    ref?: unknown;
    error?: unknown;
  }[]) {
    const reference = typeof failure.ref === "string" ? failure.ref : "";
    if (!isNoteImageReference(reference) || next.resolved[reference]) continue;
    next.failed[reference] =
      typeof failure.error === "string" && failure.error
        ? failure.error
        : "读取失败";
  }
  for (const reference of pending)
    if (!next.resolved[reference] && !next.failed[reference])
      next.failed[reference] = "Zotero 没有返回这张图片";
  return next;
}

/** The request itself failed (for example Zotero is not running): every pending image says why. */
export function failNoteImages(
  state: NoteImages,
  pending: string[],
  reason: string,
): NoteImages {
  const failed = { ...state.failed };
  for (const reference of pending)
    if (!state.resolved[reference]) failed[reference] = reason || "读取失败";
  return { resolved: { ...state.resolved }, failed, loading: false };
}
