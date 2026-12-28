import { readerPosition } from "./reader-state.ts";
export type ReaderSettings = {
  scrollMode?: "continuous" | "single";
  zoom?: "page-width" | "page-fit" | number;
};
export type ViewerPosition = {
  version: 2;
  page: number;
  activePage?: number;
  locationKnown?: boolean;
  scale: number;
  scaleValue: string;
  left: number;
  top: number;
  scrollMode: "continuous" | "single";
};
export type SelectionSegment = {
  page: number;
  quote: string;
  rects: { x: number; y: number; w: number; h: number }[];
};

export function attributeNativeSelectionText(
  nativeText: string,
  segments: SelectionSegment[],
) {
  const compact = (text: string) => text.replace(/\s/g, "");
  if (
    compact(nativeText) !==
    segments.map((segment) => compact(segment.quote)).join("")
  )
    return { matched: false, segments };
  let cursor = 0;
  const mapped = segments.map((segment) => {
    const start = cursor,
      required = compact(segment.quote).length;
    let count = 0;
    while (cursor < nativeText.length && count < required) {
      if (!/\s/.test(nativeText[cursor])) count++;
      cursor++;
    }
    return { ...segment, quote: nativeText.slice(start, cursor).trim() };
  });
  return { matched: true, segments: mapped };
}

export function viewerStorageKey(
  namespace: string,
  paperId: string,
  attachment: string,
) {
  return `rwb.reader.v2:${encodeURIComponent(namespace)}:${encodeURIComponent(paperId)}:${encodeURIComponent(attachment)}`;
}
export function zoomValue(value: unknown) {
  if (value === "page-width" || value === "page-fit" || value === "auto")
    return value;
  const number =
    typeof value === "number" || typeof value === "string"
      ? Number(value)
      : NaN;
  return Number.isFinite(number) && number > 0
    ? String(Math.max(0.1, Math.min(5, number)))
    : "page-width";
}
export function viewerPosition(raw: unknown): ViewerPosition | undefined {
  if (!raw || typeof raw !== "object") return;
  const value = raw as Partial<ViewerPosition>;
  if (value.version !== 2 || !Number.isInteger(value.page) || value.page! < 1)
    return;
  const finite = (value: unknown, fallback: number) =>
    typeof value === "number" && Number.isFinite(value) ? value : fallback;
  const scale = Math.max(0.1, Math.min(5, finite(value.scale, 1)));
  return {
    version: 2,
    page: value.page!,
    activePage:
      Number.isInteger(value.activePage) && value.activePage! >= 1
        ? value.activePage
        : value.page,
    locationKnown: value.locationKnown !== false,
    scale,
    scaleValue: zoomValue(value.scaleValue ?? scale),
    left: finite(value.left, 0),
    top: finite(value.top, 0),
    scrollMode: value.scrollMode === "single" ? "single" : "continuous",
  };
}
export function migrateSinglePagePosition(
  raw: unknown,
): ViewerPosition | undefined {
  if (!raw || typeof raw !== "object") return;
  const input = raw as Partial<{ page: number; scale: number }>;
  if (
    !Number.isInteger(input.page) ||
    input.page! < 1 ||
    typeof input.scale !== "number" ||
    !Number.isFinite(input.scale)
  )
    return;
  const previous = readerPosition(raw);
  const scale = previous.scale / (96 / 72);
  // Old positions were one-page pixel offsets. The page/visual zoom are safe;
  // the global pixel scroll cannot be treated as a PDF coordinate in a multipage viewer.
  return {
    version: 2,
    page: previous.page,
    scale,
    scaleValue: String(scale),
    locationKnown: false,
    left: 0,
    top: 0,
    scrollMode: "continuous",
  };
}

export function loadViewerPosition(
  read: (key: string) => string | null,
  write: (key: string, value: string) => void,
  key: string,
  legacyKey: string,
  allowLegacy: boolean,
) {
  const current = read(key);
  if (current !== null)
    return { position: viewerPosition(JSON.parse(current)), migrated: false };
  const marker = key + ":legacy-imported";
  if (!allowLegacy || read(marker) === "true")
    return { position: undefined, migrated: false };
  const original = read(legacyKey),
    position = original
      ? migrateSinglePagePosition(JSON.parse(original))
      : undefined;
  if (!position) return { position: undefined, migrated: false };
  write(key, JSON.stringify(position));
  write(marker, "true");
  return { position, migrated: true };
}
export function clippedRect(
  rect: { left: number; top: number; right: number; bottom: number },
  page: { left: number; top: number; width: number; height: number },
) {
  if (
    ![
      rect.left,
      rect.top,
      rect.right,
      rect.bottom,
      page.left,
      page.top,
      page.width,
      page.height,
    ].every(Number.isFinite)
  )
    return;
  if (page.width <= 0 || page.height <= 0) return;
  const left = Math.max(rect.left, page.left),
    top = Math.max(rect.top, page.top);
  const right = Math.min(rect.right, page.left + page.width),
    bottom = Math.min(rect.bottom, page.top + page.height);
  if (right - left <= 0.1 || bottom - top <= 0.1) return;
  return {
    x: (left - page.left) / page.width,
    y: (top - page.top) / page.height,
    w: (right - left) / page.width,
    h: (bottom - top) / page.height,
  };
}
