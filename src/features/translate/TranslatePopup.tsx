import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { call, errorText } from "../../shared/api";
import type { SourceSnapshot, WorkbenchHost } from "../../shared/contracts";
import {
  CANCELLED_FEEDBACK,
  createTranslationRunner,
  windowAfter,
  type TranslationRunner,
  type WindowState,
} from "./translate-runner";
import { translateStore, useTranslate } from "./translate-service";
import {
  bilingualText,
  copyText,
  failureStepLabels,
  resultCaption,
  translationNote,
  type FailureStep,
} from "./translate-state";
import {
  clampPopup,
  dragPopup,
  fitTranslationPopup,
  nudgePopup,
  placePopup,
  POPUP_PREFERRED,
  type Box,
  type Point,
} from "./translate-position";
import "./translate.css";
import ReadingMenu from "../reader/ReadingMenu";

/** One selection handed to the translation window. */
export type TranslationTarget = {
  /** New for every translation the reader starts; the window is keyed by it. */
  id: number;
  quote: string;
  /** For example "第 3 页" or "第 3–4 页". */
  pageLabel: string;
  /** The quoted original with its page links, as the reader writes it into a note. */
  sourceNote: string;
  sourceSnapshot?: SourceSnapshot;
  /** Translate at once. False shows the original and waits for the user. */
  start: boolean;
  /** Why the translation did not start by itself. */
  hint?: string;
};

type Props = {
  target: TranslationTarget;
  /** A floating window next to the selection, or a panel docked above the toolbar. */
  floating: boolean;
  /** Where the selection is on screen now, in frame coordinates and reading order. */
  anchors: () => Box[];
  /** The element the window is positioned in. */
  frame: () => HTMLElement | null;
  /** Height at the bottom of the frame taken by the selection toolbar. */
  reservedBottom: () => number;
  /** Changes when zoom or layout changed: a window the user has not moved is placed again. */
  layoutKey: number;
  host?: WorkbenchHost;
  onNote: (markdown: string) => void;
  noteTargetLabel?: string;
  /**
   * What the window is doing, reported at once and on every change: waiting for the user
   * (`idle`), asking a service (`loading`), showing the answer (`done`) or a failure.
   */
  onPhase?: (phase: WindowState["phase"]) => void;
  onClose: () => void;
  /** Return to the same selected original in the reader, without another translation. */
  onReturnToSource?: () => void;
};

const INTERACTIVE = "button, select, input, textarea, a";

export default function TranslatePopup(props: Props) {
  const { target, host } = props;
  const [floatingOverride, setFloatingOverride] = useState<boolean>();
  const floating = floatingOverride ?? props.floating;
  const snapshot = useTranslate();
  const { settings, translators } = snapshot;
  const [state, setState] = useState<WindowState>(
    target.start ? { phase: "loading", provider: "" } : { phase: "idle" },
  );
  const [feedback, setFeedback] = useState("");
  const [sourceVisible, setSourceVisible] = useState(() => !floating);
  const [position, setPosition] = useState<Point>();
  const [fit, setFit] = useState({
    width: POPUP_PREFERRED.width,
    maxHeight: POPUP_PREFERRED.maxHeight,
  });
  const [dockBottom, setDockBottom] = useState(12);
  /** A height below the usual maximum, set when only a lower window clears the selection. */
  const [limit, setLimit] = useState<number>();
  const element = useRef<HTMLDivElement>(null);
  const runner = useRef<TranslationRunner | undefined>(undefined);
  if (!runner.current) runner.current = createTranslationRunner(call);
  const alive = useRef(true),
    moved = useRef(false),
    keepFocus = useRef(false);
  const drag = useRef<
    { origin: Point; pointer: { x: number; y: number }; id: number } | undefined
  >(undefined);
  const latest = useRef(props);
  latest.current = props;
  const latestFloating = useRef(floating);
  latestFloating.current = floating;

  const activeProvider = snapshot.sessionProvider || settings.provider;
  const providerLabel = (id: string) =>
    translators.find((option) => option.id === id)?.name || id;

  /** Remembers that the keyboard was in the window before a step replaces its controls. */
  function noteFocus() {
    keepFocus.current = Boolean(
      element.current?.contains(document.activeElement),
    );
  }
  async function translate(force = false, provider?: string) {
    const service = provider || translateStore.activeProvider();
    const current = translateStore.getSnapshot().settings;
    noteFocus();
    setFeedback("");
    setState({ phase: "loading", provider: service });
    const outcome = await runner.current!.run({
      text: target.quote,
      sourceSnapshot: target.sourceSnapshot,
      // The default service is left to Core, which then also applies the fallback.
      provider: service === current.provider ? undefined : service,
      force,
    });
    // A stale answer belongs to a request this window dropped: it changes nothing.
    const next = windowAfter(outcome);
    if (!next || !alive.current) return;
    setState(next.state);
    setFeedback(next.feedback);
  }
  function stop() {
    noteFocus();
    runner.current!.cancel();
    setState({ phase: "idle" });
    setFeedback(CANCELLED_FEEDBACK);
  }

  useEffect(() => {
    alive.current = true;
    void translateStore.loadProviders(30_000);
    if (target.start) void translate();
    // With nothing focused (a control that was used is gone), Esc still closes the window.
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (event.target !== document.body) return;
      event.preventDefault();
      latest.current.onClose();
    };
    document.addEventListener("keydown", key);
    return () => {
      // Closing the window, or a new selection replacing it, drops the request.
      alive.current = false;
      runner.current!.cancel();
      document.removeEventListener("keydown", key);
    };
  }, []);
  useLayoutEffect(() => {
    // The reader does not open a second window for a selection whose translation this one
    // is fetching or showing.
    latest.current.onPhase?.(state.phase);
    // "重试" or "取消" disappear with the step they belong to: the focus stays in the window.
    if (keepFocus.current && document.activeElement === document.body)
      element.current?.focus({ preventScroll: true });
  }, [state.phase]);

  function place(again = false) {
    const box = element.current,
      frame = latest.current.frame();
    if (!box || !frame) return;
    const frameSize = { width: frame.clientWidth, height: frame.clientHeight };
    const reserved = latest.current.reservedBottom();
    const nextFit = fitTranslationPopup(frameSize, reserved, latestFloating.current);
    setFit((old) =>
      old.width === nextFit.width && old.maxHeight === nextFit.maxHeight
        ? old
        : nextFit,
    );
    // Docked: just above the selection toolbar, or at the bottom when there is none.
    setDockBottom(reserved ? reserved + 8 : 12);
    if (!latestFloating.current) return;
    // The height the window wants, whatever limit is on it right now.
    const text = box.querySelector<HTMLElement>(".translate-popup-body");
    const wanted =
      box.offsetHeight + (text ? text.scrollHeight - text.clientHeight : 0);
    const size = {
      width: Math.min(box.offsetWidth, nextFit.width),
      height: Math.min(wanted, nextFit.maxHeight),
    };
    const same = (a: Point, b: Point) => a.left === b.left && a.top === b.top;
    if (moved.current && !again) {
      // Where the user put it, pulled back inside when the frame got smaller.
      setLimit(undefined);
      setPosition((old) => {
        if (!old) return old;
        const next = clampPopup(old, size, frameSize, undefined, reserved);
        return same(old, next) ? old : next;
      });
      return;
    }
    moved.current = false;
    const placed = placePopup({
      anchors: latest.current.anchors(),
      frame: frameSize,
      size,
      reservedBottom: reserved,
    });
    // Lower than it wants when that is what keeps the selection uncovered.
    setLimit(placed.maxHeight);
    setPosition((old) =>
      old && same(old, placed) ? old : { left: placed.left, top: placed.top },
    );
  }
  useLayoutEffect(() => {
    place();
  }, [props.layoutKey, floating, state.phase, sourceVisible]);
  useEffect(() => {
    // The window grows when the translation arrives; the frame changes with the layout.
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => place());
    if (element.current) observer.observe(element.current);
    const frame = latest.current.frame();
    if (frame) observer.observe(frame);
    return () => observer.disconnect();
  }, [floating]);

  function toggleDocking() {
    drag.current = undefined;
    moved.current = false;
    setLimit(undefined);
    // This window keeps its result and original-text choice; the next one uses settings.
    setFloatingOverride(!floating);
  }

  function startDrag(event: ReactPointerEvent<HTMLDivElement>) {
    if (!floating || event.button !== 0 || !position) return;
    if ((event.target as HTMLElement).closest(INTERACTIVE)) return;
    drag.current = {
      origin: position,
      pointer: { x: event.clientX, y: event.clientY },
      id: event.pointerId,
    };
    event.currentTarget.setPointerCapture(event.pointerId);
  }
  function moveDrag(event: ReactPointerEvent<HTMLDivElement>) {
    const current = drag.current,
      box = element.current,
      frame = latest.current.frame();
    if (!current || current.id !== event.pointerId || !box || !frame) return;
    moved.current = true;
    // Where the user puts it, the window may take its full height again.
    setLimit(undefined);
    setPosition(
      dragPopup(
        current.origin,
        current.pointer,
        { x: event.clientX, y: event.clientY },
        { width: box.offsetWidth, height: box.offsetHeight },
        { width: frame.clientWidth, height: frame.clientHeight },
        latest.current.reservedBottom(),
      ),
    );
  }
  function endDrag(event: ReactPointerEvent<HTMLDivElement>) {
    if (drag.current?.id !== event.pointerId) return;
    drag.current = undefined;
    if (event.currentTarget.hasPointerCapture(event.pointerId))
      event.currentTarget.releasePointerCapture(event.pointerId);
  }
  function moveWithKeys(event: ReactKeyboardEvent<HTMLButtonElement>) {
    const box = element.current,
      frame = latest.current.frame();
    if (!box || !frame || !position) return;
    const next = nudgePopup(
      position,
      event.key,
      { width: box.offsetWidth, height: box.offsetHeight },
      { width: frame.clientWidth, height: frame.clientHeight },
      event.shiftKey ? 64 : 16,
      latest.current.reservedBottom(),
    );
    if (!next) return;
    event.preventDefault();
    moved.current = true;
    setLimit(undefined);
    setPosition(next);
  }
  /** Keeps the PDF selection when a control of the window is pressed. */
  function keepSelection(event: ReactMouseEvent<HTMLElement>) {
    if (!(event.target as HTMLElement).closest("select, input, textarea"))
      event.preventDefault();
  }

  async function copy(text: string, done: string) {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setFeedback(done);
    } catch (error) {
      setFeedback(
        "复制失败（" + errorText(error) + "）。可选中文字后按 Ctrl+C。",
      );
    }
  }
  function switchProvider(id: string) {
    translateStore.chooseProvider(id);
    void translate(false, id);
  }

  const view = state.phase === "done" ? state.view : undefined;
  const others = translators.filter(
    (option) => option.ready && option.id !== activeProvider,
  );
  function step(kind: FailureStep) {
    switch (kind) {
      case "retry":
        return (
          <button key={kind} onClick={() => void translate(true)}>
            {failureStepLabels.retry}
          </button>
        );
      case "switch-provider":
        return others.length ? (
          others.slice(0, 3).map((option) => (
            <button
              key={kind + option.id}
              title={option.costNote}
              onClick={() => switchProvider(option.id)}
            >
              改用 {option.name}
            </button>
          ))
        ) : (
          <span key={kind} className="translate-hint">
            没有其他已就绪的翻译服务。
          </span>
        );
      case "open-services":
        return host ? (
          <button key={kind} onClick={() => host.openSettings("models")}>
            {failureStepLabels[kind]}
          </button>
        ) : (
          <span key={kind} className="translate-hint">
            请在“设置 → API 服务”中检查该服务。
          </span>
        );
      case "open-translate-settings":
        return host ? (
          <button key={kind} onClick={() => host.openSettings("translate")}>
            {failureStepLabels[kind]}
          </button>
        ) : (
          <span key={kind} className="translate-hint">
            请在“设置 → 翻译”中检查默认服务。
          </span>
        );
      default:
        return (
          <span key={kind} className="translate-hint">
            {failureStepLabels[kind]}
          </span>
        );
    }
  }
  function link(label: string, url: string) {
    if (!url) return null;
    return host ? (
      <button className="translate-link" onClick={() => host.openLink(url)}>
        {label}
      </button>
    ) : (
      <span className="translate-url">{url}</span>
    );
  }

  const paired = Boolean(view && view.segments.length > 1 && sourceVisible);
  const sourceText = view?.segments.length
    ? view.segments.map((segment) => segment.text).join("\n\n")
    : target.quote;
  return (
    <div
      ref={element}
      className={
        "translate-popup " +
        (floating ? "translate-floating" : "translate-docked")
      }
      role="dialog"
      aria-label="划词翻译"
      tabIndex={-1}
      style={
        floating
          ? {
              left: position?.left ?? 0,
              top: position?.top ?? 0,
              width: fit.width,
              maxHeight: Math.min(fit.maxHeight, limit ?? fit.maxHeight),
              visibility: position ? "visible" : "hidden",
            }
          : { bottom: dockBottom, maxHeight: Math.min(fit.maxHeight, 300) }
      }
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.preventDefault();
        event.stopPropagation();
        props.onClose();
      }}
    >
      <div
        className="translate-popup-header"
        onPointerDown={startDrag}
        onPointerMove={moveDrag}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onMouseDown={keepSelection}
      >
        {floating && (
          <button
            className="translate-move"
            aria-label="移动翻译浮窗：按方向键移动，按住 Shift 加大步长"
            title="拖动标题栏，或聚焦此处后按方向键移动"
            onKeyDown={moveWithKeys}
          >
            ⠿
          </button>
        )}
        <span className="translate-popup-title" title={target.pageLabel}>
          翻译 · {target.pageLabel}
        </span>
        <select
          aria-label="翻译服务"
          title="本次及之后的翻译使用的服务；默认服务在“设置 → 翻译”中选择"
          value={activeProvider}
          onChange={(event) => switchProvider(event.target.value)}
        >
          {!translators.some((option) => option.id === activeProvider) && (
            <option value={activeProvider}>{activeProvider}</option>
          )}
          {translators.map((option) => (
            <option
              key={option.id}
              value={option.id}
              disabled={!option.ready && option.id !== activeProvider}
            >
              {option.name}
              {option.ready ? "" : "（未配置）"}
            </option>
          ))}
        </select>
        <div className="translate-popup-controls">
          <button aria-label={sourceVisible ? "收起原文" : "显示原文"} aria-pressed={sourceVisible}
            title={sourceVisible ? "收起原文，只看译文" : "展开原文与译文对照"}
            onClick={() => setSourceVisible((value) => !value)}>原文</button>
          <button className="translate-mode-toggle"
            aria-label={floating ? "停靠翻译到底部" : "切换翻译为悬浮窗"}
            title={floating ? "将当前翻译停靠在阅读区底部，不修改默认设置" : "将当前翻译切换为悬浮窗，不修改默认设置"}
            onClick={toggleDocking}>{floating ? "停靠底部" : "悬浮"}</button>
          {props.onReturnToSource && <button aria-label="回到原文" title="回到当前附件的原选句并关闭翻译浮窗"
            onClick={props.onReturnToSource}>↩</button>}
          <button
            className="translate-close"
            aria-label="关闭翻译浮窗"
            title="关闭（Esc）"
            onClick={props.onClose}
          >
            ×
          </button>
        </div>
      </div>
      <div
        className="translate-popup-body"
        style={{ fontSize: settings.fontSize }}
      >
        {!paired && sourceVisible && (
          <section className="translate-source" aria-label="原文">
            <h4>原文</h4>
            {sourceText.split(/\n{2,}/).map((paragraph, index) => (
              <p key={index}>{paragraph}</p>
            ))}
          </section>
        )}
        <section className="translate-result" aria-live="polite">
          {state.phase === "idle" && (
            <div className="translate-idle">
              {target.hint && <p className="translate-hint">{target.hint}</p>}
              <button className="btn-primary" onClick={() => void translate()}>
                翻译
              </button>
            </div>
          )}
          {state.phase === "loading" && (
            <div className="translate-loading" role="status">
              <span className="spinner" aria-hidden="true" />
              正在翻译
              {state.provider ? `（${providerLabel(state.provider)}）` : ""}…
              <button onClick={stop}>取消</button>
            </div>
          )}
          {state.phase === "failed" && (
            <div className="translate-failure" role="alert">
              <strong>{state.failure.title}</strong>
              <p>{state.failure.message}</p>
              {state.failure.notes.map((note, index) => (
                <p key={index} className="translate-hint">
                  {note}
                </p>
              ))}
              <div className="translate-steps">
                {state.failure.steps.map(step)}
              </div>
            </div>
          )}
          {view && (
            <>
              {view.translated ? (
                <>
                  <h4>译文</h4>
                  {paired
                    ? view.segments.map((segment, index) => (
                        <div key={index} className="translate-pair">
                          <p className="translate-pair-source">
                            {segment.text}
                          </p>
                          <p>{segment.translated}</p>
                        </div>
                      ))
                    : view.translated
                        .split(/\n{2,}/)
                        .map((paragraph, index) => (
                          <p key={index}>{paragraph}</p>
                        ))}
                  <p className="translate-caption">{resultCaption(view)}</p>
                </>
              ) : (
                <p className="translate-hint">
                  没有取得译文，下面只有词典释义。
                </p>
              )}
              {view.notes.map((note, index) => (
                <p key={index} className="translate-note">
                  {note}
                </p>
              ))}
              {view.dictionary && (
                <section className="translate-dictionary" aria-label="词典">
                  <h4>
                    词典 · <span lang="en">{view.dictionary.word}</span>
                    {view.dictionary.phonetic && (
                      <span className="translate-phonetic">
                        {view.dictionary.phonetic}
                      </span>
                    )}
                  </h4>
                  {view.dictionary.meanings.map((meaning, index) => (
                    <div key={index} className="translate-meaning">
                      <span className="translate-pos">{meaning.label}</span>
                      <ol lang="en">
                        {meaning.definitions.map((definition, item) => (
                          <li key={item}>
                            {definition.definition}
                            {definition.example && (
                              <span className="translate-example">
                                例：{definition.example}
                              </span>
                            )}
                          </li>
                        ))}
                      </ol>
                    </div>
                  ))}
                  <p className="translate-attribution">
                    {view.dictionary.attribution.text}{" "}
                    {link("词条来源", view.dictionary.attribution.sourceUrl)}{" "}
                    {link("许可协议", view.dictionary.attribution.licenseUrl)}
                  </p>
                </section>
              )}
              {view.dictionaryMissing && (
                <p className="translate-hint">词典中没有这个词条。</p>
              )}
            </>
          )}
        </section>
      </div>
      <div className="translate-popup-actions" onMouseDown={keepSelection}>
        <button
          disabled={!view || !copyText(view)}
          onClick={() =>
            view &&
            void copy(
              copyText(view),
              view.translated ? "已复制译文" : "已复制释义",
            )
          }
        >
          {view && !view.translated && view.dictionary
            ? "复制释义"
            : "复制译文"}
        </button>
        <button
          disabled={!view}
          title={`把原文、译文和页码来源发送到${props.noteTargetLabel || "这篇文献的研究笔记"}`}
          onClick={() => {
            if (!view) return;
            props.onNote(translationNote(target.sourceNote, view));
            setFeedback(`已发送到${props.noteTargetLabel || "这篇文献的研究笔记"}`);
          }}
        >
          保存到笔记
        </button>
        <ReadingMenu title="更多翻译操作">
          <button disabled={!view} title="复制原文和译文；多段时逐段对照"
            onClick={() => view && void copy(bilingualText(target.quote, view), "已复制对照")}>
            复制对照
          </button>
          <button disabled={state.phase === "loading"} title="不使用缓存，向翻译服务重新请求"
            onClick={() => void translate(true)}>重新翻译</button>
          {floating && <button title="重新放置浮窗，避开选区" aria-label="重新定位翻译浮窗"
            onClick={() => place(true)}>归位</button>}
        </ReadingMenu>
        {props.noteTargetLabel && <span className="translate-note-target" title={props.noteTargetLabel}>
          目标：{props.noteTargetLabel}
        </span>}
        {feedback && (
          <span className="translate-feedback" role="status">
            {feedback}
          </span>
        )}
      </div>
    </div>
  );
}
