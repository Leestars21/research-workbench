import { useEffect, useRef, useState } from "react";
import * as pdfjs from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import {
  EventBus,
  PDFViewer,
  PDFLinkService,
  PDFFindController,
  ScrollMode,
  FindState,
} from "pdfjs-dist/web/pdf_viewer.mjs";
import type { PDFViewerOptions } from "pdfjs-dist/types/web/pdf_viewer";
import "pdfjs-dist/web/pdf_viewer.css";
import "./reader.css";
import { call, errorText, paperTitle, type Row } from "../../shared/api";
import { Dialog } from "../../shared/ui";
import { paperLink } from "../../shared/attachments";
import type { WorkbenchHost, SourceSnapshot } from "../../shared/contracts";
import TranslatePopup, {
  type TranslationTarget,
} from "../translate/TranslatePopup";
import { anchorBoxes, type Box } from "../translate/translate-position";
import { translateStore, useTranslate } from "../translate/translate-service";
import {
  AUTO_TRANSLATE_MAX_CHARS,
  autoTranslateDecision,
  matchesShortcut,
} from "../translate/translate-state";
import AnnotationOwnership from "./AnnotationOwnership";
import SharedAnnotations from "./SharedAnnotations";
import ReadingMenu from "./ReadingMenu";
import { selectionIsInContext, selectionQuestionShortcut } from "./selection-context";
import {
  annotationListing,
  annotationCanRender,
  attachmentChoiceIssue,
  createDelayedOpen,
  flattenOutline,
  sameSelection,
  selectionNote,
  selectionPageLabel,
  shortcutPress,
  textMatchRanges,
  translationOpening,
  unassignedSummary,
  versionChangeNotice,
  type AnnotationRecord,
  type ReaderPosition,
  type TranslationWindowPhase,
} from "./reader-state";
import type { TextDocumentLike } from "./text-extract";
import {
  createTextIndexer,
  textIndexLabel,
  type TextIndexRequest,
} from "./text-index";
import {
  clippedRect,
  attributeNativeSelectionText,
  loadViewerPosition,
  viewerStorageKey,
  zoomValue,
  type ReaderSettings,
  type SelectionSegment,
  type ViewerPosition,
} from "./viewer-state";
export type { ReaderSettings, SelectionSegment } from "./viewer-state";
pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;
/** One for the application: it remembers which file contents were handled this session. */
const textIndexer = createTextIndexer(call);

export type Selection = {
  paperId: string;
  /**
   * The attachment the text was selected in (`local` for a PDF opened from disk). A
   * selection restored from a session saved before 0.1.4 does not have it.
   */
  attachmentKey: string;
  /** Content hash of that file when the selection was made. */
  attachmentSha256?: string;
  sourceSnapshot?: SourceSnapshot;
  title: string;
  page: number;
  quote: string;
  rects: Row[];
  endPage?: number;
  segments?: SelectionSegment[];
};
type ManagedViewer = PDFViewer;
type ReaderProps = {
  paper: Row;
  source: Row;
  page: number;
  onPage: (page: number) => void;
  /** Agent actions on a selection. Translation is not one of them: the reader does it. */
  onContext: (selection: Selection, action: string) => void;
  /** Only the selection included in the shell's next Agent scope, not merely retained. */
  selectionAdded?: Selection;
  onNote: (text: string) => void;
  noteTargetLabel?: string;
  onError: (message: string) => void;
  onSourceSnapshot?: (snapshot: SourceSnapshot) => void;
  quote?: string;
  onPosition?: (position: ReaderPosition) => void;
  settings?: ReaderSettings;
  workspaceNamespace?: string;
  migrateLegacyPosition?: boolean;
  /**
   * The shell. With it the reader can send the user to the paper's detail page to choose an
   * attachment and to the settings of translation and API services; without it the same
   * places are named in text.
   */
  host?: WorkbenchHost;
};
type LoadedAttachment = {
  paperId: string;
  attachmentKey: string;
  sha256: string;
  sourceSnapshot?: SourceSnapshot;
};
type ReanchorReview = {
  item: Row;
  selection: Selection;
  owner: LoadedAttachment;
  generation: number;
};
type IndexChip = {
  label: string;
  detail: string;
  tone: "ok" | "warn" | "muted";
  retry?: boolean;
};

export default function Reader({
  paper,
  source,
  page,
  onPage,
  onContext,
  selectionAdded,
  onNote,
  noteTargetLabel,
  onError,
  onSourceSnapshot,
  quote = "",
  onPosition,
  settings = {},
  workspaceNamespace = "default",
  migrateLegacyPosition,
  host,
}: ReaderProps) {
  const [count, setCount] = useState(0),
    [currentPage, setCurrentPage] = useState(page);
  const [scale, setScale] = useState(1),
    [mode, setMode] = useState<"continuous" | "single">("continuous");
  const [outline, setOutline] = useState<ReturnType<typeof flattenOutline>>([]);
  const [query, setQuery] = useState(""),
    [findActive, setFindActive] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [matches, setMatches] = useState({ current: 0, total: 0 });
  const [loading, setLoading] = useState(true),
    [failure, setFailure] = useState(""),
    [status, setStatus] = useState("");
  const [reload, setReload] = useState(0),
    [annotationBusy, setAnnotationBusy] = useState(false);
  const [selection, setSelection] = useState<Selection>();
  const [sharingOpen, setSharingOpen] = useState(false);
  const [sharingBusy, setSharingBusy] = useState(false);
  const [sharingState, setSharingState] = useState<Row>({ items: [] });
  const [sharingSource, setSharingSource] = useState("cache");
  const [sharingMessage, setSharingMessage] = useState("");
  const [reanchorReview, setReanchorReview] = useState<ReanchorReview>();
  // Attachment identity: what was loaded, what changed, and annotations without an owner.
  const [attachmentName, setAttachmentName] = useState(""),
    [attachmentIssue, setAttachmentIssue] = useState(""),
    [versionNotice, setVersionNotice] = useState("");
  const [sourceCondition, setSourceCondition] = useState("unverified");
  const [sourceConditionMessage, setSourceConditionMessage] = useState("");
  const [unassigned, setUnassigned] = useState<AnnotationRecord[]>([]),
    [outdated, setOutdated] = useState(0),
    [ownershipOpen, setOwnershipOpen] = useState(false),
    [ownershipBusy, setOwnershipBusy] = useState(false);
  const [indexChip, setIndexChip] = useState<IndexChip>();
  // Selection translation: the selection it belongs to stays with the window.
  const [translation, setTranslation] = useState<{
    target: TranslationTarget;
    selection: Selection;
  }>();
  const [layoutKey, setLayoutKey] = useState(0);
  const translate = useTranslate();
  const container = useRef<HTMLDivElement>(null),
    surface = useRef<HTMLDivElement>(null),
    searchInput = useRef<HTMLInputElement>(null),
    frame = useRef<HTMLDivElement>(null),
    selectionBar = useRef<HTMLDivElement>(null);
  const viewer = useRef<ManagedViewer | undefined>(undefined),
    bus = useRef<EventBus | undefined>(undefined),
    links = useRef<PDFLinkService | undefined>(undefined);
  const generation = useRef(0),
    annotations = useRef<AnnotationRecord[]>([]),
    previewed = useRef<AnnotationRecord[]>([]),
    requestedPage = useRef(page);
  const loaded = useRef<LoadedAttachment | undefined>(undefined),
    retryIndex = useRef<(() => void) | undefined>(undefined);
  const translationSequence = useRef(0),
    shownTranslation = useRef(translation),
    // What the window that is shown is doing; it reports every change.
    translationPhase = useRef<TranslationWindowPhase>("idle"),
    latestSelection = useRef(selection);
  shownTranslation.current = translation;
  latestSelection.current = selection;
  // A selection made with the keyboard opens its translation once it has stopped changing,
  // and only if it is still the selection then.
  const [delayedOpen] = useState(() =>
    createDelayedOpen(450, () => latestSelection.current),
  );
  const activeFind = useRef(false),
    captureFrame = useRef<number | undefined>(undefined),
    selectionDrag = useRef<AbortController | undefined>(undefined);
  const citation = useRef({ quote, page, pending: Boolean(quote) });
  const callbacks = useRef({ onPage, onContext, onNote, onError, onPosition, onSourceSnapshot });
  callbacks.current = { onPage, onContext, onNote, onError, onPosition, onSourceSnapshot };
  requestedPage.current = page;
  const latestSettings = useRef(settings),
    previousSettings = useRef(settings);
  latestSettings.current = settings;
  const attachment = String(
    source.attachmentKey || source.key || source.path || "pdf",
  );
  const storageKey = viewerStorageKey(
    workspaceNamespace,
    String(paper.id),
    attachment,
  );
  const persistTimer = useRef<ReturnType<typeof setTimeout> | undefined>(
    undefined,
  );
  const pendingPosition = useRef<
    | {
        key: string;
        position: ViewerPosition;
        pixels: ReaderPosition;
        callback?: ReaderProps["onPosition"];
      }
    | undefined
  >(undefined);

  function flushPosition() {
    const pending = pendingPosition.current;
    if (!pending) return;
    pendingPosition.current = undefined;
    try {
      localStorage.setItem(pending.key, JSON.stringify(pending.position));
    } catch {
      setStatus("阅读位置未写入本机存储；请检查可用空间");
    }
    pending.callback?.(pending.pixels);
  }

  function paintAnnotations(pageNumber: number) {
    const pageView = viewer.current?.getPageView(pageNumber - 1);
    const element = pageView?.div as HTMLDivElement | undefined;
    if (!element) return;
    element.querySelector(".rwb-annotation-layer")?.remove();
    const layer = document.createElement("div");
    layer.className = "rwb-annotation-layer";
    const drawn: [AnnotationRecord, "saved" | "outdated" | "preview"][] = [
      ...annotations.current.filter(item => annotationCanRender(item, loaded.current)).map(
        (item): [AnnotationRecord, "saved" | "outdated"] => [
          item,
          item.attachmentStatus === "attachment-content-changed"
            ? "outdated"
            : "saved",
        ],
      ),
      // Annotations without a recorded attachment are only outlined while the user
      // decides where they belong.
      ...previewed.current.map((item): [AnnotationRecord, "preview"] => [
        item,
        "preview",
      ]),
    ];
    for (const [item, kind] of drawn) {
      if (Number(item.page) !== pageNumber) continue;
      for (const rectangle of item.rects || []) {
        if (
          ![rectangle.x, rectangle.y, rectangle.w, rectangle.h].every(
            (value) => typeof value === "number" && Number.isFinite(value),
          )
        )
          continue;
        const highlight = document.createElement("div");
        highlight.title =
          (kind === "outdated"
            ? "（保存于此附件的旧版本，位置可能不再对应）"
            : kind === "preview"
              ? "（归属未确认的旧批注）"
              : "") + (item.comment || item.text || "");
        Object.assign(highlight.style, {
          position: "absolute",
          left: rectangle.x * 100 + "%",
          top: rectangle.y * 100 + "%",
          width: rectangle.w * 100 + "%",
          height: rectangle.h * 100 + "%",
          background:
            kind === "saved"
              ? "#dcb74c55"
              : kind === "outdated"
                ? "#dcb74c26"
                : "#67adcd33",
          outline:
            kind === "saved"
              ? ""
              : "1px dashed " + (kind === "outdated" ? "#99791f" : "#216985"),
        });
        layer.append(highlight);
      }
    }
    element.append(layer);
  }
  function repaintAnnotations() {
    for (const pageView of viewer.current?.getCachedPageViews() || [])
      paintAnnotations(pageView.id);
  }
  /** Takes the answer of `reader.annotation.list` for the attachment that is open. */
  function applyAnnotations(result: unknown) {
    const listing = annotationListing(result);
    annotations.current = listing.items;
    setUnassigned(listing.unassigned);
    setOutdated(listing.outdated);
    if (!listing.unassigned.length) {
      previewed.current = [];
      setOwnershipOpen(false);
    } else if (previewed.current.length) previewed.current = listing.unassigned;
    repaintAnnotations();
  }
  function annotationQuery() {
    return {
      paperId: String(paper.id),
      attachmentKey: loaded.current?.attachmentKey || "",
    };
  }
  async function refreshSharedAnnotations(operation: "read" | "run" | "pause" | "resume" = "read") {
    const owner = loaded.current;
    if (!owner?.attachmentKey || owner.attachmentKey === "local" || sharingBusy) return;
    const current = generation.current;
    setSharingOpen(true);
    setSharingBusy(true);
    try {
      const args = { paperId: owner.paperId, attachmentKey: owner.attachmentKey };
      const result = await call(operation === "read" ? "annotations.sync.import" : `annotations.sync.${operation}`, args);
      if (current !== generation.current || loaded.current !== owner) return;
      const [state, stored] = await Promise.all([call("annotations.sync.status", args), call("reader.annotation.list", args)]);
      if (current !== generation.current || loaded.current !== owner) return;
      setSharingState(state);
      applyAnnotations(stored);
      if (operation === "read") {
        setSharingSource(result.source || "cache");
        const observation = result.sourceCheck?.currentHashVerified === true ? "本次附件内容已核验；导入批注的原创建位置仍需核对。" : "本次附件版本待核验；导入批注仅显示文字。";
        setSharingMessage([result.warning, observation, "本地记录已保存，Zotero 持续写入尚未启用。"].filter(Boolean).join(" "));
      } else setSharingMessage(operation === "pause" ? "共享计划已暂停，批注保留在本地。" : operation === "resume" ? "共享计划已恢复，Zotero 持续写入尚未启用。" : "共享计划已保存在本地，尚未向 Zotero 写入。");
    } catch (error) {
      if (current !== generation.current) return;
      setSharingMessage("批注共享 · " + errorText(error));
      callbacks.current.onError("批注共享 · " + errorText(error));
    } finally {
      if (current === generation.current) setSharingBusy(false);
    }
  }
  function canReanchor(item: Row, selected = selection) {
    const owner = loaded.current;
    return Boolean(selected?.sourceSnapshot && owner && selected.attachmentSha256 === owner.sha256 &&
      selected.paperId === owner.paperId && selected.attachmentKey === owner.attachmentKey &&
      (!selected.segments || selected.segments.length === 1) && selected.rects.length &&
      Number.isSafeInteger(selected.page) && selected.page >= 1 && selected.page <= count &&
      Number.isSafeInteger(item.revision) && sourceCondition === "current");
  }
  function reviewSharedAnnotation(item: Row) {
    if (!selection || sharingBusy || !canReanchor(item)) return;
    setReanchorReview({ item, selection, owner: loaded.current!, generation: generation.current });
  }
  async function confirmSharedAnnotation() {
    const target = reanchorReview;
    if (!target || sharingBusy) return;
    const { item, selection: selected, owner, generation: current } = target;
    if (current !== generation.current || loaded.current !== owner || !canReanchor(item, selected)) {
      setReanchorReview(undefined);
      setSharingMessage("附件来源已经变化，请重新选文并核对批注位置。");
      return;
    }
    setSharingBusy(true);
    try {
      await call("reader.annotation.reanchor", { annotationId: item.id, expectedRevision: item.revision,
        selection: { snapshot: selected.sourceSnapshot, attachmentSha256: selected.attachmentSha256,
          page: selected.page, rects: selected.rects, text: selected.quote } });
      if (current !== generation.current || loaded.current !== owner) return;
      const args = { paperId: owner.paperId, attachmentKey: owner.attachmentKey };
      const [state, stored] = await Promise.all([call("annotations.sync.status", args), call("reader.annotation.list", args)]);
      if (current !== generation.current || loaded.current !== owner) return;
      setSharingState(state);
      applyAnnotations(stored);
      setSharingMessage("已按当前 PDF 选区核验位置并保存到本地，原锚点历史保留。尚未向 Zotero 写入。");
    } catch (error) {
      if (current === generation.current) setSharingMessage("批注定位 · " + errorText(error));
    } finally {
      if (current === generation.current) setSharingBusy(false);
      setReanchorReview(value => value === target ? undefined : value);
    }
  }

  function highlightCitation(pageNumber: number) {
    const target = citation.current;
    const pageView = viewer.current?.getPageView(pageNumber - 1);
    const element = pageView?.div as HTMLDivElement | undefined;
    if (!element) return;
    element
      .querySelectorAll("[data-rwb-citation]")
      .forEach((span) => span.removeAttribute("data-rwb-citation"));
    if (!target.quote || target.page !== pageNumber) return;
    // PDF.js keeps the original text-item mapping even when Find inserts nested
    // highlight spans. DOM-wide span collection would duplicate that text.
    const mapping = pageView?.textLayer?.highlighter;
    const spans: Node[] | null | undefined = mapping?.textDivs;
    const texts: string[] | null | undefined = mapping?.textContentItemsStr;
    if (!spans?.length || !texts || spans.length !== texts.length) return;
    const found = textMatchRanges(
      texts.map((text, index) => {
        const node = spans[index];
        const lineBreak =
          node instanceof HTMLElement &&
          node.nextElementSibling?.tagName === "BR";
        return pdfjs.normalizeUnicode(text) + (lineBreak ? "\n" : "");
      }),
      pdfjs.normalizeUnicode(target.quote),
      "",
    );
    const matched = found
      .map((index) => spans[index])
      .filter(
        (node): node is HTMLElement =>
          node instanceof HTMLElement && node.isConnected,
      );
    matched.forEach((span) => (span.dataset.rwbCitation = "true"));
    if (!target.pending) return;
    target.pending = false;
    setStatus(
      matched.length
        ? "已定位并高亮来源原文，请核对上下文"
        : "已定位来源页；文本层未匹配引用，请核对原文",
    );
    if (matched.length)
      matched[0].scrollIntoView({ block: "center", inline: "nearest" });
  }

  useEffect(() => {
    flushPosition();
    const previousLoaded = loaded.current;
    const current = ++generation.current,
      abort = new AbortController();
    let task: pdfjs.PDFDocumentLoadingTask | undefined,
      documentProxy: pdfjs.PDFDocumentProxy | undefined;
    const eventBus = new EventBus();
    const linkService = new PDFLinkService({
      eventBus,
      ignoreDestinationZoom: true,
    });
    const findController = new PDFFindController({
      eventBus,
      linkService,
      updateMatchesCountOnProgress: true,
    });
    const options: PDFViewerOptions & { abortSignal: AbortSignal } = {
      container: container.current!,
      viewer: surface.current!,
      eventBus,
      linkService,
      findController,
      textLayerMode: 1,
      annotationMode: pdfjs.AnnotationMode.ENABLE,
      annotationEditorMode: pdfjs.AnnotationEditorType.DISABLE,
      removePageBorders: true,
      maxCanvasPixels: 16_000_000,
      maxCanvasDim: 8192,
      enableDetailCanvas: false,
      enableAutoLinking: false,
      abortSignal: abort.signal,
    };
    const pdfViewer = new PDFViewer(options);
    linkService.setViewer(pdfViewer);
    viewer.current = pdfViewer;
    links.current = linkService;
    bus.current = eventBus;
    setLoading(true);
    setFailure("");
    setStatus("");
    setCount(0);
    setSelection(undefined);
    setOutline([]);
    setQuery("");
    setFindActive(false);
    activeFind.current = false;
    setMatches({ current: 0, total: 0 });
    setAnnotationBusy(false);
    setSharingOpen(false);
    setSharingBusy(false);
    setSharingState({ items: [] });
    setSharingSource("cache");
    setSharingMessage("");
    setReanchorReview(undefined);
    annotations.current = [];
    // Nothing of the previous document may linger: not its identity, its notices, its
    // unconfirmed annotations, its text extraction or its translation.
    previewed.current = [];
    loaded.current = undefined;
    retryIndex.current = undefined;
    setAttachmentName("");
    setAttachmentIssue("");
    setVersionNotice("");
    setSourceCondition("unverified");
    setSourceConditionMessage("");
    setUnassigned([]);
    setOutdated(0);
    setOwnershipOpen(false);
    setOwnershipBusy(false);
    setIndexChip(undefined);
    delayedOpen.cancel();
    setTranslation(undefined);
    citation.current = {
      quote,
      page: requestedPage.current,
      pending: Boolean(quote),
    };
    let saved: ViewerPosition | undefined,
      migrated = false,
      initializing = true;
    try {
      const loaded = loadViewerPosition(
        (key) => localStorage.getItem(key),
        (key, value) => localStorage.setItem(key, value),
        storageKey,
        "rwb.reader.v1:" +
          paper.id +
          ":" +
          String(source.attachmentKey || source.path || "pdf"),
        migrateLegacyPosition ?? workspaceNamespace === "default",
      );
      saved = loaded.position;
      migrated = loaded.migrated;
    } catch {
      saved = undefined;
    }
    function live() {
      return current === generation.current && !abort.signal.aborted;
    }
    const readerCommand = (event: Event) => {
      if (
        (event as CustomEvent<string>).detail !== "find" ||
        !live() ||
        !container.current?.offsetParent
      )
        return;
      showFind();
    };
    window.addEventListener("workbench-reader-command", readerCommand, {
      signal: abort.signal,
    });
    eventBus.on(
      "pagesinit",
      () => {
        if (!live()) return;
        const defaults = latestSettings.current;
        const scrollMode =
          saved?.scrollMode || defaults.scrollMode || "continuous";
        pdfViewer.scrollMode =
          scrollMode === "single" ? ScrollMode.PAGE : ScrollMode.VERTICAL;
        setMode(scrollMode);
        pdfViewer.currentScaleValue =
          saved?.scaleValue || zoomValue(defaults.zoom);
        const targetPage = Math.max(
          1,
          Math.min(
            pdfViewer.pagesCount,
            Math.trunc(requestedPage.current || 1),
          ),
        );
        if (
          saved &&
          !migrated &&
          saved.locationKnown !== false &&
          (saved.activePage || saved.page) === targetPage &&
          saved.page <= pdfViewer.pagesCount &&
          !quote
        ) {
          pdfViewer.scrollPageIntoView({
            pageNumber: saved.page,
            destArray: [null, { name: "XYZ" }, saved.left, saved.top, null],
            ignoreDestinationZoom: true,
          });
        } else linkService.goToPage(targetPage);
        setCurrentPage(targetPage);
        callbacks.current.onPage(targetPage);
        initializing = false;
      },
      { signal: abort.signal },
    );
    eventBus.on(
      "pagechanging",
      (event: { pageNumber: number }) => {
        if (!live() || initializing) return;
        setCurrentPage(event.pageNumber);
        callbacks.current.onPage(event.pageNumber);
      },
      { signal: abort.signal },
    );
    eventBus.on(
      "scalechanging",
      () => {
        if (!live()) return;
        setScale(pdfViewer.currentScale);
        // The pages have their new size on the next frame; the translation window then
        // finds its place next to the selection again.
        requestAnimationFrame(() => {
          if (live()) setLayoutKey((value) => value + 1);
        });
      },
      { signal: abort.signal },
    );
    eventBus.on(
      "scrollmodechanged",
      (event: { mode: number }) => {
        if (live())
          setMode(event.mode === ScrollMode.PAGE ? "single" : "continuous");
      },
      { signal: abort.signal },
    );
    eventBus.on(
      "pagerendered",
      (event: { pageNumber: number; error?: unknown }) => {
        if (!live()) return;
        if (event.error) {
          callbacks.current.onError("PDF 绘制 · " + errorText(event.error));
          return;
        }
        setLoading(false);
        paintAnnotations(event.pageNumber);
      },
      { signal: abort.signal },
    );
    eventBus.on(
      "textlayerrendered",
      (event: { pageNumber: number; error?: unknown }) => {
        if (!live()) return;
        if (event.error)
          callbacks.current.onError("PDF 文本层 · " + errorText(event.error));
        else highlightCitation(event.pageNumber);
      },
      { signal: abort.signal },
    );
    eventBus.on(
      "updateviewarea",
      (event: {
        location: { pageNumber: number; left: number; top: number };
      }) => {
        if (!live() || initializing) return;
        const location = event.location;
        pendingPosition.current = {
          key: storageKey,
          position: {
            version: 2,
            locationKnown: true,
            page: location.pageNumber,
            activePage: pdfViewer.currentPageNumber,
            scale: pdfViewer.currentScale,
            scaleValue: pdfViewer.currentScaleValue,
            left: location.left,
            top: location.top,
            scrollMode:
              pdfViewer.scrollMode === ScrollMode.PAGE
                ? "single"
                : "continuous",
          },
          pixels: {
            page: pdfViewer.currentPageNumber,
            scale: pdfViewer.currentScale,
            scrollTop: container.current?.scrollTop || 0,
            scrollLeft: container.current?.scrollLeft || 0,
          },
          callback: callbacks.current.onPosition,
        };
        clearTimeout(persistTimer.current);
        persistTimer.current = setTimeout(flushPosition, 150);
      },
      { signal: abort.signal },
    );
    eventBus.on(
      "updatefindmatchescount",
      (event: { matchesCount: { current: number; total: number } }) => {
        if (live() && activeFind.current) setMatches(event.matchesCount);
      },
      { signal: abort.signal },
    );
    eventBus.on(
      "updatefindcontrolstate",
      (event: {
        state: number;
        matchesCount: { current: number; total: number };
      }) => {
        if (!live() || !activeFind.current) return;
        setMatches(event.matchesCount);
        setStatus(
          event.state === FindState.PENDING
            ? "正在检索 PDF 原文…"
            : event.state === FindState.NOT_FOUND
              ? "未找到匹配文本；扫描页可能没有文本层"
              : event.state === FindState.WRAPPED
                ? "已查找至文档边界并继续"
                : "已找到原文匹配",
        );
      },
      { signal: abort.signal },
    );
    /** Background: page count and text layer for Core. Never interrupts reading. */
    let indexNotice = "";
    const indexText = async (
      opened: pdfjs.PDFDocumentProxy,
      attachment: LoadedAttachment,
      known?: Row,
    ) => {
      let shown = 0;
      const request: TextIndexRequest = {
        namespace: workspaceNamespace,
        ...attachment,
        document: opened as unknown as TextDocumentLike,
        known,
        isCancelled: () => !live(),
        // A short break after every page keeps the worker free for the pages on screen.
        pause: () => new Promise<void>((resolve) => setTimeout(resolve, 12)),
        onProgress: (progress) => {
          if (!live() || progress.stage === "checking") return;
          const now = Date.now();
          if (
            progress.stage === "extracting" &&
            progress.done < progress.total &&
            now - shown < 250
          )
            return;
          shown = now;
          setIndexChip({
            label:
              progress.stage === "saving"
                ? "建立文本索引…"
                : `提取文本 ${progress.done}/${progress.total}`,
            detail:
              "正在后台提取文本层，用于全文检索与 Agent 上下文；不影响阅读。",
            tone: "muted",
          });
        },
      };
      retryIndex.current = () => {
        if (!live()) return;
        const previousNotice = indexNotice;
        indexNotice = "";
        setStatus(value => value === previousNotice ? "" : value);
        textIndexer.forget(request);
        setIndexChip(undefined);
        void indexText(opened, attachment);
      };
      const unrecorded = await textIndexer.observe(request);
      if (!live()) return;
      if (unrecorded) setStatus("页数未能记录：" + unrecorded);
      const outcome = await textIndexer.ensure(request);
      if (!live() || outcome.status === "cancelled") return;
      const label = textIndexLabel(outcome);
      setIndexChip({ ...label, retry: outcome.status === "failed" });
      // A failure and a scan without text are said once in words; reading goes on.
      if (outcome.status === "failed" || outcome.status === "no-text-layer") {
        indexNotice = label.detail;
        setStatus(label.detail);
      }
    };
    (async () => {
      const request: Row = { paperId: paper.id, ...source };
      // Reopened tabs can carry a snapshot path. Core resolves managed PDFs by key only.
      if (typeof request.attachmentKey === "string" && request.attachmentKey.startsWith("rwb-local-")) {
        delete request.path;
      }
      const result = await call("reader.load", request);
      if (!live()) return;
      // Core says which attachment it opened and what its content is: annotations,
      // selections and the text index are recorded for exactly that file.
      const attachment: LoadedAttachment = {
        paperId: String(result.paperId || paper.id),
        attachmentKey: String(
          result.attachmentKey || source.attachmentKey || "local",
        ),
        sha256: String(result.sha256 || ""),
        sourceSnapshot: result.sourceSnapshot,
      };
      loaded.current = attachment;
      setSourceCondition(result.sourceSnapshot?.contentStatus || "current");
      if (result.sourceSnapshot) callbacks.current.onSourceSnapshot?.(result.sourceSnapshot);
      setAttachmentName(
        String(
          result.attachment?.title ||
            result.attachment?.filename ||
            String(result.path || "")
              .split(/[\\/]/)
              .at(-1) ||
            "",
        ),
      );
      setVersionNotice(versionChangeNotice(result.versionChange || (previousLoaded?.paperId === attachment.paperId && previousLoaded.attachmentKey === attachment.attachmentKey && previousLoaded.sha256 !== attachment.sha256 ? { message: "此附件内容已变化；旧选文、批注与证据保留在原版本，请核对当前原文。" } : undefined)));
      const bytes = Uint8Array.from(atob(result.base64), (character) =>
        character.charCodeAt(0),
      );
      task = pdfjs.getDocument({ data: bytes, disableAutoFetch: true });
      documentProxy = await task.promise;
      if (!live()) {
        await task.destroy();
        return;
      }
      setCount(documentProxy.numPages);
      linkService.setDocument(documentProxy);
      pdfViewer.setDocument(documentProxy);
      void pdfViewer.firstPagePromise?.catch((error: unknown) => {
        if (live()) {
          setLoading(false);
          setFailure(errorText(error));
          callbacks.current.onError("PDF 初始化 · " + errorText(error));
        }
      });
      const opened = documentProxy;
      void (async () => {
        // The first pages are drawn before any text is read in the background.
        await pdfViewer.firstPagePromise?.catch(() => {});
        await new Promise((resolve) => setTimeout(resolve, 800));
        if (live()) await indexText(opened, attachment, result.textIndex);
      })().catch((error: unknown) => {
        if (live())
          setIndexChip({
            label: "文本索引失败",
            detail: errorText(error) + " 阅读不受影响，可在工具栏点“重试”。",
            tone: "warn",
            retry: true,
          });
      });
      const [bookmarks, stored, labels, shared] = await Promise.allSettled([
        documentProxy.getOutline(),
        call("reader.annotation.list", annotationQuery()),
        documentProxy.getPageLabels(),
        call("annotations.sync.status", annotationQuery()),
      ]);
      if (!live()) return;
      if (bookmarks.status === "fulfilled")
        setOutline(flattenOutline(bookmarks.value || []));
      else setStatus("目录暂无法读取：" + errorText(bookmarks.reason));
      if (labels.status === "fulfilled") pdfViewer.setPageLabels(labels.value);
      if (stored.status === "fulfilled") applyAnnotations(stored.value);
      else setStatus("批注暂无法读取：" + errorText(stored.reason));
      if (shared.status === "fulfilled") setSharingState(shared.value);
    })().catch((error) => {
      if (!live()) return;
      setLoading(false);
      // Core does not pick one of several PDFs by itself; that is a choice, not a fault.
      const choice = attachmentChoiceIssue(errorText(error));
      if (choice) {
        setAttachmentIssue(choice);
        return;
      }
      const message = "PDF 读取失败 · " + errorText(error);
      setFailure(message);
      callbacks.current.onError(message);
    });
    return () => {
      ++generation.current;
      clearTimeout(persistTimer.current);
      delayedOpen.cancel();
      flushPosition();
      if (captureFrame.current !== undefined)
        cancelAnimationFrame(captureFrame.current);
      activeFind.current = false;
      for (const pageView of pdfViewer.getCachedPageViews()) pageView.destroy();
      pdfViewer.setDocument(null);
      linkService.setDocument(null);
      abort.abort();
      if (viewer.current === pdfViewer) {
        viewer.current = undefined;
        links.current = undefined;
        bus.current = undefined;
      }
      void task?.destroy().catch(() => {});
    };
  }, [
    paper.id,
    source.path,
    source.key,
    source.attachmentKey,
    source.version,
    source.reloadToken,
    workspaceNamespace,
    migrateLegacyPosition,
    reload,
  ]);

  useEffect(() => {
    let checking = false;
    let stopped = false;
    const interval = 20_000;
    const check = () => {
      const current = loaded.current;
      if (stopped || !current || checking) return;
      checking = true;
      void call("sources.check", { paperId: current.paperId, attachmentKey: current.attachmentKey, expectedSha256: current.sha256, forceHash: false, refresh: false }).then(result => {
        if (stopped || loaded.current !== current) return;
        setSourceCondition(result.usable ? "current" : result.snapshot?.contentStatus === "current" ? "replaced" : result.snapshot?.contentStatus || "unavailable");
        setSourceConditionMessage(result.usable ? "" : result.message || "当前文件来源需重新核对。已加载内容和原选区保留。");
      }).catch(error => { if (!stopped && loaded.current === current) { setSourceCondition("unavailable"); setSourceConditionMessage(errorText(error)); } }).finally(() => { checking = false; });
    };
    if (typeof source.attachmentKey !== "string" || !source.attachmentKey.startsWith("rwb-local-")) {
      const timer = setInterval(check, interval);
      return () => { stopped = true; clearInterval(timer); };
    }

    // Managed checks read the whole PDF. Keep the deadline across short focus changes
    // and run at most one overdue check when the reader becomes active again.
    let due = performance.now() + interval;
    let timer: number | undefined;
    const schedule = () => {
      window.clearTimeout(timer);
      if (stopped || document.hidden || !document.hasFocus()) return;
      const now = performance.now();
      if (now >= due) {
        due = now + interval;
        check();
      }
      timer = window.setTimeout(schedule, Math.ceil(due - now));
    };
    document.addEventListener("visibilitychange", schedule);
    window.addEventListener("focus", schedule);
    window.addEventListener("blur", schedule);
    schedule();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", schedule);
      window.removeEventListener("focus", schedule);
      window.removeEventListener("blur", schedule);
    };
  }, [paper.id, source.attachmentKey, source.path, reload, workspaceNamespace]);

  useEffect(() => {
    const pdfViewer = viewer.current;
    if (
      !pdfViewer?.pdfDocument ||
      !pdfViewer.pagesCount ||
      !Number.isInteger(page)
    )
      return;
    const target = Math.max(1, Math.min(pdfViewer.pagesCount, page));
    if (pdfViewer.currentPageNumber !== target) {
      setSelection(undefined);
      if (quote) citation.current = { quote, page: target, pending: true };
      links.current?.goToPage(target);
      highlightCitation(target);
    }
  }, [page, count]);

  useEffect(() => {
    citation.current = {
      quote,
      page: requestedPage.current,
      pending: Boolean(quote),
    };
    for (const pageView of viewer.current?.getCachedPageViews() || [])
      highlightCitation(pageView.id);
  }, [quote]);

  useEffect(() => {
    const changed =
      previousSettings.current.zoom !== settings.zoom ||
      previousSettings.current.scrollMode !== settings.scrollMode;
    previousSettings.current = settings;
    const pdfViewer = viewer.current;
    if (!changed || !pdfViewer?.pdfDocument) return;
    setSelection(undefined);
    if (settings.scrollMode)
      pdfViewer.scrollMode =
        settings.scrollMode === "single"
          ? ScrollMode.PAGE
          : ScrollMode.VERTICAL;
    if (settings.zoom !== undefined)
      pdfViewer.currentScaleValue = zoomValue(settings.zoom);
  }, [settings.scrollMode, settings.zoom]);

  useEffect(() => {
    // The settings may have changed since the store was filled, e.g. in another view.
    void translateStore.loadSettings();
  }, []);
  useEffect(() => {
    if (!translate.settings.enabled) closeTranslation();
  }, [translate.settings.enabled]);
  const selectionShown = Boolean(selection);
  useEffect(() => {
    // The selection toolbar takes room at the bottom that the translation window avoids.
    setLayoutKey((value) => value + 1);
  }, [selectionShown]);

  function selectionSegments(source: Selection): SelectionSegment[] {
    return source.segments?.length
      ? source.segments
      : [
          {
            page: source.page,
            quote: source.quote,
            rects: source.rects as SelectionSegment["rects"],
          },
        ];
  }
  /** Where a selection is on screen now, relative to the viewer frame. */
  function selectionAnchors(source: Selection): Box[] {
    const bounds = frame.current?.getBoundingClientRect();
    if (!bounds) return [];
    return anchorBoxes(
      selectionSegments(source),
      (pageNumber) => {
        const element = viewer.current?.getPageView(pageNumber - 1)?.div as
          HTMLElement | undefined;
        if (!element?.isConnected) return undefined;
        const box = element.getBoundingClientRect();
        return {
          left: box.left,
          top: box.top,
          width: box.width,
          height: box.height,
        };
      },
      { left: bounds.left, top: bounds.top },
    );
  }
  /**
   * Shows the translation window for a selection. It never involves the agent. A window
   * that is already fetching or showing this selection's translation is kept: opening it
   * again would send a second request for the same text.
   */
  function openTranslation(source: Selection, start = true, hint?: string) {
    delayedOpen.cancel();
    const shown = shownTranslation.current;
    if (
      translationOpening(
        shown && {
          selection: shown.selection,
          phase: translationPhase.current,
        },
        source,
        start,
      ) === "keep"
    )
      return;
    translationSequence.current += 1;
    const next = {
      selection: source,
      target: {
        id: translationSequence.current,
        quote: source.quote,
        sourceSnapshot: source.sourceSnapshot || loaded.current?.sourceSnapshot,
        pageLabel: selectionPageLabel(source.page, source.endPage),
        sourceNote: selectionSegments(source)
          .map((segment) =>
            selectionNote(
              source.paperId,
              source.title,
              segment.page,
              segment.quote,
              source.attachmentKey,
            ),
          )
          .join("\n\n"),
        start,
        hint,
      },
    };
    // Known at once, not only after the next render: a second key press may come first.
    shownTranslation.current = next;
    translationPhase.current = start ? "loading" : "idle";
    setTranslation(next);
  }
  function closeTranslation() {
    delayedOpen.cancel();
    // The keyboard goes back to the pages when it was in the window that disappears.
    const focused = document.activeElement;
    const inWindow =
      Boolean(shownTranslation.current) &&
      (focused === document.body ||
        Boolean(focused?.closest(".translate-popup")));
    shownTranslation.current = undefined;
    setTranslation(undefined);
    if (inWindow) container.current?.focus({ preventScroll: true });
  }
  function returnToTranslationSource(selected: Selection) {
    const owner = loaded.current;
    const selectedLibrary = selected.sourceSnapshot?.libraryIdentity;
    const currentLibrary = owner?.sourceSnapshot?.libraryIdentity;
    if (!owner || owner.paperId !== selected.paperId || owner.attachmentKey !== selected.attachmentKey ||
      selectedLibrary !== currentLibrary ||
      !selected.attachmentSha256 || owner.sha256 !== selected.attachmentSha256) {
      callbacks.current.onError("原选区不属于当前已加载的附件版本，未跳转到其他原文。");
      return;
    }
    const segment = selectionSegments(selected)[0];
    const pageView = viewer.current?.getPageView(segment.page - 1);
    const rectangle = segment.rects[0];
    closeTranslation();
    if (pageView?.viewport && rectangle) {
      const [left, top] = pageView.viewport.convertToPdfPoint(
        rectangle.x * pageView.viewport.width, rectangle.y * pageView.viewport.height,
      );
      viewer.current?.scrollPageIntoView({
        pageNumber: segment.page, destArray: [null, { name: "XYZ" }, left, top, null],
        ignoreDestinationZoom: true,
      });
    } else links.current?.goToPage(segment.page);
    container.current?.focus({ preventScroll: true });
  }
  /**
   * A new selection replaces the one the translation window was opened for: the window
   * closes (its request is cancelled with it) and, when translating on selection is
   * switched on, opens again for the new text.
   */
  function selectionChanged(next: Selection, trigger: "pointer" | "keyboard") {
    if (sameSelection(shownTranslation.current?.selection, next)) return;
    closeTranslation();
    const decision = autoTranslateDecision(
      translateStore.getSnapshot().settings,
      next.quote,
    );
    if (decision === "off") return;
    const open = () =>
      openTranslation(
        next,
        decision === "translate",
        decision === "too-long"
          ? `选区有 ${next.quote.length} 字，超过自动翻译的 ${AUTO_TRANSLATE_MAX_CHARS} 字上限，未自动发送。`
          : undefined,
      );
    // A selection extended with Shift and the arrow keys arrives key by key. One that is
    // dismissed before the delay ends (Esc, "收起", a page jump) opens nothing.
    if (trigger === "keyboard") delayedOpen.schedule(next, open);
    else open();
  }

  function capture(trigger: "pointer" | "keyboard") {
    const picked = document.getSelection(),
      parent = surface.current;
    if (
      !picked?.rangeCount ||
      !picked.toString().trim() ||
      !parent?.contains(picked.anchorNode) ||
      !parent.contains(picked.focusNode)
    )
      return;
    const segments: SelectionSegment[] = [];
    for (const textLayer of parent.querySelectorAll<HTMLDivElement>(
      ".page .textLayer",
    )) {
      const pageElement = textLayer.closest<HTMLDivElement>(".page");
      if (!pageElement) continue;
      const pageNumber = Number(pageElement.dataset.pageNumber);
      const box = pageElement.getBoundingClientRect(),
        texts: string[] = [],
        rectangles: SelectionSegment["rects"] = [];
      for (let index = 0; index < picked.rangeCount; index++) {
        const original = picked.getRangeAt(index);
        if (!original.intersectsNode(textLayer)) continue;
        const bounds = document.createRange();
        bounds.selectNodeContents(textLayer);
        const range = original.cloneRange();
        if (range.compareBoundaryPoints(Range.START_TO_START, bounds) < 0)
          range.setStart(bounds.startContainer, bounds.startOffset);
        if (range.compareBoundaryPoints(Range.END_TO_END, bounds) > 0)
          range.setEnd(bounds.endContainer, bounds.endOffset);
        const selectedText = pdfjs
          .normalizeUnicode(range.toString())
          .replace(/\0/g, "")
          .trim();
        if (!selectedText) continue;
        texts.push(selectedText);
        for (const rect of range.getClientRects()) {
          const clipped = clippedRect(rect, box);
          if (clipped) rectangles.push(clipped);
        }
      }
      if (texts.length && Number.isInteger(pageNumber) && pageNumber >= 1)
        segments.push({
          page: pageNumber,
          quote: texts.join("\n"),
          rects: rectangles,
        });
    }
    segments.sort((a, b) => a.page - b.page);
    if (!segments.length) return;
    const nativeText = pdfjs
      .normalizeUnicode(picked.toString())
      .replace(/\0/g, "")
      .trim();
    const attributed = attributeNativeSelectionText(nativeText, segments);
    if (!attributed.matched)
      setStatus("已按每页保留来源；跨页文字映射存在差异，请核对选文与复制结果");
    const next: Selection = {
      paperId: String(paper.id),
      attachmentKey: loaded.current?.attachmentKey || "",
      attachmentSha256: loaded.current?.sha256 || undefined,
      sourceSnapshot: loaded.current?.sourceSnapshot,
      title: paperTitle(paper),
      page: segments[0].page,
      endPage: segments.at(-1)!.page,
      quote: nativeText,
      rects: segments[0].rects,
      segments: attributed.segments.map(segment => ({ ...segment, pageLinkable: true })),
    };
    // A click that leaves the selection as it was (on the scroll bar, say) selects nothing
    // new: a window the user closed stays closed.
    const unchanged = sameSelection(latestSelection.current, next);
    setSelection(next);
    if (!unchanged) selectionChanged(next, trigger);
  }
  function scheduleCapture(trigger: "pointer" | "keyboard" = "pointer") {
    if (captureFrame.current !== undefined)
      cancelAnimationFrame(captureFrame.current);
    captureFrame.current = requestAnimationFrame(() => capture(trigger));
  }
  /**
   * A selection that starts in the pages may end anywhere: over the selection toolbar or
   * the translation window, which lie on top of the pages, or outside the reader. The
   * selection is read where the button is released, not only when that is over a page;
   * otherwise the toolbar would keep acting on the previous selection.
   */
  function watchSelectionDrag() {
    selectionDrag.current?.abort();
    const drag = new AbortController();
    selectionDrag.current = drag;
    window.addEventListener(
      "mouseup",
      (event) => {
        // Another button released during the drag does not end it.
        if (event.button !== 0) return;
        drag.abort();
        scheduleCapture("pointer");
      },
      { capture: true, signal: drag.signal },
    );
  }
  useEffect(() => () => selectionDrag.current?.abort(), []);
  function startFind(previous = false, again = false) {
    if (!query.trim() || !viewer.current?.pdfDocument) return;
    citation.current = { quote: "", page: 1, pending: false };
    for (const pageView of viewer.current.getCachedPageViews())
      highlightCitation(pageView.id);
    setSelection(undefined);
    setFindActive(true);
    activeFind.current = true;
    bus.current?.dispatch("find", {
      source: container.current,
      type: again ? "again" : "",
      query: query.trim(),
      caseSensitive: false,
      entireWord: false,
      highlightAll: true,
      findPrevious: previous,
      matchDiacritics: false,
    });
  }
  function closeFind() {
    activeFind.current = false;
    setFindActive(false);
    setSearchOpen(false);
    bus.current?.dispatch("findbarclose", { source: container.current });
    setStatus("已关闭查找；正在进行的文本提取可能先结束");
  }
  function showFind() {
    setSearchOpen(true);
    requestAnimationFrame(() => {
      searchInput.current?.focus();
      searchInput.current?.select();
    });
  }
  async function highlight() {
    if (!selection || annotationBusy) return;
    const comment = window.prompt("批注内容（可留空；取消不保存）", "");
    if (comment === null) return;
    const current = generation.current;
    // The annotation belongs to the attachment the text was selected in.
    const owner = {
      paperId: selection.paperId,
      attachmentKey:
        selection.attachmentKey || loaded.current?.attachmentKey || "",
    };
    let savedPages = 0;
    setAnnotationBusy(true);
    try {
      const segments = selectionSegments(selection);
      for (const segment of segments) {
        if (current !== generation.current) return;
        await call("reader.annotation.save", {
          ...owner,
          title: selection.title,
          page: segment.page,
          quote: segment.quote,
          text: segment.quote,
          rects: segment.rects,
          comment,
          expectedSha256: selection.attachmentSha256,
          sourceSnapshot: selection.sourceSnapshot,
          coordinateSpace: "normalized-view",
        });
        savedPages++;
      }
      if (current !== generation.current) return;
      const stored = await call("reader.annotation.list", owner);
      if (current !== generation.current) return;
      applyAnnotations(stored);
      setStatus("所选各页高亮与批注已保存");
    } catch (error) {
      if (current === generation.current) {
        callbacks.current.onError(errorText(error));
        if (savedPages) {
          setStatus(
            "已保存 " + savedPages + " 页批注；其余页保存失败，请核对后继续",
          );
          try {
            const stored = await call("reader.annotation.list", owner);
            if (current === generation.current) applyAnnotations(stored);
          } catch {
            /* The original save error remains visible. */
          }
        }
      }
    } finally {
      if (current === generation.current) setAnnotationBusy(false);
    }
  }
  /** Shows where annotations without a recorded attachment would lie on this PDF. */
  function reviewOwnership(open: boolean) {
    previewed.current = open ? unassigned : [];
    setOwnershipOpen(open);
    repaintAnnotations();
  }
  /** Attributes the chosen old annotations to the open attachment, as the user confirmed. */
  async function assignAnnotations(ids: string[]) {
    const owner = annotationQuery();
    if (!ids.length || !owner.attachmentKey || ownershipBusy) return;
    const current = generation.current;
    setOwnershipBusy(true);
    try {
      // Core reads `ids`; its interface notes name the field `annotationIds`. Both are
      // sent so that a selection of annotations can never be taken for "all of them".
      const result = await call("reader.annotation.assign", {
        ...owner,
        ids,
        annotationIds: ids,
        confirmed: true,
      });
      if (current !== generation.current) return;
      const stored = await call("reader.annotation.list", owner);
      if (current !== generation.current) return;
      applyAnnotations(stored);
      setStatus(`已将 ${result?.assigned ?? ids.length} 条旧批注归入当前附件`);
    } catch (error) {
      if (current === generation.current)
        callbacks.current.onError("批注归属 · " + errorText(error));
    } finally {
      if (current === generation.current) setOwnershipBusy(false);
    }
  }
  function addNote() {
    if (!selection) return;
    callbacks.current.onNote(
      selectionSegments(selection)
        .map((segment) =>
          selectionNote(
            selection.paperId,
            selection.title,
            segment.page,
            segment.quote,
            selection.attachmentKey,
            selection.sourceSnapshot,
          ),
        )
        .join("\n\n"),
    );
    setSelection(undefined);
  }
  function addScreenshot() {
    if (!selection) return;
    try {
      const result: string[] = [];
      for (const segment of selectionSegments(selection)) {
        const pageCanvas = viewer.current?.getPageView(segment.page - 1)
          ?.canvas as HTMLCanvasElement | undefined;
        if (!pageCanvas || !segment.rects.length)
          throw Error("来源页画布尚未绘制，请保留选文并等待后重试。");
        const x = Math.max(0, Math.min(...segment.rects.map((rect) => rect.x))),
          y = Math.max(0, Math.min(...segment.rects.map((rect) => rect.y)));
        const width = Math.min(
          1 - x,
          Math.max(...segment.rects.map((rect) => rect.x + rect.w)) - x,
        );
        const height = Math.min(
          1 - y,
          Math.max(...segment.rects.map((rect) => rect.y + rect.h)) - y,
        );
        const cropped = document.createElement("canvas");
        cropped.width = Math.max(1, Math.ceil(width * pageCanvas.width));
        cropped.height = Math.max(1, Math.ceil(height * pageCanvas.height));
        cropped
          .getContext("2d")!
          .drawImage(
            pageCanvas,
            x * pageCanvas.width,
            y * pageCanvas.height,
            width * pageCanvas.width,
            height * pageCanvas.height,
            0,
            0,
            cropped.width,
            cropped.height,
          );
        result.push(
          "![原文第 " +
            segment.page +
            " 页选区截图](" +
            cropped.toDataURL("image/png") +
            ")\n\n[" +
            selection.title.replace(/[\[\]]/g, "") +
            " · 第 " +
            segment.page +
            " 页](" +
            paperLink(
              selection.paperId,
              segment.page,
              selection.attachmentKey,
              selection.sourceSnapshot,
            ) +
            ")\n\n来源：原始 PDF 页面选区截图。",
        );
      }
      callbacks.current.onNote(result.join("\n\n"));
      setSelection(undefined);
    } catch (error) {
      callbacks.current.onError(errorText(error));
    }
  }
  async function copySelection() {
    if (!selection) return;
    try {
      if (navigator.clipboard?.writeText)
        await navigator.clipboard.writeText(selection.quote);
      else if (!document.execCommand("copy"))
        throw Error("当前窗口未提供剪贴板复制，请使用系统复制快捷键。");
      setStatus("已复制选中文本");
    } catch (error) {
      callbacks.current.onError("复制失败 · " + errorText(error));
    }
  }
  function changeMode(value: "continuous" | "single") {
    setSelection(undefined);
    if (viewer.current)
      viewer.current.scrollMode =
        value === "single" ? ScrollMode.PAGE : ScrollMode.VERTICAL;
  }
  function askSelection(action = "加入上下文") {
    if (!selection) return;
    delayedOpen.cancel();
    callbacks.current.onContext(selection, action);
  }
  const sourceCurrent = Boolean(!loading && attachmentName && loaded.current?.sha256 && sourceCondition === "current" && !sourceConditionMessage);
  const selectionJoined = selectionIsInContext(selection, selectionAdded);
  const selectionLabel = selection
    ? `${selectionPageLabel(selection.page, selection.endPage)} · 已选 ${selection.quote.length} 字${selectionJoined ? " · 已加入" : ""}`
    : "";
  const noteTarget = noteTargetLabel || "这篇文献的研究笔记";

  return (
    <div
      className="reader reader-mature"
      onKeyDown={(event) => {
        if (event.defaultPrevented) return;
        if (selectionQuestionShortcut(event) &&
          !(event.target as Element).closest("input, textarea, select, [contenteditable]:not([contenteditable='false'])")) {
          event.preventDefault();
          event.stopPropagation();
          if (selection) askSelection();
          else setStatus("请先在 PDF 中选中文本，再按 Alt+Q 提问");
          return;
        }
        if (
          (event.ctrlKey || event.metaKey) &&
          event.key.toLowerCase() === "f"
        ) {
          event.preventDefault();
          event.stopPropagation();
          showFind();
        }
        if (
          translate.settings.enabled &&
          matchesShortcut(event, translate.settings.shortcut)
        ) {
          event.preventDefault();
          event.stopPropagation();
          const press = shortcutPress(event, Boolean(selection));
          if (press === "translate" && selection) openTranslation(selection);
          else if (press === "no-selection")
            setStatus("请先在 PDF 中选中文本，再按翻译快捷键");
          return;
        }
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          // The translation window is on top: it closes first, the rest on the next press.
          if (translation) {
            closeTranslation();
            container.current?.focus({ preventScroll: true });
            return;
          }
          setSelection(undefined);
          if (searchOpen || findActive) closeFind();
          container.current?.focus({ preventScroll: true });
        }
      }}
    >
      <div className="toolbar reader-toolbar" aria-label="PDF 工具栏">
        <div className="reader-page-controls">
        <button
          aria-label="上一页"
          title="上一页"
          disabled={!count || currentPage <= 1}
          onClick={() => viewer.current?.previousPage()}
        >
          ‹
        </button>
        <input
          aria-label="PDF 页码"
          type="number"
          min={1}
          max={count || 1}
          disabled={!count}
          value={currentPage}
          onChange={(event) => {
            if (!event.target.value) return;
            const target = Math.trunc(
              Math.max(1, Math.min(count, Number(event.target.value))),
            );
            if (Number.isFinite(target)) {
              setSelection(undefined);
              links.current?.goToPage(target);
            }
          }}
        />
        <span>/ {count || "…"}</span>
        <button
          aria-label="下一页"
          title="下一页"
          disabled={!count || currentPage >= count}
          onClick={() => viewer.current?.nextPage()}
        >
          ›
        </button>
        </div>
        <div className="reader-scale-controls">
        <button
          aria-label="缩小 PDF"
          disabled={!count || scale <= 0.1}
          onClick={() => {
            setSelection(undefined);
            viewer.current?.decreaseScale();
          }}
        >
          −
        </button>
        <span className="reader-zoom">{Math.round(scale * 100)}%</span>
        <button
          aria-label="放大 PDF"
          disabled={!count || scale >= 5}
          onClick={() => {
            setSelection(undefined);
            viewer.current?.increaseScale();
          }}
        >
          ＋
        </button>
        <button
          disabled={!count}
          onClick={() => {
            setSelection(undefined);
            if (viewer.current) viewer.current.currentScaleValue = "page-width";
          }}
        >
          适合宽度
        </button>
        </div>
        <ReadingMenu label="显示" title="PDF 显示选项" className="reader-display-menu">
          <label>滚动方式
            <select aria-label="PDF 滚动模式" value={mode} disabled={!count}
              onChange={(event) => changeMode(event.target.value as "continuous" | "single")}>
              <option value="continuous">连续滚动</option>
              <option value="single">单页阅读</option>
            </select>
          </label>
          <button disabled={!count} onClick={() => {
            setSelection(undefined);
            if (viewer.current) viewer.current.currentScaleValue = "page-fit";
          }}>适合页面</button>
        </ReadingMenu>
        <button aria-expanded={searchOpen} title="查找 PDF 原文（Ctrl+F）" onClick={showFind}>
          查找原文{findActive ? ` ${matches.current}/${matches.total}` : ""}
        </button>
        {indexChip?.label ?
          (indexChip.retry ? (
            <button
              className="reader-index"
              data-tone={indexChip.tone}
              title={indexChip.detail}
              onClick={() => retryIndex.current?.()}
            >
              重试索引
            </button>
          ) : (
            <span
              className="reader-index"
              data-tone={indexChip.tone}
              title={indexChip.detail}
              // The running page count is not read out; the result is.
              role={indexChip.tone === "muted" ? undefined : "status"}
            >
              {indexChip.label}
            </span>
          )) : <span className="reader-index" data-tone="muted" title="PDF 加载后检查文本索引">文本索引</span>}
        <ReadingMenu label={sourceCurrent ? "已核验" : "PDF 来源"} title="PDF 来源与附件操作" className="reader-source-menu">
          <div className="reader-source-details">
            <strong>{attachmentName || "正在加载所选 PDF"}</strong>
            <p>附件：{loaded.current?.attachmentKey || attachment || "未知"}</p>
            <p>文献库：{loaded.current?.sourceSnapshot?.libraryIdentity || "未记录"}</p>
            <p>内容版本：<code>{loaded.current?.sha256 || "待核验"}</code></p>
            <p>{sourceCurrent ? "当前已加载 PDF 的内容身份已核验。" : sourceConditionMessage || "来源状态尚未核验，异常信息保留在阅读区。"}</p>
          </div>
          <button disabled={loading || loaded.current?.attachmentKey === "local"} aria-expanded={sharingOpen}
            onClick={() => setSharingOpen(value => !value)}>批注共享</button>
          <button disabled={loading} onClick={() => setReload(value => value + 1)}>重新打开</button>
        </ReadingMenu>
      </div>
      {searchOpen && <div className="toolbar reader-find-toolbar" aria-label="查找 PDF 原文">
        <input ref={searchInput} aria-label="搜索 PDF 原文" placeholder="查找原文 · Enter / Shift+Enter"
          value={query} onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") startFind(event.shiftKey, findActive);
          }} />
        <button disabled={!count || !query.trim()} onClick={() => startFind(false, findActive)}>查找</button>
        {findActive && <>
          <button aria-label="上一个匹配" onClick={() => startFind(true, true)}>↑</button>
          <button aria-label="下一个匹配" onClick={() => startFind(false, true)}>↓</button>
          <span>{matches.current} / {matches.total}</span>
        </>}
        <button onClick={closeFind}>关闭查找</button>
      </div>}
      {!loading && attachmentName && !sourceCurrent && <div className="reader-source-line" aria-label="当前PDF来源" role="status" data-status={sourceCondition}>
        <strong title={attachmentName}>{attachmentName}</strong>
        <span className="reader-source-status" data-status={sourceCondition} title={sourceConditionMessage || "已核验当前读取文件的内容版本"}>
          {sourceCondition === "deleted" ? "原附件已删除 · 已加载副本" : sourceCondition === "replaced" ? "原文已变化 · 请重新打开" : "来源待核验"}
        </span>
        <button onClick={() => setReload(value => value + 1)}>重新打开</button>
      </div>}
      {sharingOpen && <SharedAnnotations items={sharingState.items || []} busy={sharingBusy} source={sharingSource} message={sharingMessage}
        paused={sharingState.paused} onRead={() => void refreshSharedAnnotations()} onPlan={() => void refreshSharedAnnotations("run")}
        onPause={paused => void refreshSharedAnnotations(paused ? "pause" : "resume")} onClose={() => setSharingOpen(false)}
        canShow={item => item.pageLinkable === true && annotationCanRender(item, loaded.current) && item.page >= 1 && item.page <= count}
        canReanchor={canReanchor} onReanchor={reviewSharedAnnotation}
        onShow={item => { if (item.pageLinkable === true && annotationCanRender(item, loaded.current)) links.current?.goToPage(item.page); }} />}
      {reanchorReview && <Dialog title="确认批注位置" onClose={() => { if (!sharingBusy) setReanchorReview(undefined); }}>
        <section className="reader-anchor-review" data-annotation-id={reanchorReview.item.id}>
          <p>当前附件：{attachmentName} · 物理页 {reanchorReview.selection.page}</p>
          <strong>原批注原文</strong>
          <blockquote>{String(reanchorReview.item.text || reanchorReview.item.quote || "未保存原文")}</blockquote>
          <strong>当前 PDF 选区</strong>
          <blockquote>{reanchorReview.selection.quote}</blockquote>
          <p>确认后将位置保存到本地，保留原位置、评论和修订历史。Zotero 持续写入尚未启用。</p>
          <div className="reader-anchor-actions">
            <button disabled={sharingBusy} onClick={() => void confirmSharedAnnotation()}>{sharingBusy ? "正在保存位置…" : "确认定位到此选区"}</button>
            <button disabled={sharingBusy} onClick={() => setReanchorReview(undefined)}>取消定位</button>
          </div>
        </section>
      </Dialog>}
      {sourceConditionMessage && <p className="reader-source-warning" role="status">{sourceConditionMessage}</p>}
      {outline.length > 0 && (
        <details className="outline">
          <summary>论文目录</summary>
          {outline.map((item, index) => (
            <button
              key={index}
              disabled={!item.dest}
              style={{ paddingLeft: 10 + item.depth * 14 }}
              onClick={() => {
                setSelection(undefined);
                void links.current
                  ?.goToDestination(item.dest)
                  .catch((error: unknown) =>
                    callbacks.current.onError("章节定位 · " + errorText(error)),
                  );
              }}
            >
              {item.title}
            </button>
          ))}
        </details>
      )}
      {attachmentIssue && (
        <div className="reader-load-error" role="alert">
          <strong>无法打开所选附件</strong>
          <p>{attachmentIssue}</p>
          <p>
            可以回到这篇文献的详情页查看全部附件，选择要阅读的
            PDF，或设置首选阅读附件。
          </p>
          <div className="reader-notice-actions">
            {host && (
              <button
                className="btn-primary"
                onClick={() => host.openPaper(String(paper.id))}
              >
                打开文献详情
              </button>
            )}
            <button onClick={() => setReload((value) => value + 1)}>
              重试加载
            </button>
          </div>
        </div>
      )}
      {failure && (
        <div className="reader-load-error" role="alert">
          <strong>无法打开这篇论文</strong>
          <p>{failure}</p>
          <button onClick={() => setReload((value) => value + 1)}>
            重试加载
          </button>
        </div>
      )}
      {versionNotice && (
        <div className="reader-notice" role="status">
          <span>{versionNotice}</span>
          <button onClick={() => setVersionNotice("")}>知道了</button>
        </div>
      )}
      {outdated > 0 && (
        <div className="reader-notice" role="status">
          <span>
            有 {outdated}{" "}
            条批注保存于此附件的旧版本，记录已保留；核对位置前不会绘制到当前 PDF。
          </span>
        </div>
      )}
      {unassigned.length > 0 && !ownershipOpen && (
        <div className="reader-notice" role="status">
          <span>
            此文献有 {unassignedSummary(unassigned)}
            没有记录所属附件，尚未显示在任何一个 PDF 上。
          </span>
          <button onClick={() => reviewOwnership(true)}>查看并确认归属</button>
        </div>
      )}
      {unassigned.length > 0 && ownershipOpen && (
        <AnnotationOwnership
          items={unassigned}
          attachmentName={attachmentName}
          busy={ownershipBusy}
          onShow={(item) => {
            const target = Number(item.page);
            if (Number.isInteger(target) && target >= 1 && target <= count)
              links.current?.goToPage(target);
          }}
          onAssign={(ids) => void assignAnnotations(ids)}
          onClose={() => reviewOwnership(false)}
        />
      )}
      <div className="reader-viewer-frame" ref={frame}>
        {(loading || status) && (
          <div className="reader-live-status" role="status" aria-live="polite">
            {loading ? "正在加载 PDF 与文本层…" : status}
          </div>
        )}
        <div
          ref={container}
          className="pdf-scroll rwb-viewer-container"
          tabIndex={0}
          aria-label={paperTitle(paper) + " PDF 阅读区"}
          onMouseDown={(event) => {
            if (event.button === 0) watchSelectionDrag();
          }}
          onMouseUp={() => scheduleCapture("pointer")}
          onKeyUp={(event) => {
            if (event.shiftKey) scheduleCapture("keyboard");
          }}
          onContextMenu={(event) => {
            if (document.getSelection()?.toString()) {
              event.preventDefault();
              scheduleCapture("pointer");
            }
          }}
        >
          <div ref={surface} className="pdfViewer" />
        </div>
        {translation && translate.settings.enabled && (
          <TranslatePopup
            key={translation.target.id}
            target={translation.target}
            floating={translate.settings.popup}
            anchors={() => selectionAnchors(translation.selection)}
            frame={() => frame.current}
            reservedBottom={() =>
              selectionBar.current ? selectionBar.current.offsetHeight + 12 : 0
            }
            layoutKey={layoutKey}
            host={host}
            noteTargetLabel={noteTargetLabel}
            onNote={(markdown) => callbacks.current.onNote(markdown)}
            onPhase={(phase) => {
              translationPhase.current = phase;
            }}
            onClose={closeTranslation}
            onReturnToSource={() => returnToTranslationSource(translation.selection)}
          />
        )}
        {selection && (
          <div
            ref={selectionBar}
            className="selection-actions reader-selection-float"
            role="toolbar"
            aria-label="选中文本操作"
            title={selectionLabel}
            onMouseDown={(event) => event.preventDefault()}
          >
            <span className="reader-selection-source" data-added={selectionJoined} title={selectionLabel}>
              <span className="reader-selection-label">
              {selectionPageLabel(selection.page, selection.endPage)} · 已选{" "}
              {selection.quote.length} 字
              </span>
              {selectionJoined && <span className="reader-selection-added" role="status">· 已加入</span>}
            </span>
            <div className="reader-selection-quick">
            {translate.settings.enabled && (
              <button
                title={
                  "在阅读器内翻译，不经过 Agent" +
                  (translate.settings.shortcut
                    ? "（" + translate.settings.shortcut + "）"
                    : "")
                }
                onClick={() => openTranslation(selection)}
              >
                翻译
              </button>
            )}
            <button
              className="reader-primary-action"
              title="把选中文本加入 Agent 问答资料并聚焦提问框，不自动发送（Alt+Q）"
              aria-keyshortcuts="Alt+Q"
              aria-pressed={selectionJoined}
              onClick={() => askSelection()}
            >
              问 AI
            </button>
            <button aria-label="高亮 / 批注" title="保存高亮，可添加文字批注" disabled={annotationBusy} onClick={() => void highlight()}>
              {annotationBusy ? "保存中…" : "高亮"}
            </button>
            <button onClick={() => void copySelection()}>复制</button>
            </div>
            <div className="reader-selection-secondary">
            <ReadingMenu title="更多选文操作">
              {["解释", "总结", "提取公式"].map((action) => (
                <button key={action} onClick={() => askSelection(action)}>{action}</button>
              ))}
              <p className="reader-note-target" title={noteTarget}>目标：{noteTarget}</p>
              <button title={`将选区发送到${noteTarget}`} onClick={addNote}>加入笔记</button>
              <button title={`将选区截图发送到${noteTarget}`} onClick={addScreenshot}>选区截图入笔记</button>
            </ReadingMenu>
            <button
              aria-label="关闭选文操作"
              title="关闭选文操作"
              onClick={() => setSelection(undefined)}
            >
              ×
            </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
