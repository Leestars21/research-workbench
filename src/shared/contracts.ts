/**
 * Contracts between the workbench shell (`src/app/App.tsx`) and the feature modules.
 *
 * The shell owns navigation, tabs, the reader and the agent session. A feature view receives
 * one `WorkbenchHost` and asks it for anything that crosses a module boundary: opening a
 * paper or an attachment, letting the user choose an attachment, asking a model. Feature
 * modules never import each other; they meet here.
 *
 * No React and no Tauri imports: tests import this file directly.
 */
import type { Row } from "./api.ts";
import type { BusinessRequestFields, BusinessResultFields } from "./business-contracts.ts";

/** A paper and one of its attachments are separate identities; a PDF is always both. */
export type AttachmentRef = { paperId: string; attachmentKey: string };
export type NoteReaderTarget = { source: "workbench" | "zotero"; noteId?: string; noteKey?: string; paperId?: string };

/** Immutable identity of the source a request actually used. Paths only locate files. */
export type SourceSnapshot = Row & {
  workspaceId: string;
  libraryIdentity: string;
  libraryScope: string;
  paperId: string;
  itemKey: string;
  attachmentKey: string;
  path?: string;
  contentSha256: string;
  contentStatus: "current" | "replaced" | "deleted" | "unavailable" | "unverified";
  extractionMethod?: string;
  extractionVersion?: string;
  extractionFingerprint?: string;
  checkedAt: string;
};

export type GenerationConfig = {
  /** null explicitly chooses the current backend default and clears saved overrides. */
  model?: string | null;
  reasoningEffort?: string | null;
  timeoutSeconds?: number;
  temperature?: number;
  maxTokens?: number;
};

export type GenerationAudit = {
  requested: GenerationConfig;
  sent: GenerationConfig;
  confirmed: {
    model: string | null;
    reasoningEffort: string | null;
    temperature: number | null;
    maxTokens: number | null;
  };
  configurationSource: string;
  capabilitySource: string;
};

export type ReadingAttemptStatus =
  | "draft" | "generating" | "completed" | "failed"
  | "cancelled" | "interrupted" | "superseded";

export type ReadingSession = Row & {
  id: string;
  title: string;
  revision: number;
  draft: string;
  providerThreadId: string;
  noteId: string;
  sources: SourceSnapshot[];
  updatedAt: string;
};

export type ReadingAttempt = Row & {
  id: string;
  sessionId: string;
  messageId: string;
  status: ReadingAttemptStatus;
  text: string;
  sequence: number;
  context: Row;
  generation?: GenerationAudit;
};

/* ------------------------------------------------------------------ literature context */

/** What the agent may read for a question. Mirrors the `scope` of Core `context.build`. */
export type ContextScope =
  /** Only the passage the user selected in the reader; nothing is retrieved. */
  | { kind: "selection" }
  | { kind: "attachment"; paperId: string; attachmentKey: string }
  /** A paper id alone lets Core use the preferred or only PDF; otherwise it degrades to the abstract. */
  | { kind: "papers"; items: Array<string | AttachmentRef> }
  | { kind: "collection"; collectionKey: string; includeSubcollections?: boolean }
  /** Every paper that already has a full-text index. Unindexed papers are out of scope. */
  | { kind: "library" };

/** How a source was read. An abstract is never presented as full text. */
export type ContextLevel =
  | "fulltext-mineru"
  | "fulltext-pdf-text"
  | "metadata-abstract"
  /** What the user selected in the reader: listed as a source of its own, never retrieved. */
  | "user-selection"
  | "excluded"
  | "none";

/** One passage handed to the model. `reference` (S1, E1, E2 ...) is what answers cite. */
export type ContextItem = Row & {
  reference: string;
  paperId: string;
  paperTitle?: string;
  attachmentKey: string | null;
  quote: string;
  /** Physical PDF page, or null. Only a link target when `pageLinkable` is true. */
  page: number | null;
  parserPage?: number | null;
  pageStatus: string;
  pageLinkable: boolean;
  section?: string;
  level?: ContextLevel;
};

/** One paper/attachment considered for the context, including those that contributed nothing. */
export type ContextSource = Row & {
  paperId: string;
  title?: string;
  attachmentKey: string | null;
  attachmentLabel?: string;
  level: ContextLevel;
  /** Why the source is at this level, in user terms (for example why only the abstract). */
  reason?: string;
  /** `lexical-bm25`, `structure-fallback`, ... */
  retrieval?: string;
  included?: number;
  /** PDFs the user could choose between when no attachment was decided. */
  candidates?: Row[];
};

/** Result of Core `context.build`. Passed unchanged as the `context` of an agent turn. */
export type ContextBundle = Row & {
  items: ContextItem[];
  sources: ContextSource[];
  coverage: Row;
  omitted: Row[];
  warnings: Row[];
  characters: number;
  maxCharacters: number;
  /** True when some source had no full text, nothing was found in it, or the budget cut it. */
  partialCoverage: boolean;
  notice?: string;
};

export type ProjectSourceKind = "project-metadata" | "paper" | "note" | "discussion" | "user-file";
export type ProjectKnowledgeScope = {
  kind: "project";
  projectId: string;
  mode: "auto" | "all" | "selected" | "papers" | "notes";
  selected?: { paperIds: string[]; noteIds: string[]; sessionIds: string[]; messageIds: string[]; fileIds: string[]; projectFieldIds?: string[] };
};
export type ProjectContextBundle = Row & {
  bundleKind: "project";
  version: 1;
  projectId: string;
  question: string;
  scope: ProjectKnowledgeScope;
  items: Array<Row & { reference: string; sourceKind: ProjectSourceKind; sourceKey: string; quote: string; page: number | null; pageLinkable: boolean }>;
  sources: Array<Row & { sourceKind: ProjectSourceKind; sourceKey: string; title: string }>;
  snapshot: Row;
  stats: Row;
  warnings: Row[];
};

/** A question for the agent panel. The shell fills the panel and, if `send`, submits it. */
export type AgentAsk = {
  scope: ContextScope;
  question?: string;
  /** A reader selection that should lead the context. */
  selection?: Row;
  send?: boolean;
};

/** A frozen, serializable business task carried by the existing saved reading session. */
export type AgentTaskParser = "note" | "project" | "skill" | "template" | "research-role" | "automation-task" | "research-graph";
/** Executing a Skill uses its exact package; discussion and editing do not carry this grant. */
export type SkillExecutionBinding = { id: string; revision: number; treeHash: string };
export type AgentTaskContext = BusinessRequestFields & {
  formatVersion: 1;
  workspaceId: string;
  origin: ModelRunOrigin;
  title: string;
  intent: "discuss" | "update" | "create";
  sourceVersion: string;
  skillExecution?: SkillExecutionBinding;
  instructions: string;
  question?: string;
  target?: Row;
  parser?: AgentTaskParser;
  context?: Row;
  contextQuestion?: string;
  contextRecord?: Row;
  scope?: ContextScope | ProjectKnowledgeScope;
  cwd?: string;
};

/* ------------------------------------------------------------------------ model access */

/**
 * Where a generation runs. `agent` is the connected Codex / ACP session (subscription or
 * existing-cli, as the user connected it). `provider` is an API service the user configured
 * under Settings; it spends that service's quota and is never chosen implicitly.
 * A ChatGPT subscription is not API quota: the two routes are never substituted for each other.
 */
export type ModelRoute =
  | { kind: "agent"; agentKind?: AgentKind; adapter?: AgentAdapter; backendInstance?: string }
  | { kind: "provider"; providerId: string; model?: string }
  | { kind: "native"; providerId: string; model: string; revision: string; configurationFingerprint: string; protocol?: string };

export type ModelRouteOption = {
  route: ModelRoute;
  label: string;
  /** Model name or connection mode, for display. */
  detail: string;
  ready: boolean;
  /** Why it cannot be used right now, in user terms. */
  reason?: string;
  /** What using this route costs, shown before the user confirms a run. */
  costNote: string;
  /** Provider routes need the user's confirmation for each task (see `costConfirmed`). */
  needsCostConfirmation: boolean;
  agentKind?: AgentKind;
  adapter?: AgentAdapter;
  backendInstance?: string;
  /** Capabilities reported by the selected connection, never guessed from a model name. */
  models?: Row[];
  defaultModel?: string;
  generationCapabilities?: Row;
};

export type AgentKind = "codex" | "claude-code";
export type AgentAdapter = "app-server" | "acp" | "claude-cli";
export type SessionRetention = "retained" | "temporary";

/** A real provider conversation, distinct from the workbench's local saved history. */
export type ModelConversation = {
  adapter: AgentAdapter;
  /** Legacy app-server / ACP records belong to Codex when this field is absent. */
  agentKind?: AgentKind;
  backendInstance?: string;
  threadId: string;
  /** The policy requested when this conversation was created. */
  retention: SessionRetention;
  /** Only confirmed provider metadata determines the actual retention; null stays unknown. */
  confirmedRetention: SessionRetention | null;
  ephemeral?: boolean | null;
  codexHome?: string;
  connectionDefaultCwd?: string;
  requestedCwd?: string;
  cwd?: string;
  cwdConfirmed?: boolean;
  cwdSource?: string;
  title?: string;
  requestedTitle?: string;
  titleConfirmed?: boolean;
  titleError?: string;
  resumeConfirmed?: boolean;
  identityConfirmed?: boolean;
};

export type ModelOriginModule = "agent" | "library" | "reader" | "notes" | "projects" | "skills" | "templates" | "summaries" | "journal-club" | "research" | "automation" | "discovery";
export type ModelRunOrigin = { module: ModelOriginModule; objectId?: string; projectId?: string; cwd?: string };
export type ModelRunSaveSource = "mount" | "retry-button" | "recheck-button" | "other";
export type ModelRunSaveOptions = { executionEndedConfirmed?: boolean; source?: ModelRunSaveSource; invocationId?: string };
export type ModelRunSaveObservation = {
  event: "retry-triggered" | "retry-ended" | "run-attempt-started" | "run-attempt-ended" | "save-started" | "save-ended" | "save-joined" | "save-conflict";
  source: ModelRunSaveSource;
  invocationId?: string;
  observerId?: string;
  sequence?: number;
  workspaceRef?: string;
  runRef?: string;
  attemptId?: string;
  saveSource?: ModelRunSaveSource;
  disposition?: "owner" | "joined" | "conflict";
  outcome?: "saved" | "pending" | "resolved" | "rejected";
};
export type ModelRunPersistence = {
  status: "saved" | "pending";
  workspaceId: string;
  revision?: number;
  /** A pending packet survived a write to this workspace's local save queue. */
  durable: boolean;
  error?: string;
  proposalError?: string;
};

export type ModelRequest = BusinessRequestFields & {
  route: ModelRoute;
  origin?: ModelRunOrigin;
  skillExecution?: SkillExecutionBinding;
  /** New tasks may choose a directory; resumed tasks retain their original directory. */
  cwd?: string;
  /** Directory intent is independent from a provider conversation that does not exist yet. */
  cwdAudit?: { requestedCwd: string; cwd: string; cwdConfirmed: boolean; cwdSource: string };
  /** Short label shown in the agent panel and in run records, e.g. "AI 总结 · 方法与模型". */
  purpose: string;
  /** Instructions and question. */
  prompt: string;
  /** The actual instruction shown in a visible business conversation. */
  userQuestion?: string;
  /** Evidence for the model: a `ContextBundle` or a compatible object. Never free text. */
  context?: Row;
  /** Query used to retrieve a project bundle; rechecked before model dispatch. */
  contextQuestion?: string;
  contextRecord?: Row;
  /** Core captures the target's original version before inference. */
  target?: Row;
  /** Runtime-only proposal parser; this function is never persisted as a request. */
  parseProposal?: (result: ModelResult) => Row;
  /** Caller-chosen id. Pass the same id to `cancel`. */
  requestId?: string;
  /**
   * Agent route only. `fresh` (default): the request neither sees nor extends the user's
   * chat, so batch work does not fill the conversation. `current`: continue the user's chat.
   */
  conversation?: "fresh" | "current";
  /** Isolated agent task. Later retained steps resume this actual provider id. */
  taskSession?: { adapter?: AgentAdapter; agentKind?: AgentKind; backendInstance?: string; threadId?: string; retention?: SessionRetention; title?: string; connectionDefaultCwd?: string; requestedCwd?: string; cwd?: string; cwdConfirmed?: boolean; cwdSource?: string };
  /**
   * Provider route only: the user confirmed, for this task, that it may spend the quota of
   * this API service. Set it from a confirmation the user actually gave; never default it.
   */
  costConfirmed?: boolean;
  model?: string | null;
  reasoningEffort?: string | null;
  /** Frozen role defaults for this task; explicit request choices remain highest priority. */
  roleGeneration?: GenerationConfig;
  /** The runner resolved these settings once for a task; later steps use that snapshot. */
  generationPrepared?: boolean;
  /** Guards a prepared task against being sent after the user changes workspace. */
  preparedWorkspaceId?: string;
  generationSelection?: GenerationConfig;
  timeoutSeconds?: number;
  configurationSource?: string;
  temperature?: number;
  maxTokens?: number;
};

export type ModelResult = BusinessResultFields & {
  runId?: string;
  /** Observations from the real execution, with each tool-loop turn kept separately. */
  activity?: Row;
  persistence?: ModelRunPersistence;
  proposalError?: string;
  text: string;
  route: "agent" | "provider" | "native";
  nativeReceipt?: Row;
  /** Model that answered, as reported by the route; "" when the route does not say. */
  model: string;
  providerId?: string;
  /** The answer stopped at an output limit and must not be presented as complete. */
  truncated: boolean;
  usage?: { promptTokens?: number; completionTokens?: number; totalTokens?: number } | null;
  elapsedMs: number;
  generation?: GenerationAudit;
  conversation?: ModelConversation;
  /** Counts and references from the serializer that built the actual outbound prompt. */
  evidenceReceipt?: Row;
};

export type ModelFailure =
  | "cancelled"
  | "not-ready"
  | "busy"
  | "needs-confirmation"
  | "auth"
  | "quota"
  | "config"
  | "service"
  | "timeout"
  | "network"
  | "unknown";

/** Every rejected `ModelRunner.run` is one of these. */
export class ModelError extends Error {
  /** A failed or cancelled request can still have created a real provider conversation. */
  conversation?: ModelConversation;
  activity?: Row;
  runId?: string;
  persistence?: ModelRunPersistence;
  category: ModelFailure;
  /** Whether running the same request again later can reasonably succeed. */
  retryable: boolean;
  constructor(category: ModelFailure, message: string, retryable = false) {
    super(message);
    this.name = "ModelError";
    this.category = category;
    this.retryable = retryable;
  }
}
export function isModelError(value: unknown): value is ModelError {
  return value instanceof ModelError;
}

export type ModelRunner = {
  /** Routes that exist right now, ready or not. Ask again before each run; state changes. */
  routes(): Promise<ModelRouteOption[]>;
  /** Freezes the backend and generation preferences without starting inference. */
  prepare?(request: ModelRequest): Promise<ModelRequest>;
  /** One generation. One agent turn runs at a time; a busy agent rejects with `busy`. */
  run(request: ModelRequest): Promise<ModelResult>;
  /** Asks the running request with this id to stop. The pending `run` rejects with `cancelled`. */
  cancel(requestId: string): Promise<void>;
  /** Replays only pending database saves, with no model inference. */
  retrySave?(runId?: string, options?: ModelRunSaveOptions): Promise<ModelRunPersistence[]>;
  pendingSaves?(): Promise<Row[]>;
  getActivity?(requestId: string): Row | undefined;
  subscribeActivity?(listener: (requestId: string) => void): () => void;
  recordActivity?(requestId: string, activity: Row): void;
  /** Preparation shares the eventual request identity without registering or sending a model. */
  beginPreparation?(requestId: string, selected?: Row): void;
  failPreparation?(requestId: string, error: Row): Row | undefined;
};

/* ---------------------------------------------------------------------------- settings */

export const settingsCategoryIds = [
  "general",
  "appearance",
  "navigation",
  "library",
  "pdf",
  "translate",
  "models",
  "journals",
  "summaryTemplates",
  "mineru",
  "discovery",
  "automation",
  "diagnostics",
  "workingDirectories",
  "dataStorage",
  "about",
] as const;
export type SettingsCategory = (typeof settingsCategoryIds)[number];

/* -------------------------------------------------------------------------------- host */

/** Papers (optionally with a decided attachment) or a collection to summarise. */
export type SummaryTarget = {
  commandInvocation?: import("../features/commands/command-registry.ts").CommandInvocation;
  /** Optional preselection only; generation still uses the normal template review flow. */
  templateId?: string;
  researchQuestion?: string;
  papers?: Array<string | AttachmentRef>;
  collectionKey?: string;
  includeSubcollections?: boolean;
};

/**
 * What the shell offers every feature view. All navigation is by identity (ids and keys);
 * the shell resolves them. Methods never throw for a missing paper or attachment: the shell
 * reports the problem itself.
 *
 * The object is stable for the lifetime of the workspace, so it is safe in effect
 * dependencies. State a view needs from the shell (checked papers, the current collection,
 * the active attachment) arrives as ordinary props, not through the host.
 */
export type WorkbenchHost = {
  /** Transient confirmation in the status area. */
  notice(message: string): void;
  /** Error banner. Pass the user-facing Chinese text Core returned. */
  error(message: string): void;
  /** Opens paper details, never a PDF by itself. The shell returns completion; synchronous hosts remain compatible. */
  openPaper: ((paperId: string) => void) | ((paperId: string) => Promise<boolean>);
  /** Opens exactly this attachment in the reader, optionally at a page and passage. */
  openAttachment(ref: AttachmentRef, target?: { page?: number; quote?: string; sourceSnapshot?: Row }): void;
  /**
   * Lets the user choose one PDF of a paper. Resolves at once when the paper has a preferred
   * or a single usable PDF, otherwise shows the chooser. `null` when the user cancels or
   * the paper has no usable PDF. `purpose` is shown in the chooser, e.g. "用于询问 Agent".
   */
  pickAttachment(paperId: string, purpose: string): Promise<AttachmentRef | null>;
  /** Opens a workbench Markdown note in the editor. */
  openNote(noteId: string): void;
  /** Opens a note for independent reading; source Zotero notes remain read-only. */
  openNoteReader?(target: NoteReaderTarget): void;
  openNoteTab?(target: NoteReaderTarget): void;
  /** Opens the local recoverable-delete confirmation; never changes Zotero source notes. */
  deleteNote?(noteId: string): void;
  /** Opens the workbench note of a paper for editing; starts an unsaved draft when it has none. */
  openPaperNote(paperId: string): void;
  /** Follows an `rwb://` link or opens an external URL in the system browser. */
  openLink(href: string): void;
  /** Hands a question and its scope to the agent panel. */
  askAgent(ask: AgentAsk): void;
  /** Opens a frozen business task without running a model or applying changes. */
  openAgentTask(task: AgentTaskContext): Promise<void>;
  /** Restores a saved result and its original task/session; never reruns inference. */
  openAgentTaskRun(runId: string): Promise<void>;
  /** Opens the AI summary view for these papers or this collection. */
  openSummary(target: SummaryTarget): void;
  openSummaryConversation?(runId: string): void;
  /** Opens the evidence view for these papers. */
  openEvidence(paperIds: string[]): void;
  /** Opens the citation view centred on a paper. */
  openCitations(paperId: string): void;
  /** Opens the settings centre at a category. */
  openSettings(category: SettingsCategory): void;
  models: ModelRunner;
};

/* ------------------------------------------------------------------------------- async */

/**
 * Keeps a view from showing the answer to a question it no longer asks. Take a ticket before
 * each request and apply the result only while the ticket is still current: switching paper,
 * attachment or workspace must not let an older response overwrite the newer view.
 */
export function latestOnly() {
  let current = 0;
  return {
    next(): number {
      current += 1;
      return current;
    },
    isCurrent(ticket: number): boolean {
      return ticket === current;
    },
    /** Invalidates every outstanding ticket, e.g. when the view unmounts. */
    cancel(): void {
      current += 1;
    },
  };
}
