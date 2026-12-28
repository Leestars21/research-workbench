import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { Row } from "../../shared/api";
import { Button, Icon, SearchBox } from "../../shared/ui";
import { Markdown } from "../notes/Markdown";
import { ZoteroNoteBody } from "../notes/ZoteroNoteBody";
import type { NoteReaderTarget } from "../notes/note-reader-state";
import type { CoreCall } from "./attachment-picker";
import {
  filterNotes,
  noteCards,
  searchSnippet,
  type NoteCard,
} from "./detail-model";
import { Badge, Banner, Section, copyText } from "./detail-parts";

/** Long lists (a paper can carry hundreds of Zotero notes) are shown in steps of this size. */
const PAGE = 30;

export type NoteHandlers = {
  /** Opens a workbench note in the editor. */
  openNote(noteId: string): void;
  openNoteReader?(target: NoteReaderTarget): void;
  openNoteTab?(target: NoteReaderTarget): void;
  deleteNote?(noteId: string): void;
  /** Opens (or starts) the workbench note of this paper. */
  editPaperNote(): void;
  openLink(href: string): void;
  /** Reads the paper again from Zotero. */
  refresh(): void;
  notice(message: string): void;
  error(message: string): void;
};

const domId = (cardId: string) =>
  "lit-note-" + cardId.replace(/[^A-Za-z0-9_-]/g, "-");

function NoteItem({
  card,
  open,
  query,
  paperId,
  call,
  onToggle,
  onLink,
  handlers,
}: {
  card: NoteCard;
  open: boolean;
  query: string;
  paperId: string;
  call: CoreCall;
  onToggle(): void;
  /** Stable across renders, so that the rendered note is not rebuilt. */
  onLink(href: string): void;
  handlers: NoteHandlers;
}) {
  const snippet = query ? searchSnippet(card.text, query) : undefined;
  const body = domId(card.id);
  const target: NoteReaderTarget = card.source === "workbench" ? { source: "workbench", noteId: card.key, paperId } : { source: "zotero", noteKey: card.key, paperId };
  // Rendered when first opened and kept while folded: opening it again costs nothing and
  // asks Core for nothing.
  const [rendered, setRendered] = useState(open);
  if (open && !rendered) setRendered(true);
  return (
    <li className="lit-note" id={body + "-item"} data-source={card.source}>
      <div className="lit-note-head">
        <button
          type="button"
          className="lit-fold"
          aria-expanded={open}
          aria-controls={body}
          onClick={onToggle}
        >
          <Icon name={open ? "chevronDown" : "chevron"} size={14} />
          <span title={card.title}>{card.title}</span>
        </button>
        <div className="lit-note-actions">
          <Button small disabled={!handlers.openNoteTab && card.source === "zotero"} onClick={() => handlers.openNoteTab ? handlers.openNoteTab(target) : handlers.openNote(card.key)}>标签打开</Button>
          <Button small disabled={!handlers.openNoteReader} onClick={() => handlers.openNoteReader?.(target)}>独立打开</Button>
          <Button
            small
            variant="ghost"
            title="复制这条笔记的 Markdown 文本"
            onClick={() =>
              void copyText(card.markdown).then(
                () => handlers.notice(`已复制笔记“${card.title}”`),
                (error) =>
                  handlers.error(
                    "复制笔记 · " +
                      (error instanceof Error ? error.message : String(error)),
                  ),
              )
            }
          >
            复制
          </Button>
          {card.source === "workbench" && (
            <Button
              small
              icon="notes"
              onClick={() => handlers.openNote(card.key)}
            >
              打开编辑
            </Button>
          )}
          {card.source === "workbench" && handlers.deleteNote && <Button small variant="ghost" onClick={() => handlers.deleteNote?.(card.key)}>移入回收站</Button>}
        </div>
      </div>
      <div className="lit-note-meta">
        <Badge tone={card.generated ? "accent" : "muted"}>
          {card.originLabel}
        </Badge>
        {card.readOnly && (
          <Badge title="工作站不会修改 Zotero 中的笔记；需要修改请在 Zotero 中进行。">
            只读 · 在 Zotero 中编辑
          </Badge>
        )}
        <span>{card.dateLabel}</span>
        <span>{card.characters} 字</span>
        {card.tags.map((tag) => (
          <span key={tag} className="lit-tag">
            {tag}
          </span>
        ))}
      </div>
      {card.notices.map((notice, index) => (
        <Banner key={index} tone={notice.tone}>
          {notice.text}
        </Banner>
      ))}
      {!open && (
        <p className="lit-note-preview">
          {snippet ? (
            <>
              {snippet.before}
              <mark>{snippet.match}</mark>
              {snippet.after}
            </>
          ) : (
            card.preview || "（空笔记）"
          )}
        </p>
      )}
      <div id={body} hidden={!open} className="lit-note-body">
        {rendered && (
          <NoteBody card={card} paperId={paperId} call={call} onLink={onLink} />
        )}
      </div>
    </li>
  );
}

/**
 * The rendered text of one note. Memoised: a long note with formulas is not rendered again
 * for every key typed into the search box or every other change elsewhere on the page.
 */
const NoteBody = memo(function NoteBody({
  card,
  paperId,
  call,
  onLink,
}: {
  card: NoteCard;
  paperId: string;
  call: CoreCall;
  onLink(href: string): void;
}) {
  if (card.source === "workbench")
    return (
      <div className="note-markdown">
        <Markdown text={card.markdown} onLink={onLink} />
      </div>
    );
  return (
    <>
      {card.provenance.length > 0 && <details className="summary-provenance"><summary>来源与生成记录</summary>{card.provenance.map((line, index) => <p key={index} className="lit-hint">{line}</p>)}</details>}
      <ZoteroNoteBody
        call={call}
        paperId={paperId}
        noteKey={card.key}
        markdown={card.markdown}
        images={card.images}
        revision={card.contentSha256}
        onLink={onLink}
      />
    </>
  );
});

function NoteGroup({
  title,
  explanation,
  cards,
  total,
  limit,
  onMore,
  children,
}: {
  title: string;
  explanation: string;
  /** The notes of this kind that match the search. */
  cards: NoteCard[];
  /** All notes of this kind. */
  total: number;
  limit: number;
  onMore(): void;
  children(card: NoteCard): ReactNode;
}) {
  return (
    <div className="lit-note-group">
      <h4>
        {title}
        <small>
          {cards.length === total
            ? `${total} 条`
            : `${cards.length} / ${total} 条`}
        </small>
      </h4>
      <p className="lit-hint">{explanation}</p>
      {cards.length > 0 && (
        <ul className="lit-notes">{cards.slice(0, limit).map(children)}</ul>
      )}
      {cards.length > limit && (
        <Button small onClick={onMore}>
          再显示 {Math.min(PAGE, cards.length - limit)} 条（还有{" "}
          {cards.length - limit} 条）
        </Button>
      )}
    </div>
  );
}

/**
 * D: the notes of a paper. Zotero's own notes (including those written by summarising
 * plugins) are read-only; workbench Markdown notes open in the editor. The two lists are
 * never merged, and one search box filters both.
 */
export function NotesSection({
  anchor,
  detail,
  paperId,
  call,
  cached,
  focus,
  defaultExpanded = [],
  defaultQuery = "",
  handlers,
}: {
  anchor: string;
  detail: Row;
  paperId: string;
  call: CoreCall;
  /** The lists come from the workbench cache because Zotero did not answer. */
  cached: boolean;
  /** A note to unfold and scroll to; `token` makes a repeated request count again. */
  focus?: { id: string; token: number };
  /** Notes unfolded from the start (ids as in `NoteCard.id`). */
  defaultExpanded?: string[];
  defaultQuery?: string;
  handlers: NoteHandlers;
}) {
  const cards = useMemo(() => noteCards(detail), [detail]);
  const [query, setQuery] = useState(defaultQuery);
  const [expanded, setExpanded] = useState<string[]>(defaultExpanded);
  const [limits, setLimits] = useState({ zotero: PAGE, workbench: PAGE });
  const container = useRef<HTMLDivElement>(null);
  const pendingScroll = useRef<string | undefined>(undefined);
  const zotero = filterNotes(cards.zotero, query);
  const workbench = filterNotes(cards.workbench, query);
  const total = cards.zotero.length + cards.workbench.length;
  const matched = zotero.length + workbench.length;
  const shownIds = [
    ...zotero.slice(0, limits.zotero),
    ...workbench.slice(0, limits.workbench),
  ].map((card) => card.id);
  const allShownOpen =
    shownIds.length > 0 && shownIds.every((id) => expanded.includes(id));

  // A note was asked for from elsewhere on the page: make it visible, then scroll to it.
  useEffect(() => {
    if (!focus) return;
    const kind = focus.id.startsWith("workbench:") ? "workbench" : "zotero";
    const index = cards[kind].findIndex((card) => card.id === focus.id);
    if (index < 0) return;
    pendingScroll.current = domId(focus.id) + "-item";
    setQuery("");
    setExpanded((ids) => (ids.includes(focus.id) ? ids : [...ids, focus.id]));
    setLimits((value) =>
      index < value[kind]
        ? value
        : { ...value, [kind]: Math.ceil((index + 1) / PAGE) * PAGE },
    );
    // `cards` is read as it is when the request arrives; a later reload is not a request.
  }, [focus]);
  useEffect(() => {
    const id = pendingScroll.current;
    if (!id) return;
    const element = container.current?.querySelector<HTMLElement>("#" + id);
    // Not rendered yet, or still inside a folded block: wait for the next render.
    if (!element || element.offsetParent === null) return;
    pendingScroll.current = undefined;
    element.scrollIntoView({ block: "start" });
  });

  const toggle = (id: string) =>
    setExpanded((ids) =>
      ids.includes(id) ? ids.filter((item) => item !== id) : [...ids, id],
    );
  // One function for the lifetime of the block, whatever the shell passes on each render.
  const linkTarget = useRef(handlers.openLink);
  linkTarget.current = handlers.openLink;
  const openLink = useCallback((href: string) => linkTarget.current(href), []);
  const item = (card: NoteCard) => (
    <NoteItem
      key={card.id}
      card={card}
      open={expanded.includes(card.id)}
      query={query.trim()}
      paperId={paperId}
      call={call}
      onToggle={() => toggle(card.id)}
      onLink={openLink}
      handlers={handlers}
    />
  );
  return (
    <Section
      anchor={anchor}
      title="笔记"
      count={
        total
          ? `Zotero ${cards.zotero.length} 条 · 工作站 ${cards.workbench.length} 条`
          : "无"
      }
      expandToken={focus?.token}
      actions={
        <>
          <Button
            small
            icon="refresh"
            title="重新从 Zotero 读取笔记"
            onClick={handlers.refresh}
          >
            刷新
          </Button>
          <Button small icon="notes" onClick={handlers.editPaperNote}>
            编辑笔记
          </Button>
        </>
      }
    >
      <div ref={container}>
        {cached && (
          <Banner tone="warn">
            Zotero 未连接，以下 Zotero 笔记来自工作站缓存，可能不是最新内容。
          </Banner>
        )}
        {detail.truncated === true && (
          <Banner tone="warn">
            这条文献的子条目超过工作站单次读取的上限，以下 Zotero 笔记不完整。
          </Banner>
        )}
        {total > 0 && (
          <div className="lit-note-tools">
            <SearchBox
              label="在这条文献的笔记中搜索"
              placeholder="搜索 Zotero 笔记与工作站笔记"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              onClear={() => setQuery("")}
            />
            <Button
              small
              variant="ghost"
              disabled={!shownIds.length}
              onClick={() =>
                setExpanded((ids) =>
                  allShownOpen
                    ? ids.filter((id) => !shownIds.includes(id))
                    : [...new Set([...ids, ...shownIds])],
                )
              }
            >
              {allShownOpen ? "全部折叠" : "全部展开"}
            </Button>
            <span className="lit-hint" role="status">
              {query.trim()
                ? matched
                  ? `${matched} / ${total} 条笔记包含“${query.trim()}”`
                  : `没有笔记包含“${query.trim()}”`
                : ""}
            </span>
          </div>
        )}
        {total === 0 ? (
          <div className="lit-empty">
            <p>这条文献还没有笔记。</p>
            <Button small icon="notes" onClick={handlers.editPaperNote}>
              新建工作站笔记
            </Button>
          </div>
        ) : (
          <>
            <NoteGroup
              title="Zotero 笔记"
              explanation="来自 Zotero，只读显示。包括你在 Zotero 中写的笔记和插件生成的子笔记（如 AI Butler 的总结）。"
              cards={zotero}
              total={cards.zotero.length}
              limit={limits.zotero}
              onMore={() =>
                setLimits((value) => ({
                  ...value,
                  zotero: value.zotero + PAGE,
                }))
              }
            >
              {item}
            </NoteGroup>
            <NoteGroup
              title="工作站笔记"
              explanation="保存在工作站的 Markdown 笔记，可以编辑；不会写入 Zotero，也不会替换上面的 Zotero 笔记。"
              cards={workbench}
              total={cards.workbench.length}
              limit={limits.workbench}
              onMore={() =>
                setLimits((value) => ({
                  ...value,
                  workbench: value.workbench + PAGE,
                }))
              }
            >
              {item}
            </NoteGroup>
          </>
        )}
      </div>
    </Section>
  );
}
