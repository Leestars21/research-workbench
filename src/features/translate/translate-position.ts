// Where the translation window goes: next to the selection without covering it, inside the
// reader frame, at any zoom. Pure geometry so it can be checked without a browser.

export type Box = { left: number; top: number; width: number; height: number };
export type Size = { width: number; height: number };
export type Point = { left: number; top: number };
/** A rectangle as a fraction of its page, as the reader stores selection rectangles. */
export type FractionRect = { x: number; y: number; w: number; h: number };
export type Placement =
  "below" | "above" | "right" | "left" | "corner" | "unanchored";

export const POPUP_MARGIN = 8;
export const POPUP_GAP = 8;
export const POPUP_PREFERRED = { width: 380, minWidth: 220, maxHeight: 420 };

const right = (box: Box) => box.left + box.width;
const bottom = (box: Box) => box.top + box.height;

/**
 * Selection rectangles in frame coordinates. `pageBox` gives where a page is on screen
 * right now, so the result follows scrolling and zoom; a page that is not on screen
 * (single-page mode, not laid out yet) contributes nothing.
 */
export function anchorBoxes(
  segments: { page: number; rects: FractionRect[] }[],
  pageBox: (page: number) => Box | undefined,
  frame: Point,
): Box[] {
  const boxes: Box[] = [];
  for (const segment of segments) {
    const page = pageBox(segment.page);
    if (!page || !(page.width > 0) || !(page.height > 0)) continue;
    for (const rect of segment.rects) {
      if (![rect.x, rect.y, rect.w, rect.h].every(Number.isFinite)) continue;
      if (!(rect.w > 0) || !(rect.h > 0)) continue;
      boxes.push({
        left: page.left + rect.x * page.width - frame.left,
        top: page.top + rect.y * page.height - frame.top,
        width: rect.w * page.width,
        height: rect.h * page.height,
      });
    }
  }
  return boxes;
}

/** The parts of the boxes that are inside the frame. */
export function visibleBoxes(boxes: Box[], frame: Size): Box[] {
  const visible: Box[] = [];
  for (const box of boxes) {
    const left = Math.max(0, box.left),
      top = Math.max(0, box.top);
    const width = Math.min(frame.width, right(box)) - left,
      height = Math.min(frame.height, bottom(box)) - top;
    if (width > 0.5 && height > 0.5) visible.push({ left, top, width, height });
  }
  return visible;
}

function overlapArea(a: Box, b: Box) {
  const width = Math.min(right(a), right(b)) - Math.max(a.left, b.left);
  const height = Math.min(bottom(a), bottom(b)) - Math.max(a.top, b.top);
  return width > 0 && height > 0 ? width * height : 0;
}

/**
 * The size the window may take in a frame: the preferred width when there is room, the
 * frame width less the margins in a narrow pane, and never taller than the free height.
 */
export function fitPopup(
  frame: Size,
  reservedBottom = 0,
  preferred = POPUP_PREFERRED,
  margin = POPUP_MARGIN,
): { width: number; maxHeight: number } {
  const room = Math.max(0, frame.width - 2 * margin);
  return {
    width: Math.round(Math.min(room, Math.max(preferred.minWidth, preferred.width))),
    maxHeight: Math.round(
      Math.max(
        0,
        Math.min(
          preferred.maxHeight,
          frame.height - Math.max(0, reservedBottom) - 2 * margin,
        ),
      ),
    ),
  };
}

/** Floating translations leave more original text visible in a narrow PDF pane. */
export function fitTranslationPopup(
  frame: Size,
  reservedBottom = 0,
  floating = true,
): { width: number; maxHeight: number } {
  const preferred = floating && frame.width < 650
    ? { ...POPUP_PREFERRED, maxHeight: 280 }
    : POPUP_PREFERRED;
  return fitPopup(frame, reservedBottom, preferred);
}

/** Keeps the window inside the frame; a window larger than the frame starts at the margin. */
export function clampPopup(
  point: Point,
  size: Size,
  frame: Size,
  margin = POPUP_MARGIN,
  reservedBottom = 0,
): Point {
  const maxLeft = Math.max(margin, frame.width - size.width - margin);
  const maxTop = Math.max(
    margin,
    frame.height - Math.max(0, reservedBottom) - size.height - margin,
  );
  return {
    left: Math.round(Math.min(Math.max(point.left, margin), maxLeft)),
    top: Math.round(Math.min(Math.max(point.top, margin), maxTop)),
  };
}

/** A window is not made lower than this to keep the selection free. */
export const POPUP_MIN_HEIGHT = 150;

/**
 * Chooses the position of the window. Order of preference: under the end of the selection,
 * above its start, beside it. When none of these is free, the window is made lower (its
 * text scrolls) to fit under or above the selection: `maxHeight` is then set. Only when
 * that is not possible either does it take the frame corner that covers least. `anchors`
 * are in reading order; `size` is the height the window wants; `reservedBottom` is the
 * height taken by the selection toolbar.
 */
export function placePopup(input: {
  anchors: Box[];
  frame: Size;
  size: Size;
  margin?: number;
  gap?: number;
  reservedBottom?: number;
  minHeight?: number;
}): Point & { placement: Placement; overlap: number; maxHeight?: number } {
  const margin = input.margin ?? POPUP_MARGIN,
    gap = input.gap ?? POPUP_GAP,
    reserved = Math.max(0, input.reservedBottom ?? 0);
  const { frame, size } = input;
  const clamp = (point: Point) =>
    clampPopup(point, size, frame, margin, reserved);
  const farRight = frame.width - size.width - margin,
    farBottom = frame.height - reserved - size.height - margin;
  const visible = visibleBoxes(input.anchors, frame);
  if (!visible.length)
    return {
      ...clamp({ left: farRight, top: margin }),
      placement: "unanchored",
      overlap: 0,
    };
  const first = visible[0],
    last = visible.at(-1)!;
  const bounds = {
    left: Math.min(...visible.map((box) => box.left)),
    top: Math.min(...visible.map((box) => box.top)),
    right: Math.max(...visible.map(right)),
    bottom: Math.max(...visible.map(bottom)),
  };
  const covered = (box: Box) =>
    Math.round(
      visible.reduce((sum, anchor) => sum + overlapArea(box, anchor), 0),
    );
  const candidates: [Placement, Point][] = [
    ["below", { left: last.left, top: bottom(last) + gap }],
    ["above", { left: first.left, top: first.top - gap - size.height }],
    ["right", { left: bounds.right + gap, top: bounds.top }],
    ["left", { left: bounds.left - gap - size.width, top: bounds.top }],
    ["corner", { left: farRight, top: farBottom }],
    ["corner", { left: margin, top: farBottom }],
    ["corner", { left: farRight, top: margin }],
    ["corner", { left: margin, top: margin }],
  ];
  let best: (Point & { placement: Placement; overlap: number }) | undefined;
  for (const [placement, wanted] of candidates) {
    const point = clamp(wanted);
    const overlap = covered({ ...point, ...size });
    if (!best || overlap < best.overlap)
      best = { ...point, placement, overlap };
    if (overlap === 0) return best;
  }
  // Nothing is free at the wanted height. Under or above the selection there may still
  // be room for a lower window.
  const minHeight = Math.min(size.height, input.minHeight ?? POPUP_MIN_HEIGHT);
  const lower: [Placement, number, number, number][] = [
    [
      "below",
      last.left,
      bottom(last) + gap,
      frame.height - reserved - margin - (bottom(last) + gap),
    ],
    ["above", first.left, margin, first.top - gap - margin],
  ];
  lower.sort((a, b) => b[3] - a[3]);
  for (const [placement, left, top, room] of lower) {
    const height = Math.floor(Math.min(size.height, room));
    if (height < minHeight) continue;
    const point = clampPopup(
      { left, top: placement === "above" ? first.top - gap - height : top },
      { width: size.width, height },
      frame,
      margin,
      reserved,
    );
    if (covered({ ...point, width: size.width, height }) === 0)
      return { ...point, placement, overlap: 0, maxHeight: height };
  }
  return best!;
}

/** The position after dragging from `origin` by the pointer movement. */
export function dragPopup(
  origin: Point,
  pointerStart: { x: number; y: number },
  pointer: { x: number; y: number },
  size: Size,
  frame: Size,
  reservedBottom = 0,
): Point {
  return clampPopup(
    {
      left: origin.left + pointer.x - pointerStart.x,
      top: origin.top + pointer.y - pointerStart.y,
    },
    size,
    frame,
    POPUP_MARGIN,
    reservedBottom,
  );
}

/** Moves the window with the arrow keys; other keys leave it where it is. */
export function nudgePopup(
  point: Point,
  key: string,
  size: Size,
  frame: Size,
  step = 16,
  reservedBottom = 0,
): Point | undefined {
  const delta: Record<string, [number, number]> = {
    ArrowLeft: [-step, 0],
    ArrowRight: [step, 0],
    ArrowUp: [0, -step],
    ArrowDown: [0, step],
  };
  const move = delta[key];
  if (!move) return;
  return clampPopup(
    { left: point.left + move[0], top: point.top + move[1] },
    size,
    frame,
    POPUP_MARGIN,
    reservedBottom,
  );
}
