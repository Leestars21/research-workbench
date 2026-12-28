// Page-by-page text of a PDF, taken from the PDF.js text content. Kept free of React,
// Tauri and PDF.js imports so the same code runs in the reader and in Node checks.

export type PageText = { page: number; text: string };
export type TextExtraction = {
  pages: PageText[];
  pageCount: number;
  emptyPages: number;
  characters: number;
  /** True when extraction stopped at a limit before the last page. */
  truncated: boolean;
  cancelled: boolean;
};
type TextItem = { str?: unknown; hasEOL?: unknown };
type PageLike = {
  getTextContent(): Promise<{ items: TextItem[] }>;
  cleanup?: () => unknown;
};
export type TextDocumentLike = {
  numPages: number;
  getPage(pageNumber: number): Promise<PageLike>;
};

export const TEXT_EXTRACTION_LIMITS = {
  maxPages: 1500,
  maxCharacters: 12_000_000,
  maxPageCharacters: 200_000,
};

/** Joins PDF.js text items in reading order; line ends come from the items themselves. */
export function pageTextFromItems(items: TextItem[]): string {
  let text = "";
  for (const item of items) {
    // Marked-content entries have no string and carry no text.
    if (typeof item.str !== "string") continue;
    text += item.str;
    if (item.hasEOL === true) text += "\n";
  }
  return text
    // eslint-disable-next-line no-control-regex -- PDF text may contain NUL bytes that must be removed from the extracted text.
    .replace(/\u0000/g, "")
    .replace(/[ \t]+\n/g, "\n")
    .trim();
}

/**
 * Reads the text of every page, one page at a time. `isCancelled` is asked before each
 * page and after a page failed: a document that was closed meanwhile ends the extraction
 * as cancelled, not as an error. `pause` runs between pages so that reading the text never
 * holds up drawing the pages the user is looking at.
 */
export async function extractPageTexts(
  document: TextDocumentLike,
  options: {
    isCancelled?: () => boolean;
    onProgress?: (done: number, total: number) => void;
    pause?: (page: number) => Promise<void> | void;
    limits?: Partial<typeof TEXT_EXTRACTION_LIMITS>;
  } = {},
): Promise<TextExtraction> {
  const limits = { ...TEXT_EXTRACTION_LIMITS, ...options.limits };
  const pageCount = document.numPages;
  const result: TextExtraction = {
    pages: [],
    pageCount,
    emptyPages: 0,
    characters: 0,
    truncated: false,
    cancelled: false,
  };
  for (let number = 1; number <= pageCount; number++) {
    if (options.isCancelled?.()) {
      result.cancelled = true;
      return result;
    }
    if (number > limits.maxPages || result.characters >= limits.maxCharacters) {
      result.truncated = true;
      break;
    }
    let text = "";
    try {
      const page = await document.getPage(number);
      try {
        text = pageTextFromItems((await page.getTextContent()).items);
      } finally {
        page.cleanup?.();
      }
    } catch (error) {
      // Closing the document makes its pending page requests fail.
      if (options.isCancelled?.()) {
        result.cancelled = true;
        return result;
      }
      throw error;
    }
    if (text.length > limits.maxPageCharacters)
      text = text.slice(0, limits.maxPageCharacters);
    if (!text) result.emptyPages++;
    result.characters += text.length;
    result.pages.push({ page: number, text });
    options.onProgress?.(number, pageCount);
    if (number < pageCount) await options.pause?.(number);
  }
  return result;
}
