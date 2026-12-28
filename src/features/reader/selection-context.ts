import type { Selection } from "./Reader";

/** The shell supplies only the selection that is actually included in its next scope. */
export function selectionIsInContext(
  selected: Selection | undefined,
  added: Selection | undefined,
): boolean {
  if (
    !selected || !added ||
    selected.paperId !== added.paperId ||
    !selected.attachmentKey || selected.attachmentKey !== added.attachmentKey ||
    !selected.attachmentSha256 ||
    selected.attachmentSha256 !== added.attachmentSha256 ||
    selected.sourceSnapshot?.workspaceId !== added.sourceSnapshot?.workspaceId ||
    selected.sourceSnapshot?.libraryIdentity !== added.sourceSnapshot?.libraryIdentity ||
    selected.sourceSnapshot?.contentSha256 !== added.sourceSnapshot?.contentSha256 ||
    selected.page !== added.page ||
    (selected.endPage ?? selected.page) !== (added.endPage ?? added.page) ||
    selected.quote !== added.quote
  ) return false;

  const segments = (selection: Selection) => selection.segments?.length
    ? selection.segments
    : [{ page: selection.page, quote: selection.quote, rects: selection.rects }];
  const current = segments(selected), included = segments(added);
  const coordinates = ["x", "y", "w", "h"] as const;
  return current.length === included.length && current.every((segment, index) => {
    const other = included[index];
    return segment.page === other.page && segment.quote === other.quote &&
      segment.rects.length > 0 && segment.rects.length === other.rects.length &&
      segment.rects.every((rect, rectangle) => {
        const counterpart = other.rects[rectangle];
        return rect.w > 0 && rect.h > 0 && coordinates.every(key =>
          Number.isFinite(rect[key]) && rect[key] === counterpart[key]);
      });
  });
}

export function selectionQuestionShortcut(event: {
  key: string;
  altKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  repeat?: boolean;
  isComposing?: boolean;
  keyCode?: number;
  nativeEvent?: { isComposing?: boolean; keyCode?: number };
}): boolean {
  return Boolean(event.altKey && event.key.toLowerCase() === "q" &&
    !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.repeat &&
    !event.isComposing && !event.nativeEvent?.isComposing &&
    event.keyCode !== 229 && event.nativeEvent?.keyCode !== 229);
}
