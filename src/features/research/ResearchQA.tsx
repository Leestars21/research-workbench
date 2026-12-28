import { useEffect, useMemo, useRef, useState } from "react";
import { call as coreCall, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import {
  latestOnly,
  type AttachmentRef,
  type ContextBundle,
  type ContextItem,
  type ContextScope,
  type WorkbenchHost,
} from "../../shared/contracts";
import { Button, Dialog, EmptyState, ErrorState, Icon, Progress, StatusIndicator, Tabs } from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import HelpTip from "../../shared/ui/HelpTip";
import { AnswerMarkdown, type CiteState } from "./AnswerMarkdown";
import { EvidenceLink } from "./EvidenceLink";
import AgentObjectReview from "../agents/AgentObjectReview";
import { researchArtifactTask } from "../agents/research-agent-tasks";
import { GenerationRecord } from "../agents/ReadingSessionBar";
import { evidenceLocation, levelLabel } from "./evidence-ref.ts";
import {
  answerPrompt,
  analyseAnswer,
  coverageOf,
  buildScope,
  renderAnswer,
  saveAnswerNote,
  type AskOutcome,
  type AskStage,
  type Coverage,
  type QaTask,
  type ScopeKind,
} from "./library-qa.ts";
import type { CoreCall, PaperBrief } from "./types.ts";
import "./research.css";

type Props = {
  host: WorkbenchHost;
  /** `answer` (default) answers a question; `review` writes a structured, sourced review. */
  mode?: QaTask;
  /** Papers ticked in the library list. */
  checkedPaperIds: string[];
  /** The paper selected in the library, if any. */
  selectedPaper?: PaperBrief;
  /** The attachment of the selected paper that is open in the reader, if any. */
  activeAttachment?: AttachmentRef;
  /** The Zotero collection selected in the sidebar. */
  collection?: { key: string; name?: string };
  includeSubcollections?: boolean;
  /** A question to start with, e.g. when the view is opened from another one. */
  initialQuestion?: string;
  /** Core access; defaults to the desktop bridge. */
  call?: CoreCall;
};

type Asked = {
  question: string;
  scope: ContextScope;
  scopeLabel: string;
  /** Set for a single-paper question, so the saved note belongs to that paper. */
  paperId: string;
  answeredAt: string;
  runId?: string;
  outcome: AskOutcome | { status: "prepared"; bundle: ContextBundle; coverage: Coverage; message: string };
};

const TEXTS: Record<QaTask, { eyebrow: string; title: string; intro: string; label: string; placeholder: string; action: string; empty: string; emptyHint: string }> = {
  answer: {
    eyebrow: "LIBRARY Q&A",
    title: "文献库问答",
    intro: "先在所选范围的原文中检索，再由模型只依据检索到的片段回答。每项结论都能回到论文、附件、章节和页码。",
    label: "问题",
    placeholder: "例如：这些论文分别如何确定先验分布？各自的验证数据是什么？",
    action: "提问",
    empty: "向文献库提问",
    emptyHint: "选择范围并输入问题。回答会附带原文依据；只读取到部分文献时，会说明哪些有全文、哪些只有摘要、哪些没有检出。",
  },
  review: {
    eyebrow: "LITERATURE REVIEW",
    title: "文献综述",
    intro: "围绕研究问题检索所选文献的原文，由模型按研究对象、方法、数据、结果与局限整理成带来源的综述。推断出的研究空白会单独标明。",
    label: "综述要回答的研究问题",
    placeholder: "例如：对比不同研究的方法、数据、结论与局限",
    action: "生成综述",
    empty: "用原文证据建立综述",
    emptyHint: "在文献库勾选文献或选择分类，输入研究问题。综述中的每条事实都标注依据；没有读取到全文的文献会在覆盖范围中列出。",
  },
};
const REVIEW_PRESET = "比较这些论文的研究对象、模型与方法、先验与似然、验证数据、主要结果和作者指出的局限";

const SCOPES: Array<{ id: ScopeKind; label: string }> = [
  { id: "paper", label: "当前文献" },
  { id: "papers", label: "已勾选的文献" },
  { id: "collection", label: "当前分类" },
  { id: "library", label: "全部已索引文献" },
];

function CoveragePanel({
  coverage,
  canChoose,
  onChoose,
  onOpenPaper,
}: {
  coverage: Coverage;
  canChoose: boolean;
  onChoose: (paperId: string) => void;
  onOpenPaper: (paperId: string) => void;
}) {
  return (
    <section className="qa-coverage" aria-label="覆盖范围">
      <h3>
        覆盖范围
        <StatusIndicator
          status={coverage.partial ? "warning" : "success"}
          label={coverage.partial ? "覆盖不完整" : "范围内的文献都读取了全文片段"}
        />
      </h3>
      <p>{coverage.headline}</p>
      {coverage.groups.map((group) => (
        <details key={group.id} open={group.tone === "warn" && group.entries.length <= 6}>
          <summary data-tone={group.tone}>
            {group.label}（{group.entries.length} {coverage.unit}）
          </summary>
          <ul>
            {group.entries.slice(0, 100).map((entry) => (
              <li key={`${entry.paperId}:${entry.attachmentKey || ""}`}>
                <button
                  type="button"
                  className="link-button"
                  title={entry.title}
                  onClick={() => onOpenPaper(entry.paperId)}
                >
                  {entry.title}
                </button>
                <span className="muted">
                  {entry.attachmentLabel ? `${entry.attachmentLabel} · ` : ""}
                  {entry.detail}
                </span>
                {entry.candidates.length > 1 &&
                  (canChoose ? (
                    <Button small onClick={() => onChoose(entry.paperId)}>
                      选择附件
                    </Button>
                  ) : (
                    <span className="muted">在文献详情中设置首选阅读附件后，可按全文读取。</span>
                  ))}
              </li>
            ))}
            {group.entries.length > 100 && (
              <li className="muted">另有 {group.entries.length - 100} {coverage.unit}未列出。</li>
            )}
          </ul>
        </details>
      ))}
      {coverage.notes.map((note) => (
        <p className="muted" key={note}>
          {note}
        </p>
      ))}
      <p className="muted">没有出现在依据中的内容，不能解释为论文没有报告。</p>
    </section>
  );
}

function EvidenceItem({
  item,
  host,
  active,
}: {
  item: ContextItem;
  host: WorkbenchHost;
  active: boolean;
}) {
  const location = evidenceLocation(item);
  return (
    <li id={`qa-evidence-${item.reference}`} className="qa-evidence" data-active={active}>
      <div className="qa-evidence-head">
        <span className="ref-label">{item.reference}</span>
        <button
          type="button"
          className="link-button"
          title={`${item.paperTitle || item.paperId}（打开文献详情）`}
          onClick={() => host.openPaper(item.paperId)}
        >
          {item.paperTitle || item.paperId}
        </button>
        {item.attachmentLabel && <span>{String(item.attachmentLabel)}</span>}
        {item.section && <span title={String(item.section)}>{String(item.section)}</span>}
        <EvidenceLink host={host} item={item} />
        <span className="muted">
          {item.level === "metadata-abstract" ? levelLabel(item.level) : location.statusText}
        </span>
      </div>
      <blockquote>{item.quote}</blockquote>
    </li>
  );
}

/**
 * Questions over one paper, several, a collection or everything indexed. Every answer is
 * shown with the passages it cites, where they are, and how completely the scope was read.
 */
export default function ResearchQA({
  host,
  mode = "answer",
  checkedPaperIds,
  selectedPaper,
  activeAttachment,
  collection,
  includeSubcollections,
  initialQuestion,
  call = coreCall,
}: Props) {
  const [kind, setKind] = useState<ScopeKind>(() =>
    checkedPaperIds.length
      ? "papers"
      : selectedPaper
        ? "paper"
        : collection?.key
          ? "collection"
          : "library",
  );
  const [question, setQuestion] = useState(initialQuestion || "");
  // A review reads more of each paper than a single question needs.
  const [perPaper, setPerPaper] = useState(mode === "review" ? 6 : 4);
  const [budget, setBudget] = useState(mode === "review" ? 48000 : 24000);
  const texts = TEXTS[mode];
  const [chosen, setChosen] = useState<Record<string, string>>({});
  const [stage, setStage] = useState<AskStage>();
  const [running, setRunning] = useState(false);
  const [asked, setAsked] = useState<Asked>();
  const [error, setError] = useState("");
  const [activeLabel, setActiveLabel] = useState("");
  const [saving, setSaving] = useState(false);
  const [savedNote, setSavedNote] = useState("");
  const [view, setView] = useState("question"), [settingsOpen, setSettingsOpen] = useState(false);
  const guard = useRef(latestOnly());

  useEffect(() => {
    const current = guard.current;
    return () => {
      current.cancel();
    };
  }, [host]);
  useEffect(() => {
    if (initialQuestion) setQuestion(initialQuestion);
  }, [initialQuestion]);

  const scopeState = {
    paper: selectedPaper ? { id: selectedPaper.id, title: selectedPaper.title } : undefined,
    attachment: activeAttachment,
    paperIds: checkedPaperIds,
    chosen,
    collection,
    includeSubcollections,
  };
  const built = buildScope(kind, scopeState);
  const scopeHint: Record<ScopeKind, string> = {
    paper: selectedPaper ? selectedPaper.title || selectedPaper.id : "尚未选择文献",
    papers: `${new Set(checkedPaperIds).size} 篇`,
    collection: collection?.key
      ? `${collection.name || collection.key}${includeSubcollections === false ? "" : "（含子分类）"}`
      : "尚未选择分类",
    library: "只包含已建立全文索引的文献",
  };

  /**
   * Asks the question in the form. `retry` repeats a question whose model call failed: the
   * passages belong to that question and that scope, so both are taken from the record and
   * not from the form, which may have been edited since.
   */
  async function ask(retry?: Asked) {
    if (running) return;
    const text = retry ? retry.question : question.trim();
    if (!text) {
      setError("请输入问题。");
      return;
    }
    if (!retry && "problem" in built) {
      setError(built.problem);
      return;
    }
    const target = retry
      ? { scope: retry.scope, label: retry.scopeLabel, paperId: retry.paperId }
      : "problem" in built
        ? undefined
        : {
            scope: built.scope,
            label: built.label,
            paperId: kind === "paper" && selectedPaper ? selectedPaper.id : "",
          };
    if (!target) return;
    const reuse: ContextBundle | undefined = retry?.outcome.bundle;
    setError("");
    const ticket = guard.current.next();
    setRunning(true);
    setSavedNote("");
    try {
      setStage({ step: "retrieving" });
      const bundle = reuse || await call("context.build", { question: text, scope: target.scope, perPaper, maxCharacters: budget }) as ContextBundle;
      if (!guard.current.isCurrent(ticket)) return;
      const coverage = coverageOf(bundle);
      const outcome: Asked["outcome"] = { status: bundle.items.length ? "prepared" : "no-evidence", bundle, coverage, message: bundle.items.length ? "资料已准备。请在 Agent 侧栏讨论并生成回答，完成后可载入结果核对来源。" : "所选范围未取得可用原文或摘要，请查看下方覆盖情况。" };
      setAsked({
        question: text,
        scope: target.scope,
        scopeLabel: target.label,
        paperId: target.paperId,
        answeredAt: new Date().toISOString(),
        outcome,
      });
      setActiveLabel("");
      setView(bundle.items.length ? "result" : "sources");
      if (bundle.items.length) await host.openAgentTask(researchArtifactTask(getWorkspaceIdentity() || "", { module: "research", objectId: `library-${mode}` }, texts.title, { question: text, scope: target.scope, scopeLabel: target.label, paperId: target.paperId, qaTask: mode }, answerPrompt(text, bundle, mode) + "\n在统一侧栏继续讨论、调整结构和完善回答。每轮保留资料引用与覆盖限制。", { question: text, scope: target.scope, context: bundle, contextQuestion: text }));
    } catch (failure) {
      if (guard.current.isCurrent(ticket)) setError(errorText(failure));
    } finally {
      if (guard.current.isCurrent(ticket)) {
        setRunning(false);
        setStage(undefined);
      }
    }
  }
  function stop() {
    guard.current.cancel();
    setRunning(false);
    setStage(undefined);
    host.notice("已停止本次资料检索。");
  }
  async function loadLatestAnswer() {
    const workspaceId = getWorkspaceIdentity(), ticket = guard.current.next(); setError("");
    try {
      const listed = await call("model.runs.list", { module: "research", limit: 40 });
      for (const item of listed.items || []) {
        const response = await call("model.runs.get", { id: item.id });
        const run = response.run as Row, task = run?.request?.contextRecord?.agentTask;
        const bundle = run?.request?.context || task?.context;
        const oldQuestion = bundle?.question || run?.request?.contextQuestion || run?.request?.contextRecord?.question || /(?:^|\n)问题[：:]\s*\n([\s\S]+)$/.exec(run?.request?.prompt || "")?.[1]?.trim();
        const record = task?.contextRecord?.artifact || { question: oldQuestion, scope: bundle?.scope, scopeLabel: texts.title, paperId: bundle?.scope?.kind === "attachment" ? bundle.scope.paperId : "" };
        if (run?.origin?.objectId !== `library-${mode}` && run?.purpose !== texts.title) continue;
        if (run?.workspaceId !== workspaceId || !run?.result?.text || !Array.isArray(bundle?.items) || !record?.question) continue;
        if (getWorkspaceIdentity() !== workspaceId || !guard.current.isCurrent(ticket)) return;
        const result = run.result;
        setAsked({ runId: run.id, question: record.question, scope: record.scope, scopeLabel: record.scopeLabel, paperId: record.paperId || "", answeredAt: run.finishedAt || run.startedAt, outcome: { status: "answered", bundle, coverage: coverageOf(bundle), text: result.text, analysis: analyseAnswer(result.text, bundle), model: result.model || "", route: result.route === "provider" ? "provider" : "agent", truncated: result.truncated === true, elapsedMs: result.elapsedMs || 0, generation: result.generation } });
        setActiveLabel(""); setView("result"); return;
      }
      throw Error("还没有可载入的侧栏回答。请先完成 Agent 讨论，或从下方历史打开原会话。");
    } catch (failure) { if (getWorkspaceIdentity() === workspaceId && guard.current.isCurrent(ticket)) setError(errorText(failure)); }
  }
  async function chooseAttachment(paperId: string) {
    const picked = await host.pickAttachment(paperId, "用于文献库问答");
    if (!picked) return;
    setChosen((current) => ({ ...current, [picked.paperId]: picked.attachmentKey }));
    host.notice("已选择附件。重新提问后将按该附件的全文读取。");
  }
  async function saveNote() {
    if (!asked || asked.outcome.status !== "answered" || saving) return;
    setSaving(true);
    try {
      const { outcome } = asked;
      const id = await saveAnswerNote(
        call,
        {
          task: mode,
          question: asked.question,
          scopeLabel: asked.scopeLabel,
          text: outcome.text,
          bundle: outcome.bundle,
          model: outcome.model,
          route: outcome.route,
          truncated: outcome.truncated,
          generation: outcome.generation,
          answeredAt: asked.answeredAt,
        },
        asked.paperId,
      );
      setSavedNote(id);
      host.notice("已保存为带来源的笔记。");
      host.openNote(id);
    } catch (failure) {
      host.error("保存笔记：" + errorText(failure));
    } finally {
      setSaving(false);
    }
  }

  const outcome = asked?.outcome;
  const answered = outcome?.status === "answered" ? outcome : undefined;
  const rendered = useMemo(
    () => (answered ? renderAnswer(answered.text, answered.bundle) : undefined),
    [answered],
  );
  const items = (outcome?.bundle.items || []) as ContextItem[];
  const citedLabels = new Set((answered?.analysis.cited || []).map((item) => item.reference));
  const uncitedItems = items.filter((item) => !citedLabels.has(item.reference));
  const citeState = (label: string): CiteState => {
    const item = items.find((entry) => entry.reference === label);
    if (!item) return "unknown";
    if (item.level === "metadata-abstract") return "abstract";
    return evidenceLocation(item).linkable ? "known" : "unlinked";
  };
  function showEvidence(label: string) {
    setActiveLabel(label);
    setView("sources");
    requestAnimationFrame(() =>
      document.getElementById(`qa-evidence-${label}`)?.scrollIntoView({ block: "nearest" }),
    );
  }
  const stageText =
    stage?.step === "answering"
      ? `已取得 ${stage.passages} 段原文（${stage.sources} 篇文献），正在等待模型回答…`
      : "正在检索原文…";

  return (
    <div className="section research-qa">
      <div className="workspace-heading">
        <div className="toolbar">
          <h2 className={mode === "review" ? "sr-only" : undefined}>{texts.title}</h2><HelpTip label={texts.title}>{texts.intro}</HelpTip>
        </div>
      </div>

      <Tabs label={texts.title + "页面"} active={view} onChange={setView} items={[{ id: "question", label: "研究问题" }, { id: "result", label: "成果" }, { id: "sources", label: "依据与覆盖" }, { id: "review", label: "审核与历史" }]} />
      <div className="qa-form" hidden={view !== "question"}>
        <label className="qa-scope-select">资料范围<select aria-label="文献研究资料范围" value={kind} disabled={running} onChange={event => setKind(event.target.value as ScopeKind)}>{SCOPES.map(scope => <option key={scope.id} value={scope.id}>{scope.label}</option>)}</select><span className="muted">{scopeHint[kind]}</span></label>
        <label htmlFor="research-qa-question">{texts.label}</label>
        <input
          id="research-qa-question"
          value={question}
          disabled={running}
          onChange={(event) => setQuestion(event.target.value)}
          placeholder={texts.placeholder}
        />
        {mode === "review" && !question.trim() && (
          <Button small variant="ghost" disabled={running} onClick={() => setQuestion(REVIEW_PRESET)}>
            使用比较模板：{REVIEW_PRESET}
          </Button>
        )}
        {settingsOpen && <Dialog title="文献检索设置" onClose={() => setSettingsOpen(false)}>
          <div className="qa-settings">
            <label>
              每篇文献最多读取的片段数
              <select
                value={perPaper}
                disabled={running}
                onChange={(event) => setPerPaper(Number(event.target.value))}
              >
                {[2, 4, 6, 8].map((n) => (
                  <option key={n} value={n}>
                    {n} 段
                  </option>
                ))}
              </select>
            </label>
            <label>
              交给模型的原文总量上限
              <select
                value={budget}
                disabled={running}
                onChange={(event) => setBudget(Number(event.target.value))}
              >
                {[12000, 24000, 48000, 96000].map((n) => (
                  <option key={n} value={n}>
                    约 {n / 1000} 千字符
                  </option>
                ))}
              </select>
            </label>
          </div>
          <p className="muted">
            检索是词面匹配：问题中的英文词，以及常见中文术语对应的英文词。超出上限的片段不会交给模型，并在覆盖范围中列出。
          </p>
        </Dialog>}
        <div className="toolbar">
          <Button
            variant="primary"
            icon="search"
            disabled={running || !question.trim() || "problem" in built}
            onClick={() => void ask()}
          >
            {running ? "正在检索" : mode === "review" ? "使用 Agent 整理综述" : "在 Agent 侧栏提问"}
          </Button>
          {running && (
            <Button icon="stop" onClick={stop}>
              停止
            </Button>
          )}
          <ActionMenu label="研究更多操作" iconOnly disabled={running} actions={[{ id: "settings", label: "检索设置", icon: "settings", run: () => setSettingsOpen(true) }, { id: "latest", label: "载入最新回答并核对来源", icon: "refresh", run: () => void loadLatestAnswer() }]} />
          {"problem" in built && <span>{built.problem}</span>}
        </div>
      </div>
      <section hidden={view !== "review"}><AgentObjectReview host={host} origin={{ module: "research", objectId: `library-${mode}` }} disabled={running || saving} /></section>
      {view === "result" && <div className="toolbar"><Button disabled={running} onClick={() => void loadLatestAnswer()}>载入最新成果并核对来源</Button>{!answered && <Button onClick={() => setView("question")}>返回研究问题</Button>}</div>}

      {error && <ErrorState message={error} />}
      {running && (
        <div className="qa-progress" role="status">
          <Progress label={stageText} />
          <p className="muted">{stageText}</p>
        </div>
      )}

      {!asked && !running && !error && view !== "review" && (
        <EmptyState
          icon="review"
          title={texts.empty}
          description={texts.emptyHint}
        />
      )}

      {asked && outcome && (
        <div className="qa-result" hidden={!["result", "sources"].includes(view)}>
          <div className="qa-asked">
            <strong title={asked.question}>{asked.question}</strong>
            <span className="muted">
              {asked.scopeLabel} · {new Date(asked.answeredAt).toLocaleString("zh-CN")}
              {answered
                ? ` · ${answered.model || "模型未报告名称"}（${answered.route === "agent" ? "Agent 会话" : "API 服务"}）`
                : ""}
            </span>
          </div>

          {(outcome.status === "no-evidence" || outcome.status === "prepared") && (
            <p className="coverage-warning">
              <Icon name="warning" size={15} />
              {outcome.message}
            </p>
          )}
          {outcome.status === "model-failed" && (
            <div className="error-state" role="alert">
              <h3>
                <Icon name="warning" size={16} /> 模型没有给出回答
              </h3>
              <p>{outcome.failure.message}</p>
              <p className="muted">已检索到的原文保留在下方。可以更换模型后重试，不需要重新检索。</p>
              <Button small icon="refresh" disabled={running} onClick={() => void ask(asked)}>
                用已检索的原文重试
              </Button>
            </div>
          )}

          {answered && rendered && (
            <section hidden={view !== "result"} className="qa-answer" aria-label="回答">
              <div className="qa-answer-body">
                <AnswerMarkdown
                  text={rendered.markdown}
                  onLink={host.openLink}
                  onCite={showEvidence}
                  citeState={citeState}
                  activeLabel={activeLabel}
                />
              </div>
              <GenerationRecord audit={answered.generation} />
              <ul className="qa-cautions">
                {answered.truncated && <li>回答在达到输出长度上限时中断，内容不完整。</li>}
                {answered.analysis.unknownLabels.length > 0 && (
                  <li>
                    回答引用了没有提供给模型的依据标识（{answered.analysis.unknownLabels.join("、")}
                    ），这些引用无法核对。
                  </li>
                )}
                {answered.analysis.uncitedClaims > 0 && (
                  <li>有 {answered.analysis.uncitedClaims} 段内容没有标注依据，请谨慎采用。</li>
                )}
                {answered.analysis.abstractLabels.length > 0 && (
                  <li>
                    {answered.analysis.abstractLabels.join("、")} 只是摘要；依据它们的内容不代表全文。
                  </li>
                )}
                {rendered.removedLinks > 0 && (
                  <li>已停用回答中 {rendered.removedLinks} 个未经核验的页码链接。</li>
                )}
              </ul>
              <div className="toolbar">
                <Button icon="save" disabled={saving} onClick={() => void saveNote()}>
                  {saving ? "正在保存…" : "保存为带来源的笔记"}
                </Button>
                {savedNote && (
                  <Button variant="ghost" onClick={() => host.openNote(savedNote)}>
                    打开已保存的笔记
                  </Button>
                )}
                <Button
                  icon="agent"
                  onClick={() => asked.runId ? void host.openAgentTaskRun(asked.runId).catch(failure => setError(errorText(failure))) : void ask(asked)}
                >
                  在 Agent 面板继续追问
                </Button>
              </div>
            </section>
          )}

          {items.length > 0 && (
            <section hidden={view !== "sources"} className="qa-sources" aria-label="依据">
              <h3>
                依据
                <span className="muted">
                  {answered
                    ? `回答引用了 ${answered.analysis.cited.length} / ${items.length} 段`
                    : `已检索到 ${items.length} 段`}
                </span>
              </h3>
              <ul>
                {(answered ? answered.analysis.cited : items).map((item) => (
                  <EvidenceItem
                    key={item.reference}
                    item={item}
                    host={host}
                    active={activeLabel === item.reference}
                  />
                ))}
              </ul>
              {answered && uncitedItems.length > 0 && (
                <details>
                  <summary>交给模型但没有被引用的片段（{uncitedItems.length}）</summary>
                  <ul>
                    {uncitedItems.map((item) => (
                      <EvidenceItem
                        key={item.reference}
                        item={item}
                        host={host}
                        active={activeLabel === item.reference}
                      />
                    ))}
                  </ul>
                </details>
              )}
            </section>
          )}

          <div hidden={view !== "sources"}><CoveragePanel
            coverage={outcome.coverage}
            canChoose={asked.scope.kind === "papers"}
            onChoose={(paperId) => void chooseAttachment(paperId)}
            onOpenPaper={host.openPaper}
          /></div>
        </div>
      )}
    </div>
  );
}

export type { Props as ResearchQAProps };
