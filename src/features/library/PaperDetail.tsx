import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { call as coreCall, getWorkspaceIdentity, errorText, type Row } from "../../shared/api";
import { latestOnly, type WorkbenchHost } from "../../shared/contracts";
import { recordMaterialChange } from "../../shared/material-events";
import { preparePdfMaterial } from "../reader/pdf-material";
import { readingStates } from "../../shared/workspace";
import {
  Button,
  ErrorState,
  Icon,
  StatusIndicator,
  Tabs,
  type IconName,
} from "../../shared/ui";
import AttachmentPicker from "./AttachmentPicker";
import {
  AttachmentSection,
  type AttachmentHandlers,
  type ValidationState,
} from "./AttachmentSection";
import { NotesSection, type NoteHandlers } from "./NotesSection";
import { QuickSection, type QuickHandlers } from "./QuickSection";
import {
  candidatesFromDetail,
  type CoreCall,
  type PickerRequest,
} from "./attachment-picker";
import {
  attachmentRows,
  basicInfo,
  choiceView,
  noteCards,
  readTarget,
  readingStateOrder,
  sourceState,
  validationView,
} from "./detail-model";
import { Badge, Banner, Section } from "./detail-parts";
import JournalFacts from "../journals/JournalFacts";
import { applyJournalRecords } from "../journals/journal-refresh";
import "./library.css";
import "../notes/notes.css";
const noJournalRecords: Row[] = [];

export type PaperDetailProps = {
  /** Workbench id of the paper (`zotero-<KEY>`, `local-pdf-<sha>` …). */
  paperId: string;
  host: WorkbenchHost;
  /** The paper is in the shell's comparison list. */
  compared: boolean;
  onToggleCompare(): void;
  /** The page reads the paper again whenever this number changes. */
  refreshToken?: number;
  journalRecords?: Row[];
  /** Core access; the shared `call` unless a test injects another. */
  call?: CoreCall;
  /** The reading status was saved; lets the shell update its lists. */
  onStatusChange?(paperId: string, status: string): void;
  /**
   * The paper was read (also after every attachment change); lets the shell label its tabs
   * with the current title and attachment roles. `detail` is the `paper.detail` result.
   */
  onLoaded?(paper: Row, detail: Row): void;
  onHelp?(topicId: string): void;
};

export type DetailHandlers = AttachmentHandlers &
  Omit<NoteHandlers, "refresh" | "notice" | "error"> &
  Omit<QuickHandlers, "showNote"> & {
    refresh(): void;
    setStatus(status: string): void;
    /** The primary "read": the decided attachment, or the chooser. */
    readDefault(): void;
    askDefault(): void;
    toggleCompare(): void;
    evidence(): void;
    citations(): void;
    editJournal?(): void;
    notice(message: string): void;
    error(message: string): void;
  };

function Field({
  label,
  wide,
  children,
}: {
  label: string;
  wide?: boolean;
  children: ReactNode;
}) {
  return (
    <div className={wide ? "wide" : undefined}>
      <dt>{label}</dt>
      <dd>{children}</dd>
    </div>
  );
}

function Abstract({ text }: { text: string }) {
  const [open, setOpen] = useState(false);
  const long = text.length > 420;
  return (
    <div className="lit-abstract">
      <h4>摘要</h4>
      {text ? (
        <>
          <p className={long && !open ? "clamped" : undefined}>{text}</p>
          {long && (
            <Button
              small
              variant="ghost"
              aria-expanded={open}
              onClick={() => setOpen((value) => !value)}
            >
              {open ? "收起摘要" : "展开全部摘要"}
            </Button>
          )}
        </>
      ) : (
        <p className="lit-hint">这条文献没有摘要记录。</p>
      )}
    </div>
  );
}

function OperationRow({
  icon,
  title,
  description,
  action,
  onClick,
  pressed,
}: {
  icon: IconName;
  title: string;
  description: string;
  action: string;
  onClick(): void;
  pressed?: boolean;
}) {
  return (
    <li>
      <Icon name={icon} size={18} />
      <div>
        <strong>{title}</strong>
        <p>{description}</p>
      </div>
      <Button small aria-pressed={pressed} onClick={onClick}>
        {action}
      </Button>
    </li>
  );
}

/**
 * The detail page for a paper that has been read from Core. Presentation only: everything
 * it changes goes through `handlers`.
 */
export function PaperDetailView({
  detail,
  paperId,
  call,
  compared,
  refreshing,
  statusSaving,
  busyAttachment,
  validations,
  handlers,
  defaultExpandedNotes,
  defaultOpenAspects,
  onHelp,
}: {
  detail: Row;
  paperId: string;
  call: CoreCall;
  compared: boolean;
  refreshing?: boolean;
  statusSaving?: boolean;
  busyAttachment?: string;
  validations?: Record<string, ValidationState>;
  handlers: DetailHandlers;
  /** Notes unfolded from the start (`zotero:<KEY>` / `workbench:<id>`). */
  defaultExpandedNotes?: string[];
  /** Quick-view aspects unfolded from the start. */
  defaultOpenAspects?: string[];
  onHelp?(topicId: string): void;
}) {
  const prefix = "lit" + useId().replace(/[^A-Za-z0-9]/g, "");
  const anchors = {
    info: prefix + "-info",
    quick: prefix + "-quick",
    attachments: prefix + "-attachments",
    notes: prefix + "-notes",
    operations: prefix + "-operations",
  };
  const scroller = useRef<HTMLDivElement>(null);
  const [page, setPage] = useState("info");
  const [noteFocus, setNoteFocus] = useState<{ id: string; token: number }>();
  useEffect(() => { setPage("info"); setNoteFocus(undefined); }, [paperId]);
  const info = basicInfo(detail);
  const source = sourceState(detail);
  const choice = choiceView(detail);
  const target = readTarget(detail);
  const attachments = attachmentRows(detail);
  const notes = noteCards(detail);
  const selectPage = (next: string) => {
    setPage(next);
    scroller.current?.scrollTo({ top: 0 });
  };
  const jump = (anchor: string) => selectPage(Object.entries(anchors).find(([, id]) => id === anchor)?.[0] || "info");
  const showNote = (id: string) => {
    selectPage("notes");
    setNoteFocus((previous) => ({ id, token: (previous?.token || 0) + 1 }));
  };
  const byline = [
    info.authors.length > 6
      ? info.authors.slice(0, 6).join("、") + ` 等 ${info.authors.length} 人`
      : info.authors.join("、"),
    info.year,
    info.venue,
  ].filter(Boolean);
  const currentPdf = attachments.find(attachment => attachment.key === choice.attachmentKey);
  const currentValidation = currentPdf ? validations?.[currentPdf.key] : undefined;
  return (
    <div className="lit-detail" ref={scroller}>
      <header className="lit-header">
        <div className="lit-eyebrow">
          <span>{info.itemTypeLabel}</span>
          <span className="lit-source" data-kind={source.kind}>
            {refreshing ? (
              <StatusIndicator status="loading" label="正在读取…" />
            ) : (
              <StatusIndicator
                status={
                  source.kind === "cache"
                    ? "warning"
                    : source.kind === "live"
                      ? "success"
                      : "idle"
                }
                label={source.label}
              />
            )}
          </span>
          <Button
            small
            variant="ghost"
            icon="refresh"
            disabled={refreshing}
            title="重新从 Zotero 读取这条文献、它的附件和笔记"
            onClick={handlers.refresh}
          >
            刷新
          </Button>
        </div>
        <h2>{info.title}</h2>
        {byline.length > 0 && (
          <p className="lit-byline" title={info.authors.join("、")}>
            {byline.join(" · ")}
          </p>
        )}
        <p className="lit-current-pdf">
          当前 PDF：{currentPdf?.filename || currentPdf?.name || choice.summary}
          {currentPdf && <span> · {currentValidation?.state === "done" ? currentValidation.view.short.label : "正文核验中或尚未核验"}</span>}
        </p>
      </header>
      {/* A direct child of the scrolling page, so it stays reachable while reading below. */}
      <div className="lit-primary">
        <Button
          variant="primary"
          icon="reading"
          disabled={target.kind === "none"}
          title={
            target.kind === "none"
              ? target.reason
              : target.kind === "choose"
                ? "有多个 PDF：先选择要阅读的附件，不会自动打开"
                : choice.summary
          }
          onClick={handlers.readDefault}
        >
          {target.label}
        </Button>
        <Button icon="agent" onClick={handlers.askDefault}>
          询问 Agent
        </Button>
        <Button icon="notes" onClick={handlers.editPaperNote}>
          编辑笔记
        </Button>
      </div>
      <Tabs label="文献工作区" active={page} onChange={selectPage} items={[
        { id: "info", label: "基本信息" },
        { id: "quick", label: "快速了解" },
        { id: "attachments", label: `附件 ${attachments.length}` },
        { id: "notes", label: `笔记 ${notes.zotero.length + notes.workbench.length}` },
        { id: "operations", label: "研究操作" },
      ]} />
      {(source.kind === "cache" ||
        choice.mustRechoose ||
        choice.needsChoice) && (
        <div className="lit-alerts">
          {source.kind === "cache" && (
            <Banner tone="warn">
              Zotero 没有应答，以下是工作站上次读取的内容
              {source.cachedAtLabel && `（${source.cachedAtLabel}）`}
              ，可能不是最新的。
              {source.warning && <small>原因：{source.warning}</small>}
            </Banner>
          )}
          {(choice.mustRechoose || choice.needsChoice) && (
            <Banner tone="warn" alert={choice.mustRechoose}>
              {choice.summary}{" "}
              <button
                type="button"
                className="lit-link"
                onClick={() => jump(anchors.attachments)}
              >
                去附件区设置
              </button>
            </Banner>
          )}
        </div>
      )}

      <div className="lit-page" role="tabpanel" aria-label="基本信息" hidden={page !== "info"}>
      <Section anchor={anchors.info} title="基本信息" headingHidden>
        <Abstract text={info.abstract} />
        <dl className="lit-facts">
          <Field label="卷 / 期 / 页">
            {info.volumeIssuePages || "未记录"}
          </Field>
          <Field label="DOI">
            {info.doi ? (
              <a
                href={info.doiUrl}
                onClick={(event) => {
                  event.preventDefault();
                  handlers.openLink(info.doiUrl);
                }}
              >
                {info.doi}
              </a>
            ) : (
              "未记录"
            )}
          </Field>
          <Field label="阅读状态">
            <select
              aria-label="阅读状态"
              value={info.status}
              disabled={statusSaving}
              onChange={(event) => handlers.setStatus(event.target.value)}
            >
              {!readingStateOrder.includes(info.status) && (
                <option value={info.status}>{info.statusLabel}</option>
              )}
              {readingStateOrder.map((state) => (
                <option key={state} value={state}>
                  {readingStates[state]}
                </option>
              ))}
            </select>
            <small className="lit-hint" title="阅读状态只保存在工作站，不写入 Zotero">工作站状态</small>
          </Field>
          <Field label="引用数量">
            {info.citation.known ? (
              <>
                <strong>{info.citation.text}</strong>
                <small className="lit-hint">{info.citation.detail}</small>
              </>
            ) : (
              <>
                <Badge title={info.citation.detail}>{info.citation.text}</Badge>{" "}
                <button
                  type="button"
                  className="lit-link"
                  onClick={handlers.citations}
                >
                  在引用网络中查询
                </button>
              </>
            )}
          </Field>
          {info.venueMetrics.available && (info.venueMetrics.problem || info.venueMetrics.items.some(item => !item.label.includes("影响因子"))) && (
            <Field label="期刊指标" wide>
              {info.venueMetrics.problem ? (
                <Badge tone="warn">{info.venueMetrics.problem}</Badge>
              ) : (
                info.venueMetrics.items.filter(item => !item.label.includes("影响因子")).map((item) => (
                  <span key={item.label} className="lit-metric">
                    {item.label} <strong>{item.value}</strong>
                  </span>
                ))
              )}
              {info.venueMetrics.detail && (
                <small className="lit-hint">{info.venueMetrics.detail}</small>
              )}
            </Field>
          )}
          <Field label="期刊信息" wide>
            <JournalFacts record={detail.journal} call={call} openLink={handlers.openLink} onSettings={handlers.editJournal} />
          </Field>
          <Field label="Collection">
            {info.collections.length
              ? info.collections.map((collection) => (
                  <span
                    key={collection.key}
                    className="lit-tag"
                    title={
                      collection.cached
                        ? collection.path
                        : `分类 ${collection.key} 尚未读取到工作站`
                    }
                  >
                    {collection.cached
                      ? collection.path
                      : `未缓存的分类（${collection.key}）`}
                  </span>
                ))
              : "不在任何 Collection 中"}
          </Field>
          <Field label="标签">
            {info.tags.length
              ? info.tags.map((tag) => (
                  <span key={tag} className="lit-tag">
                    {tag}
                  </span>
                ))
              : "无"}
          </Field>
          <Field label="关联项目">
            {info.projects.length
              ? info.projects.map((project) => (
                  <span key={project.id || project.name} className="lit-tag">
                    {project.name}
                  </span>
                ))
              : "未加入科研项目"}
          </Field>
          {(info.publisher || info.language || info.addedLabel) && (
            <Field label="其他" wide>
              <span className="lit-hint">
                {[
                  info.publisher && `出版机构 ${info.publisher}`,
                  info.language && `语言 ${info.language}`,
                  info.addedLabel && `加入 Zotero 于 ${info.addedLabel}`,
                  info.modifiedLabel && `修改于 ${info.modifiedLabel}`,

                ]
                  .filter(Boolean)
                  .join(" · ")}
              </span>
            </Field>
          )}
        </dl>
        {info.zoteroKey && <details><summary>来源标识</summary><p className="lit-hint">Zotero 条目 Key：{info.zoteroKey}</p></details>}
      </Section>
      </div>

      <div className="lit-page" role="tabpanel" aria-label="快速了解" hidden={page !== "quick"}>
      <QuickSection
        anchor={anchors.quick}
        detail={detail}
        paperId={paperId}
        call={call}
        defaultOpen={defaultOpenAspects}
        handlers={{
          summarize: handlers.summarize,
          showNote,
          openNote: handlers.openNote,
          openLink: handlers.openLink,
        }}
      />
      </div>

      <div className="lit-page" role="tabpanel" aria-label="附件" hidden={page !== "attachments"}>
      {onHelp && <Button small variant="ghost" onClick={() => onHelp("mineru")}>MinerU 核验帮助</Button>}
      <AttachmentSection
        anchor={anchors.attachments}
        detail={detail}
        busyKey={busyAttachment}
        validations={validations || {}}
        handlers={handlers}
      />
      </div>

      <div className="lit-page" role="tabpanel" aria-label="笔记" hidden={page !== "notes"}>
      <NotesSection
        anchor={anchors.notes}
        detail={detail}
        paperId={paperId}
        call={call}
        cached={source.kind === "cache"}
        focus={noteFocus}
        defaultExpanded={defaultExpandedNotes}
        handlers={{
          openNote: handlers.openNote,
          openNoteTab: handlers.openNoteTab,
          openNoteReader: handlers.openNoteReader,
          deleteNote: handlers.deleteNote,
          editPaperNote: handlers.editPaperNote,
          openLink: handlers.openLink,
          refresh: handlers.refresh,
          notice: handlers.notice,
          error: handlers.error,
        }}
      />
      </div>

      <div className="lit-page" role="tabpanel" aria-label="研究操作" hidden={page !== "operations"}>
      <Section anchor={anchors.operations} title="研究操作" headingHidden>
        <ul className="lit-operations">
          <OperationRow
            icon="sparkles"
            title="AI 总结"
            description="选择模板和模型后生成总结；已有的总结显示在“快速了解”中。"
            action="生成 AI 总结"
            onClick={handlers.summarize}
          />
          <OperationRow
            icon="matrix"
            title="证据"
            description={
              info.counts.evidence
                ? `这条文献已保存 ${info.counts.evidence} 条证据。`
                : "从原文提取带页码的证据候选，核验后进入证据矩阵。"
            }
            action="提取证据"
            onClick={handlers.evidence}
          />
          <OperationRow
            icon="graph"
            title="研究关系图"
            description={
              info.citation.known
                ? `${info.citation.text}（${info.citation.detail}）。`
                : "查看它引用了谁、被谁引用；引用数量尚未查询。"
            }
            action="查看研究关系图"
            onClick={handlers.citations}
          />
          <OperationRow
            icon={compared ? "check" : "plus"}
            title="比较列表"
            description={
              compared
                ? "已在比较列表中，可与其他文献一起交给 Agent 比较。"
                : "加入后可与其他文献一起比较方法、数据和结论。"
            }
            action={compared ? "移出比较列表" : "加入比较列表"}
            pressed={compared}
            onClick={handlers.toggleCompare}
          />
        </ul>
        {info.counts.annotations > 0 && (
          <p className="lit-hint">
            工作站中这条文献有 {info.counts.annotations}{" "}
            条批注，在阅读器里查看。
          </p>
        )}
      </Section>
      </div>
    </div>
  );
}

type LoadState =
  | { status: "loading" }
  | { status: "error"; message: string }
  | { status: "ready"; detail: Row };

/**
 * Detail page of one paper: basic information, a quick view from existing summaries, the
 * attachments with the user's choices, both kinds of notes, and the research operations.
 * Opening this page never opens a PDF; the user chooses the attachment to read.
 */
export default function PaperDetail({
  paperId,
  host,
  compared,
  onToggleCompare,
  refreshToken,
  call = coreCall,
  onStatusChange,
  onLoaded,
  onHelp,
  journalRecords = noJournalRecords,
}: PaperDetailProps) {
  const [load, setLoad] = useState<LoadState>({ status: "loading" });
  const [refreshing, setRefreshing] = useState(false);
  const [statusSaving, setStatusSaving] = useState(false);
  const [busyAttachment, setBusyAttachment] = useState<string>();
  const [validations, setValidations] = useState<
    Record<string, ValidationState>
  >({});
  const [picker, setPicker] = useState<PickerRequest>();
  // One guard for everything that belongs to the paper on screen: switching the paper (or
  // leaving the page) makes every answer still on its way a stale one.
  const loads = useRef(latestOnly()).current;
  const shown = useRef(paperId);
  shown.current = paperId;
  // The newest props are used when an answer arrives, without re-reading the paper because
  // a callback of the shell changed identity.
  const latest = useRef({ host, call, onLoaded, onStatusChange });
  latest.current = { host, call, onLoaded, onStatusChange };
  const latestJournals = useRef(journalRecords);
  latestJournals.current = journalRecords;
  const openPicker = useRef<PickerRequest | undefined>(undefined);
  const pickerSequence = useRef(0);
  const autoChoiceRequested = useRef("");
  const validationRequests = useRef(new Map<string, number>());
  /** The paper asked for is on screen (as opposed to being loaded for the first time). */
  const onScreen = useRef(false);

  const read = useCallback(
    async (refresh: boolean) => {
      const ticket = loads.next();
      setRefreshing(true);
      try {
        const detail = await latest.current.call("paper.detail", {
          paperId,
          refresh,
        });
        if (!loads.isCurrent(ticket)) return;
        if (!detail || typeof detail !== "object" || !detail.paper)
          throw "文献详情：核心服务没有返回这条文献的记录";
        onScreen.current = true;
        setLoad({ status: "ready", detail: applyJournalRecords(detail, latestJournals.current) });
        latest.current.onLoaded?.(detail.paper, detail);
      } catch (error) {
        if (!loads.isCurrent(ticket)) return;
        // A failed re-read keeps what is on screen and is reported through the shell;
        // a failed first load has nothing to keep and explains itself on the page.
        if (onScreen.current)
          latest.current.host.error("文献详情 · " + errorText(error));
        else setLoad({ status: "error", message: errorText(error) });
      } finally {
        if (loads.isCurrent(ticket)) setRefreshing(false);
      }
    },
    [loads, paperId],
  );

  // Another paper: nothing of the previous one may stay on screen while the new one loads.
  useEffect(() => {
    onScreen.current = false;
    setLoad({ status: "loading" });
    setValidations({});
    setBusyAttachment(undefined);
    setStatusSaving(false);
    openPicker.current = undefined;
    setPicker(undefined);
    void read(true);
    return () => loads.cancel();
  }, [paperId, read, loads]);
  // The shell asked for a re-read of the same paper: keep showing it meanwhile.
  const token = useRef(refreshToken);
  useEffect(() => {
    if (token.current === refreshToken) return;
    token.current = refreshToken;
    void read(true);
  }, [refreshToken, read]);

  const detail = load.status === "ready" ? load.detail : undefined;
  const latestMaterial = useRef(detail);
  latestMaterial.current = detail;
  const materialKey = JSON.stringify([detail?.paper?.id, detail?.attachments, detail?.attachmentChoice, detail?.preferredAttachmentKey]);
  useEffect(() => {
    setLoad(previous => {
      if (previous.status !== "ready") return previous;
      const next = applyJournalRecords(previous.detail, journalRecords);
      return next === previous.detail ? previous : { status: "ready", detail: next };
    });
  }, [journalRecords]);
  const current = (id: string) => shown.current === id;

  // The detail remains usable while existing cache/PDF provenance is checked in Core.
  // It does not open a reader, download an attachment, or run a PDF parser.
  useEffect(() => {
    const detail = latestMaterial.current;
    if (!detail) return;
    const choice = choiceView(detail);
    const key = choice.attachmentKey;
    if (!key) {
      const requestKey = JSON.stringify([paperId, candidatesFromDetail(detail).map(candidate => candidate.key)]);
      if (choice.needsChoice && autoChoiceRequested.current !== requestKey) {
        autoChoiceRequested.current = requestKey;
        choose("核验已有 MinerU 缓存", attachmentKey => { void handlers.validate(attachmentKey); });
      }
      return;
    }
    let live = true;
    const workspaceId = getWorkspaceIdentity();
    const request = (validationRequests.current.get(key) || 0) + 1;
    validationRequests.current.set(key, request);
    setValidations(all => ({ ...all, [key]: { state: "running" } }));
    void (async () => {
      await preparePdfMaterial(call, workspaceId || "", paperId, key);
      if (!live || shown.current !== paperId || workspaceId !== getWorkspaceIdentity() || validationRequests.current.get(key) !== request) return;
      return await call("mineru.auto-verify", { paperId, attachmentKey: key });
    })().then(result => {
      if (!result) return;
      if (!live || shown.current !== paperId || workspaceId !== getWorkspaceIdentity() || validationRequests.current.get(key) !== request) return;
      setValidations(all => ({ ...all, [key]: { state: "done", view: validationView(result) } }));
      recordMaterialChange({ paperId, attachmentKey: key, verified: result.usable === true, workspaceId });
    }).catch(error => {
      if (live && shown.current === paperId && workspaceId === getWorkspaceIdentity() && validationRequests.current.get(key) === request) setValidations(all => ({ ...all, [key]: { state: "error", message: errorText(error) } }));
    });
    return () => { live = false; };
  }, [materialKey, paperId, call]);

  /** Shows the chooser with the attachments already on screen and reports the choice. */
  function choose(purpose: string, then: (attachmentKey: string) => void) {
    if (!detail) return;
    const choice = choiceView(detail);
    const id = paperId;
    const request: PickerRequest = {
      id: (pickerSequence.current += 1),
      paperId: id,
      purpose,
      reason: choice.mustRechoose ? "preferred-unavailable" : "ambiguous",
      message: choice.summary,
      candidates: candidatesFromDetail(detail),
      finish(ref) {
        // Answered already, replaced by a newer chooser, or the paper was switched.
        if (openPicker.current !== request) return;
        openPicker.current = undefined;
        setPicker(undefined);
        if (!ref || !current(id)) return;
        // The chooser may have stored a new preferred attachment.
        void read(false);
        then(ref.attachmentKey);
      },
    };
    openPicker.current = request;
    setPicker(request);
  }

  async function saveAttachment(
    attachmentKey: string,
    change: Row,
    done: string,
  ) {
    const id = paperId;
    setBusyAttachment(attachmentKey);
    try {
      await call("attachments.set", { paperId: id, attachmentKey, ...change });
      if (!current(id)) return;
      host.notice(done);
      await read(false);
    } catch (error) {
      if (current(id)) host.error("附件设置 · " + errorText(error));
    } finally {
      if (current(id)) setBusyAttachment(undefined);
    }
  }

  const handlers: DetailHandlers = {
    refresh: () => void read(true),
    notice: (message) => host.notice(message),
    error: (message) => host.error(message),
    openLink: (href) => host.openLink(href),
    openNote: (noteId) => host.openNote(noteId),
    openNoteReader: host.openNoteReader ? (target) => host.openNoteReader?.(target) : undefined,
    openNoteTab: host.openNoteTab ? (target) => host.openNoteTab?.(target) : undefined,
    deleteNote: host.deleteNote ? (noteId) => host.deleteNote?.(noteId) : undefined,
    editPaperNote: () => host.openPaperNote(paperId),
    editJournal: () => host.openSettings("journals"),
    summarize() {
      const key = detail && choiceView(detail).attachmentKey;
      host.openSummary({
        papers: [key ? { paperId, attachmentKey: key } : paperId],
      });
    },
    evidence: () => host.openEvidence([paperId]),
    citations: () => host.openCitations(paperId),
    toggleCompare: () => onToggleCompare(),
    read: (attachmentKey) => host.openAttachment({ paperId, attachmentKey }),
    reveal: (attachmentKey) => {
      const id = paperId;
      void call("attachments.reveal", { paperId: id, attachmentKey }).then(() => {
        if (current(id)) host.notice("已请求在文件夹中显示附件。");
      }).catch(error => { if (current(id)) host.error("附件定位 · " + errorText(error)); });
    },
    ask: (attachmentKey) =>
      host.askAgent({ scope: { kind: "attachment", paperId, attachmentKey } }),
    readDefault() {
      if (!detail) return;
      const target = readTarget(detail);
      if (target.kind === "open")
        host.openAttachment({ paperId, attachmentKey: target.attachmentKey });
      else if (target.kind === "choose")
        choose("用于阅读", (attachmentKey) =>
          host.openAttachment({ paperId, attachmentKey }),
        );
    },
    askDefault() {
      if (!detail) return;
      const choice = choiceView(detail);
      const list = attachmentRows(detail);
      const ask = (attachmentKey: string) => {
        const row = list.find((item) => item.key === attachmentKey);
        // Core would leave an excluded attachment out entirely; say so instead of sending
        // a question that has nothing to read.
        if (row?.contextExcluded) {
          host.notice(
            `“${row.label}”已设为不参与 Agent 上下文。请先在附件区恢复，或选择其他附件。`,
          );
          return;
        }
        host.askAgent({
          scope: { kind: "attachment", paperId, attachmentKey },
        });
      };
      const decided = list.find((row) => row.key === choice.attachmentKey);
      if (decided) return ask(decided.key);
      if (choice.openable > 0) return choose("用于询问 Agent", ask);
      // No PDF can be read: the question goes out with the paper alone, and the user is
      // told what the agent will have instead of the full text.
      host.notice(
        basicInfo(detail).abstract
          ? "这条文献没有可打开的 PDF，Agent 只能依据摘要回答，不是全文。"
          : "这条文献没有可打开的 PDF，也没有摘要，Agent 得不到它的内容。",
      );
      host.askAgent({ scope: { kind: "papers", items: [paperId] } });
    },
    async setStatus(status) {
      const id = paperId;
      setStatusSaving(true);
      try {
        await call("triage.set", { paperId: id, status });
        if (!current(id)) return;
        setLoad((previous) =>
          previous.status === "ready"
            ? {
                status: "ready",
                detail: {
                  ...previous.detail,
                  paper: { ...previous.detail.paper, status },
                },
              }
            : previous,
        );
        host.notice(
          `阅读状态已设为“${readingStates[status] || status}”（只保存在工作站）`,
        );
        latest.current.onStatusChange?.(id, status);
      } catch (error) {
        if (current(id)) host.error("阅读状态 · " + errorText(error));
      } finally {
        if (current(id)) setStatusSaving(false);
      }
    },
    setRole: (attachmentKey, role) =>
      void saveAttachment(
        attachmentKey,
        { role },
        role ? "附件角色已保存" : "已清除附件角色",
      ),
    setPreferred: (attachmentKey, preferred) =>
      void saveAttachment(
        attachmentKey,
        { preferred },
        preferred ? "已设为首选附件" : "已取消首选附件",
      ),
    setContextExcluded: (attachmentKey, contextExcluded) =>
      void saveAttachment(
        attachmentKey,
        { contextExcluded },
        contextExcluded
          ? "此附件不再参与 Agent 上下文"
          : "此附件重新参与 Agent 上下文",
      ),
    async validate(attachmentKey) {
      const id = paperId;
      const workspaceId = getWorkspaceIdentity();
      const request = (validationRequests.current.get(attachmentKey) || 0) + 1;
      validationRequests.current.set(attachmentKey, request);
      setValidations((all) => ({
        ...all,
        [attachmentKey]: { state: "running" },
      }));
      let outcome: ValidationState;
      try {
        await preparePdfMaterial(call, workspaceId || "", id, attachmentKey);
        if (!current(id) || workspaceId !== getWorkspaceIdentity() || validationRequests.current.get(attachmentKey) !== request) return;
        const result = await call("mineru.auto-verify", { paperId: id, attachmentKey });
        outcome = {
          state: "done",
          view: validationView(result),
        };
        if (current(id) && workspaceId === getWorkspaceIdentity()) recordMaterialChange({ paperId: id, attachmentKey, verified: result.usable === true, workspaceId });
      } catch (error) {
        outcome = { state: "error", message: errorText(error) };
      }
      if (!current(id) || workspaceId !== getWorkspaceIdentity() || validationRequests.current.get(attachmentKey) !== request) return;
      // Availability changed in place; historical answers keep their original records.
      setValidations((all) => ({ ...all, [attachmentKey]: outcome }));
    },
    async selectParse(attachmentKey, sourceAttachmentKey, cacheDir) {
      const id = paperId, workspaceId = getWorkspaceIdentity();
      validationRequests.current.set(attachmentKey, (validationRequests.current.get(attachmentKey) || 0) + 1);
      setValidations(all => ({ ...all, [attachmentKey]: { state: "running" } }));
      try {
        await call("mineru.map", { paperId:id, attachmentKey, sourceAttachmentKey, cacheDir, confirmed:true });
        if (!current(id) || workspaceId !== getWorkspaceIdentity()) return;
        await read(false);
        if (!current(id) || workspaceId !== getWorkspaceIdentity()) return;
        await handlers.validate(attachmentKey);
      } catch (error) { if (current(id) && workspaceId === getWorkspaceIdentity()) setValidations(all => ({...all, [attachmentKey]:{state:"error", message:errorText(error)}})); }
    },
  };

  if (load.status === "loading")
    return (
      <div className="lit-detail lit-detail-state" aria-busy="true">
        <StatusIndicator status="loading" label="正在读取文献详情…" />
      </div>
    );
  if (load.status === "error")
    return (
      <div className="lit-detail lit-detail-state">
        <ErrorState
          title="没有读到这条文献"
          message={load.message}
          onRetry={() => {
            setLoad({ status: "loading" });
            void read(true);
          }}
        />
      </div>
    );
  return (
    <>
      <PaperDetailView
        key={paperId}
        detail={load.detail}
        paperId={paperId}
        call={call}
        compared={compared}
        refreshing={refreshing}
        statusSaving={statusSaving}
        busyAttachment={busyAttachment}
        validations={validations}
        handlers={handlers}
        onHelp={onHelp}
      />
      {picker && (
        <AttachmentPicker
          request={picker}
          call={call}
          paperTitle={basicInfo(load.detail).title}
        />
      )}
    </>
  );
}
