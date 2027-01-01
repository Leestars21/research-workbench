import { useFeedbackState } from "../shared/use-feedback-state";
import { lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { emitTo, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { WebviewWindow, getAllWebviewWindows } from "@tauri-apps/api/webviewWindow";
import { invoke } from "@tauri-apps/api/core";
import { open, save, confirm as confirmNative } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import "../features/library/library.css";
import "./experience-040.css";
import "./experience-045.css";
import { ActionMenu, ToggleRow } from "../shared/ui/WorkbenchControls";
import UnifiedAgentComposer from "../features/agents/UnifiedAgentComposer";
import { measureContextInput, serializedMaterialText } from "../shared/context-meter";
import {
  call,
  callInWorkspace,
  entries,
  errorText,
  paperTitle,
  paperId,
  setWorkspaceIdentity,
  getWorkspaceIdentity,
  Row,
} from "../shared/api";
import type { Selection } from "../features/reader/Reader";
import ReadingMenu from "../features/reader/ReadingMenu";
import { Markdown } from "../features/notes/Markdown";
import { agentMessageProposalDisplay, agentProposalDisplay } from "../features/agents/agent-proposal-display";
import { Notice } from "../shared/Notice";
import { ActionFeedback, NotificationStack, publishWorkspaceFeedback } from "../shared/ActionFeedback";
import { installFeedbackCapture } from "../shared/feedback-origin";
const Reader = lazy(() => import("../features/reader/Reader"));
const NoteEditor = lazy(() => import("../features/notes/NoteEditor"));
const NoteTab = lazy(() => import("../features/notes/NoteTab"));
import LocalTrashDialog, { type TrashPurgeOperation, type TrashPurgePreview } from "../features/notes/LocalTrashDialog";
import { openNoteReader } from "../features/notes/note-window";
import { loadNoteDocument } from "../features/notes/note-reader-state";
import { isLocalNoteTab, isNoteReadingTab, noteTabId, noteTabTarget } from "../shared/note-tabs";
import { checkedNoteWindowEvent, closeNoteWindows, noteWindowLabel, type NoteWindowState } from "./note-window-shell";
const ManagedSessionNote = lazy(() => import("../features/notes/ManagedSessionNote"));
const AgentZoteroWriteDialog = lazy(() => import("../features/agents/AgentZoteroWriteDialog").then(module => ({ default: module.AgentZoteroWriteDialog })));
const NoteSyncPanel = lazy(() => import("../features/notes/NoteSyncPanel"));
const LocalLibraryPanel = lazy(() => import("../features/library/LocalLibraryPanel"));
const CaptureImportDialog = lazy(() => import("../features/library/CaptureImportDialog"));
const PaperDetail = lazy(() => import("../features/library/PaperDetail"));
const LibraryTable = lazy(() => import("../features/library/LibraryTable"));
import { libraryDisplayMode, libraryDisplayModeKey, libraryTablePreferences, libraryTablePreferencesKey, libraryPageSize, type LibraryTablePreferences } from "../features/library/table-model";
const ResearchQA = lazy(() => import("../features/research/ResearchQA"));
const EvidenceMatrix = lazy(() => import("../features/research/EvidenceMatrix"));
const ResearchGraph = lazy(() => import("../features/research/ResearchGraph"));
const SummaryWorkspace = lazy(
  () => import("../features/summaries/SummaryWorkspace"),
);
const TranslateSettings = lazy(
  () => import("../features/translate/TranslateSettings"),
);
const SummaryTemplatesPanel = lazy(
  () => import("../features/summaries/SummaryTemplatesPanel"),
);
import AttachmentPicker from "../features/library/AttachmentPicker";
import {
  createAttachmentPicker,
  type PickerRequest,
} from "../features/library/attachment-picker";
import {
  paperLink,
  paperTabId,
  parsePaperLink,
  pdfTabId,
  pdfTabTitle,
  tabForLink,
} from "../shared/attachments";
import type {
  AgentAsk,
  AgentTaskContext,
  AttachmentRef,
  ContextScope,
  ContextBundle,
  ProjectKnowledgeScope,
  SettingsCategory,
  SummaryTarget,
  WorkbenchHost,
  GenerationConfig,
  ModelRunOrigin,
  ModelRequest,
  ReadingAttemptStatus,
  NoteReaderTarget,
} from "../shared/contracts";
import { contextSnapshots, verifySourceSnapshots, verifyModelSourceSnapshots, snapshotForAttachment, verifyPaperSourceLink, readerSourceNeedsReload } from "../shared/source-version";
import { createReadingStore, type ReadingSaveState } from "./reading-store";
import { activateDraftOwner, agentDraftOwner, agentDraftOwnerKey, readingSessionDraftOwner, readingSessionMatchesOwner, type AgentDraftOwner } from "./agent-draft-owner";
import { historyWindow } from "./reading-history";
import { continuationHistory, continuationNavigationText } from "./reading-continuation";
import ReadingContinuationPanel from "../features/agents/ReadingContinuationPanel";
import { needsFreshReadingContext, restoreReadingProvider } from "./reading-provider";
import { attachmentForSessionNote } from "./reading-context";
import { readingHistoryTitles, readingPaperMismatch, readingResumeClue, readingSessionPaperId, researchNoteForPaper, sessionForNote, sessionReadingInput, visibleSessionNote, workspaceReadingSessionMatches, type ReadingResumeClue } from "./reading-workflow";
import { appendSessionHumanContent } from "../features/notes/session-human-content";
import { InlineReadingThought } from "../features/notes/InlineReadingThought";
import { defaultLayoutView, layoutMode, resolvePaneWidths, restoreCurrentLayoutView, restoreLayoutViews, type LayoutView, type LayoutViews } from "./workspace-layout";
import { createSourceSyncController } from "./source-sync";
import type { ReadingDraftBackup } from "./reading-draft";
import { reasoningChoices, resolveGeneration, concreteGeneration, agentFunctionGenerationOverrides, agentGenerationPreferencesKey, setAgentFunctionGenerationOverride, generationRequestSnapshot, consumeGenerationRequest, generationRequestLabel } from "../features/settings/generation-model";
import AgentModelChoice from "../features/agents/AgentModelChoice";
import NativeAgentChoice from "../features/agents/NativeAgentChoice";
import { createModelRunner, agentRouteOption } from "./model-runner";
import { executionDirectoryFeature, resolveWorkingDirectory } from "../shared/working-directory";
import SettingsNavigation from "../features/settings/SettingsNavigation";
import { createAgentConnectionService } from "./agent-connection-service";
import { createAgentModelDirectory, type ModelDirectoryStatus } from "./agent-model-directory";
import { agentRouteConfirmation, assertAgentRouteConfirmed, createAgentRouteConfirmationService, type AgentRouteScope } from "./agent-route-confirmation";
import { createModelRunStore } from "./model-run-store";
import type { ModelRunSaveOptions, ModelRunSaveObservation, ModelRunSaveSource } from "../shared/contracts";
import { createAgentSession, type AgentTurnHost } from "./agent-session";
import { agentConversation, agentTurnResult, newAgentSessionArgs } from "./agent-session";
import JournalClubWorkspace from "../features/journal-club/JournalClubWorkspace";
import { journalRefreshResult } from "../features/journals/journal-refresh";
import { agentKind, agentName, agentResumeArgs, readingProviderIdentity, sameAgentBackend } from "./agent-identity";
import { selectedAgentKind, connectionPreferences, retentionPreference } from "./agent-settings";
import { journalClubDeck } from "../shared/exporters";
import { journalClubDeckFromPlan } from "../features/journal-club/journal-club-deck";
import { assertJournalClubExportPayloadCurrent } from "../features/journal-club/journal-club-export";
import ApprovalCard from "../features/agents/ApprovalCard";
import { AgentOperationGate, reduceAgentEvent, isAgentRetry, retryVisible, unscopedAgentFailure, type AgentOperation } from "../features/agents/agent-operation";
import { AgentStreamActivity } from "../features/agents/AgentStreamActivity";
import { sanitizeAgentStreamActivity, beginAgentStreamActivity, updateAgentStreamActivity, finishAgentStreamActivity, type AgentStreamActivityState } from "../features/agents/agent-stream-activity";
import ModelRunActivity from "../features/agents/ModelRunActivity";
import { persistedModelRunObservation } from "../features/agents/model-run-observation";
import { currentBusinessModelActivity, loadBusinessModelActivity, type BusinessModelActivityRecord } from "./agent-model-activity";
import AgentContextBar, { AgentSelectionShortcut } from "../features/agents/AgentContextBar";
import { useAgentMaterialStatus } from "../features/agents/use-agent-material-status";
import { abstractOnlyMaterialNotice } from "../shared/material-events";
import AgentContextAnalysis from "../features/context-analysis/AgentContextAnalysis";
import AgentComposerMenu from "../features/agents/AgentComposerMenu";
import AgentContextUsed from "../features/agents/AgentContextUsed";
import ModelTaskPanel from "../features/agents/ModelTaskPanel";
import AgentAnswerHistory from "../features/agents/AgentAnswerHistory";
import DiscoveryHistoryList from "../features/discovery/DiscoveryHistoryList";
import { legacyQaLocation, libraryRunSessionMatches, runAnswerMessage, runContextRecord, sessionAnswerSnapshot } from "./agent-answer-history";
import { agentRunTask, agentTaskKey, captureBusinessSessionSnapshot, matchesBusinessSessionSnapshot, objectAgentRequest, savedAgentTask } from "./agent-object-session";
import AgentCommandComposer from "../features/commands/AgentCommandComposer";
import CommandPalette from "../features/commands/CommandPalette";
import { buildCommandRegistry, commandAvailability, createCommandInvocation, filterCommands, prepareCommandPlan, type CommandContext, type CommandDefinition, type CommandInvocation, type CommandPlan } from "../features/commands/command-registry";
import { parseQuickPrompts } from "../features/commands/quick-prompts";
import { parseCommandInput } from "../features/commands/command-parser";
import { recordCommandUse } from "../features/commands/command-settings";
import { commandPaperTargets, commandQuestion, commandWorkflowSections, prepareSavedRetry, requestContext, restoreCommandDraft, submittedCommandInvocation } from "./agent-command-runtime";
import { AgentConnectionStatus } from "../features/agents/AgentConnectionStatus";
import ConnectionDetails from "../features/agents/ConnectionDetails";
import { scrubSecrets } from "../features/settings/diagnostics-report";
import { skillResultMarkdown } from "../features/skills/skill-result";
import { agentFailureFromEvent, presentConnection, type ConnectionAction, type ConnectionIssue } from "../features/agents/connection-status";
import WindowControls from "./WindowControls";
import applicationIcon from "../../src-tauri/icons/icon.png";
import { appearancePreset, applyAppearance, defaultAppearance, parseAppearance, toggleAppearance, observeSystemAppearance } from "../shared/appearance.ts";
import { applyTypography } from "../shared/typography";
import { navigationPreferencesKey } from "../features/navigation/navigation-preferences";
import { NavigationHistory, sideButtonDirection, type NavigationLocation } from "../features/navigation/navigation-history";
import ReadingSessionBar, { GenerationRecord, answerStatus } from "../features/agents/ReadingSessionBar";
import { executionSaveLabels } from "../features/agents/execution-view";
import AnswerDisclosure from "../features/agents/AnswerDisclosure";
import { readingQuestionIndex, resolvedFailures } from "../features/agents/reading-navigation";
import ContextSources, { type SectionRequest } from "../features/agents/ContextSources";
import {
  applyAsk,
  askInput,
  contextBudget,
  restoreContextValue,
  findEarlierAnswer,
  initialContextValue,
  legacyRecord,
  compactBundle,
  limitStoredRecords,
  parseBudgetId,
  prepareForSend as prepareContextForSend,
  prepareAsk,
  resolveScope,
  verifyPreparedContext,
  withReceipt,
  withoutLiteratureHint,
  withoutSelection,
  type AgentContextValue,
  type ContextRecord,
  type PreparedAsk,
  type ScopeOptions,
} from "../features/agents/agent-context";
import { annotateAnswer, followCitation } from "../features/agents/citations";
import {
  performSourceAction,
  type SourceAction,
} from "../features/agents/context-view";
import {
  documentBudgets,
  prepareComparison,
  prepareJournalClub,
  prepareSectionReading,
  prepareSkillEvidence,
  type PreparedTask,
} from "../features/agents/context-tasks";
import DiscoveryWorkspace from "../features/discovery/DiscoveryWorkspace";
import TaskCenter from "../features/tasks/TaskCenter";
import { waitForTaskPresentation, type TaskOpenTarget } from "../shared/task-open-receipt";
import { summaryBusy } from "../features/summaries/summary-session";
import {
  ActivityBar,
  ContextSidebar,
  LibrarySidebar,
  ContextList,
  MenuBar,
  acceleratorCommand,
  handledByShell,
} from "../features/navigation";
import SkillsWorkspace, {
  skillAvailability,
  type SkillInput,
  type SkillUseRequest,
} from "../features/skills/SkillsWorkspace";
import SkillsSidebar from "../features/skills/SkillsSidebar";
import SkillImportDialog, { type SkillImportKind } from "../features/skills/SkillImportDialog";
import SkillTrashDialog from "../features/skills/SkillTrashDialog";
import { createSkillAgentTask, openSkillDirectory, readSkillPackage, type SkillManagement } from "../features/skills/skill-management";
import SkillDiscoveryWorkspace from "../features/skills/SkillDiscoveryWorkspace";
import { createSkillDiscoveryTask, skillCandidateImportSource } from "../features/skills/skill-discovery";
import { isDeepResearchAdaptation, prepareDeepResearchTask } from "../features/skills/deep-research";
import BusinessTaskResult from "../features/agents/BusinessTaskResult";
import { localSkillFileDrafts } from "../features/skills/skill-file-drafts";
import SearchServicesPanel from "../features/settings/SearchServicesPanel";
import SettingsCenter, {
  settingsCategories,
} from "../features/settings/SettingsCenter";
import ProjectsView from "../features/projects/ProjectsView";
import { projectLinks, associateProjectRecords } from "../features/projects/project-model";
import { projectQuestionRequest, projectToolReply } from "../features/projects/project-agent-question";
import { paperQuestionRequest, preparePaperQuestion } from "../features/agents/paper-agent-question";
import { projectReadEvidenceRecord } from "../features/projects/project-read-evidence";
import { saveAgentAnswerNote } from "../features/agents/agent-answer-note";
import { captureAnswerReturn, restoreAnswerReturn, type AnswerReturnView } from "../features/agents/answer-return";
import { parseProjectFileLink, readProjectFileTarget } from "../features/projects/project-source";
import ProjectFileEvidence from "../features/projects/ProjectFileEvidence";
import { resolveSettingsCategory } from "../features/settings/settings-model";
import HelpCenter, { helpTopics } from "../features/help/HelpCenter";
import { applicationHelpPrompt, prepareApplicationHelp } from "../features/help/application-help-context";
import {
  agentCompletionError,
  coreSkillStatus,
} from "../features/skills/skill-state";
import {
  restoredTabs,
  restoredWorkspace,
  appendUniqueExcerpt,
  readingStates,
  type WorkspaceTab as Tab,
} from "../shared/workspace";
import {
  Icon,
  IconButton,
  EmptyState,
  StatusIndicator,
  Dialog,
  Tabs,
  SearchBox,
  ContextMenu,
  type IconName,
} from "../shared/ui";
const APPLICATION_VERSION = "0.7.0";
const states = [
  "Inbox",
  "To Read",
  "Reading",
  "Important",
  "Reviewed",
  "Rubbish",
];
const nav = [
  ["library", "文献库"],
  ["discovery", "文献发现"],
  ["projects", "科研项目"],
  ["vault", "研究笔记"],
  ["research", "科研分析"],
  ["tasks", "任务中心"],
];
const researchNav = [
  ["review", "文献综述"],
  ["evidence", "证据矩阵"],
  ["graph", "研究关系图"],
];
const secondaryNav = [
  ["skills", "科研 Skills"],
  ["settings", "设置与诊断"],
  ["diagnostics", "连接诊断"],
];
const icons: Record<string, IconName> = {
  library: "library",
  discovery: "search",
  projects: "folder",
  vault: "notes",
  research: "graph",
  tasks: "tasks",
  skills: "skills",
  settings: "settings",
  diagnostics: "diagnostics",
};

/** What the shell does for feature views; `host` forwards to the latest of these. */
type ShellActions = Omit<WorkbenchHost, "models"> &
  Pick<AgentTurnHost, "begin" | "abandon" | "turn" | "interrupt" | "control"> & {
    conversation(threadId: string): void;
    connectionMode(): string;
  };
/** A reader selection as the agent receives it: with the attachment it was made in. */
type ReaderContext = Selection;
type NoteSyncTarget = { sessionId: string; workspaceId: string; call: typeof call };
type AnswerSaveTarget = { sessionId: string; messageId: string; attemptId: string; workspaceId: string; call: typeof call; host: WorkbenchHost };
type LocalDeletion = { kind: "note" | "session"; workspaceId: string; record: Row; deleteNote: boolean };

function prepareForSend(...args: Parameters<typeof prepareContextForSend>) {
  const [core, value, options, ...rest] = args;
  const workspaceId = getWorkspaceIdentity() || "";
  return prepareContextForSend(core, value, { ...options,
    prepareMaterials: async sources => {
      const { preparePdfSources } = await import("../features/reader/pdf-material");
      return preparePdfSources(core, workspaceId, sources);
    },
  }, ...rest);
}

export default function App() {
  const [captureImportOpen,setCaptureImportOpen] = useState(false);
  const [localMode, setLocalMode] = useState(false);
  const [localEpoch, setLocalEpoch] = useState(0);
  const [captureTarget, setCaptureTarget] = useState<Row>();
  const [section, setSection] = useState("library"),
    [collections, setCollections] = useState<Row[]>([]),
    [collection, setCollection] = useState("");
  const [papers, setPapers] = useState<Row[]>([]),
    [selected, setSelected] = useState<Row>(),
    [checked, setChecked] = useState<string[]>([]);
  const [query, setQuery] = useState(""),
    [offset, setOffset] = useState(0),
    [total, setTotal] = useState(0),
    [sourceLabel, setSourceLabel] = useState("尚未连接");
  const [triage, setTriage] = useState(""),
    [tabs, setTabs] = useState<Tab[]>([]),
    [active, setActive] = useState(""),
    [page, setPage] = useState(1);
  const [error, setError, errorOrigin] = useFeedbackState(),
    [busy, setBusy] = useState(""),
    [notice, setNotice, noticeOrigin] = useFeedbackState();
  const [noticeRevision, setNoticeRevision] = useState(0);
  useEffect(installFeedbackCapture, []);
  const lastLightAppearance = useRef<string>(defaultAppearance);
  const [theme, setTheme] = useState<string>(defaultAppearance),
    [leftWidth, setLeftWidth] = useState(290),
    [agentWidth, setAgentWidth] = useState(340);
  const [activity, setActivity] = useState("library"),
    [collectionExpandedIds, setCollectionExpandedIds] = useState<string[]>([]),
    [bottomPanelVisible, setBottomPanelVisible] = useState(false);
  const [workspaceInfo, setWorkspaceInfo] = useState<Row>(),
    [settingsCategory, setSettingsCategory] = useState("general"),
    [helpTopic, setHelpTopic] = useState("start"),
    [selectedSkillId, setSelectedSkillId] = useState(""),
    [taskRows, setTaskRows] = useState<Row[]>([]),
    [selectedTaskId, setSelectedTaskId] = useState("");
  const [taskActivity, setTaskActivity] = useState<Row>({ runningCount: 0, unreadCount: 0 });
  const [runningSkillId, setRunningSkillId] = useState("");
  const skillRunId = useRef<string | undefined>(undefined);
  const skillRouteChecking = useRef(false);
  const agentOperations = useRef(new AgentOperationGate());
  const [retryOwner, setRetryOwner] = useState<AgentOperation>();
  const [requestError, setRequestError] = useState<{ scope: string; id: string; message: string }>();
  const agentControl = useRef(false);
  const questionPreparing = useRef(false);
  const [questionPreparationBusy, setQuestionPreparationBusy] = useState(false);
  const workspaceChanging = useRef(false);
  const agentRouteScope = useRef<{ workspaceId?: string; kind?: "codex" | "claude-code"; generation: number }>({ generation: 0 });
  const skillManagementSaving = useRef(false);
  const [skillFileDrafts] = useState(localSkillFileDrafts);
  const [skillManagementLocked, setSkillManagementLocked] = useState(false);
  const skillSavingSources = useRef({ management: false, journalClub: false });
  function markSkillSaving(source: keyof typeof skillSavingSources.current, saving: boolean) {
    skillSavingSources.current[source] = saving;
    skillManagementSaving.current = Object.values(skillSavingSources.current).some(Boolean);
    setSkillManagementLocked(skillManagementSaving.current);
  }
  const projectKnowledgeSaving = useRef(false);
  const contextAnalysisSaving = useRef(false);
  const [contextAnalysisBusy, setContextAnalysisBusy] = useState(false);
  const [agentBusy, setAgentBusy] = useState(false);
  const activeSkill = useRef<
    | {
        id: string;
        logId: string;
        operationId: string;
        resolve: (value: Row) => void;
        reject: (error: Error) => void;
        text: string;
      }
    | undefined
  >(undefined);
  const skillLogsRef = useRef<Row[]>([]);
  const desktopActions = useRef<(command: string) => void>(() => {});
  const navigationHistory = useRef(new NavigationHistory());
  const navigationReplay = useRef(false);
  const navigationAction = useRef<(direction: -1 | 1) => Promise<void>>(async () => {});
  const [navigationRevision, setNavigationRevision] = useState(0);
  const shell = useRef({} as ShellActions);
  const latestGenerationSettings = useRef<Row>({});
  // Stable for the lifetime of the workspace; every method runs the shell's latest code.
  const [host] = useState<WorkbenchHost>(() => ({
    notice: (message) => shell.current.notice(message),
    error: (message) => shell.current.error(message),
    openPaper: (id) => shell.current.openPaper(id),
    openAttachment: (ref, target) => shell.current.openAttachment(ref, target),
    pickAttachment: (id, purpose) => shell.current.pickAttachment(id, purpose),
    openNote: (id) => shell.current.openNote(id),
    openNoteReader: (target) => shell.current.openNoteReader?.(target),
    openNoteTab: (target) => shell.current.openNoteTab?.(target),
    deleteNote: (id) => shell.current.deleteNote?.(id),
    openPaperNote: (id) => shell.current.openPaperNote(id),
    openLink: (href) => shell.current.openLink(href),
    askAgent: (ask) => shell.current.askAgent(ask),
    openAgentTask: (task) => shell.current.openAgentTask(task),
    openAgentTaskRun: (runId) => shell.current.openAgentTaskRun(runId),
    openSummary: (target) => shell.current.openSummary(target),
    openSummaryConversation: (runId) => shell.current.openSummaryConversation?.(runId),
    openEvidence: (ids) => shell.current.openEvidence(ids),
    openCitations: (id) => shell.current.openCitations(id),
    openSettings: (category) => shell.current.openSettings(category),
    models: createModelRunner({
      call,
      validateAgentRequest: async request => {
        const fresh = await freshAgentRouteSettings();
        if (request.route.kind === "agent" && request.route.agentKind && request.route.agentKind !== selectedAgentKind(fresh))
          throw Error("本次请求的 Agent 与当前已确认路由不同，尚未登记或发送。");
      },
      onActivity: detail => window.dispatchEvent(new CustomEvent("rwb-model-activity", { detail })),
      subscribeNative: listener => listen<Row>("native-agent-event", ({ payload }) => listener(payload)),
      settings: () => latestGenerationSettings.current,
      store: createModelRunStore({ call, workspace: () => {
        const id = getWorkspaceIdentity();
        if (!id) throw Error("工作区尚未加载，不能登记模型任务。");
        return { id, path: workspaceInfoRef.current?.path };
      }, storage: localStorage, onSaveObservation: publishModelSaveObservation,
        onChanged: () => window.dispatchEvent(new CustomEvent("rwb-model-save-changed")) }),
      ensure: async request => {
        if (request.route.kind === "agent") {
          const result = await connectionService.ensure("view", request.taskSession?.connectionDefaultCwd);
          if (!result || result.autoConnection?.status === "failed") throw Error(result?.autoConnection?.reason || "当前 Agent 连接未能确认，请在诊断中检查连接。");
        }
      },
      agent: createAgentSession({
        call,
        begin: (id, modelRunId) => shell.current.begin(id, modelRunId),
        abandon: (id) => shell.current.abandon(id),
        turn: (id, args) => shell.current.turn(id, args),
        interrupt: (id) => shell.current.interrupt(id),
        control: (action) => shell.current.control(action),
        conversation: (id) => shell.current.conversation(id),
        notice: (message) => shell.current.notice(message),
        connectionMode: () => shell.current.connectionMode(),
        sessionRetention: () => retentionPreference(latestGenerationSettings.current),
        selectedAgentKind: () => selectedAgentKind(latestGenerationSettings.current),
      }),
    }),
  }));
  const workspaceInfoRef = useRef<Row | undefined>(undefined);
  const [ready, setReady] = useState(false),
    [palette, setPalette] = useState(false);
  const [taskWorkingDirectory, setTaskWorkingDirectory] = useState("");
  const [pendingModelSaves, setPendingModelSaves] = useState<Row[]>([]);
  const [liveBusinessModelRequest, setLiveBusinessModelRequest] = useState<ModelRequest>();
  const [nativeTarget, setNativeTarget] = useState<Extract<ModelRequest["route"], { kind: "native" }>>();
  const [savedBusinessModelActivity, setSavedBusinessModelActivity] = useState<BusinessModelActivityRecord>();
  const [modelSaveIssue, setModelSaveIssue] = useState("");
  const [readingContinuationOpen, setReadingContinuationOpen] = useState(false);
  const [layout, setLayout] = useState("research"),
    [sidebarCollapsed, setSidebarCollapsed] = useState(false),
    [agentVisible, setAgentVisible] = useState(true);
  const [sidebarPinned, setSidebarPinned] = useState(false);
  const [layoutViews, setLayoutViews] = useState<LayoutViews>({});
  const [commandQuery, setCommandQuery] = useState(""),
    [closedTabs, setClosedTabs] = useState<Tab[]>([]);
  const [includeSubcollections, setIncludeSubcollections] = useState(true);
  const [paperMenu, setPaperMenu] = useState<{
      paper: Row;
      x: number;
      y: number;
    }>(),
    [currentProject, setCurrentProject] = useState("");
  const [taskFrequency, setTaskFrequency] = useState("weekly"),
    [taskDays, setTaskDays] = useState(365);
  const currentProjectRef = useRef(currentProject);
  currentProjectRef.current = currentProject;
  const feedbackScope = JSON.stringify([getWorkspaceIdentity(), currentProject]);
  const [sourceQuote, setSourceQuote] = useState("");
  const [pickerRequest, setPickerRequest] = useState<PickerRequest>();
  // Created once, and after the state it presents requests through.
  const [picker] = useState(() =>
    createAttachmentPicker({
      call,
      present: setPickerRequest,
      report: (message) => shell.current.error(message),
    }),
  );
  const [summaryTarget, setSummaryTarget] = useState<SummaryTarget | null>(null),
    [summaryRequest, setSummaryRequest] = useState(0),
    [detailRefresh, setDetailRefresh] = useState(0);
  const [journalRecords, setJournalRecords] = useState<Row[]>([]);
  const [summaryFocusId, setSummaryFocusId] = useState("");
  const [summaryContinueRunId, setSummaryContinueRunId] = useState("");
  const [summaryTaskOpenTarget, setSummaryTaskOpenTarget] = useState<TaskOpenTarget>();
  const summaryTaskOpenRequest = useRef(0);
  const [journalTaskOpenTarget, setJournalTaskOpenTarget] = useState<{ workspaceId: string; runId: string; requestId: number }>();
  const journalTaskOpenRequest = useRef(0);
  const [summarySubview, setSummarySubview] = useState<"manage" | "generate" | "results">("manage");
  // What the next question is asked about: scope, attachment choices, exclusions, budget.
  const [agentCtx, setAgentCtx] = useState<AgentContextValue>(() =>
    initialContextValue(),
  );
  // The preview the user last looked at; sent as it is when the question is unchanged.
  const agentPreview = useRef<PreparedAsk | undefined>(undefined);
  // A prepared task (comparison, outline, sections) waiting for the user to send it.
  const [agentTask, setAgentTask] = useState<PreparedTask>();
  const [objectTask, setObjectTask] = useState<AgentTaskContext>();
  const [commandDraft, setCommandDraft] = useState<CommandInvocation>();
  const commandDraftRef = useRef<CommandInvocation | undefined>(undefined);
  commandDraftRef.current = commandDraft;
  const [commandHelp, setCommandHelp] = useState(false);
  const [commandConfiguration, setCommandConfiguration] = useState<"model" | "agent" | "context" | "directory" | "analysis">();
  const [skillModuleView, setSkillModuleView] = useState<"installed" | "discovery">("installed");
  const [discoveryRoles, setDiscoveryRoles] = useState<Row[]>([]);
  const [discoveryRoleId, setDiscoveryRoleId] = useState("");
  const [discoveryRoleLocked, setDiscoveryRoleLocked] = useState(false);
  const [skillImport, setSkillImport] = useState<{ kind: SkillImportKind; source?: Row; runId?: string; candidateId?: string }>();
  const [skillTrash, setSkillTrash] = useState<{ skill?: Row }>();
  const [vaultSelectedNoteId, setVaultSelectedNoteId] = useState("");
  const [vaultNoteView, setVaultNoteView] = useState("content");
  const selectingVaultNote = useRef(false);
  const [skillObjectAction, setSkillObjectAction] = useState<{ skillId: string; kind: "edit" | "update" | "remove"; serial: number }>();
  const [skillUseRequest, setSkillUseRequest] = useState<SkillUseRequest>();
  const skillUseSerial = useRef(0);
  const [commandTemplates, setCommandTemplates] = useState<Array<{ id: string; name?: string }>>();
  const commandPreparing = useRef(false);
  const [commandPrepareBusy, setCommandPrepareBusy] = useState(false);
  const [commandPrepareRequest, setCommandPrepareRequest] = useState(0);
  function changeCommandDraft(value: CommandInvocation | undefined) { commandDraftRef.current = value; setCommandDraft(value); }
  const objectTaskRef = useRef<AgentTaskContext | undefined>(undefined);
  objectTaskRef.current = objectTask;
  const [queuedObjectTask, setQueuedObjectTask] = useState<AgentTaskContext>();
  const [archivedAgentRun, setArchivedAgentRun] = useState<Row>();
  const [answerHistoryRequest, setAnswerHistoryRequest] = useState(0);
  const [discoveryHistoryTarget, setDiscoveryHistoryTarget] = useState<{ id: string; request: number }>();
  const discoveryOpenRequest = useRef(Date.now());
  const objectTaskPreparing = useRef(false);
  const objectTaskRunId = useRef("");
  const objectTaskCancelled = useRef(false);
  const objectTaskOpenRequest = useRef(0);
  // The citation mark to bring into view under one answer.
  const [reveal, setReveal] = useState<{
    owner: string;
    index: number;
    mark: { reference: string; at: number };
  }>();
  const recordCache = useRef(new WeakMap<Row, ContextRecord | undefined>());
  const [windowWidth, setWindowWidth] = useState(window.innerWidth);
  const [windowHeight, setWindowHeight] = useState(window.innerHeight);
  // Research views stay mounted once opened, so an answer or a graph survives a look at
  // the library; they are hidden, not discarded, while another section is in front.
  const [researchOpened, setResearchOpened] = useState<string[]>([]);
  // The question a project hands to the review view.
  const [reviewQuestion, setReviewQuestion] = useState("");
  // A paper to start the research graph from, and a saved view to open in it.
  const [graphSeed, setGraphSeed] = useState<{
      paperId?: string;
      doi?: string;
      openalexId?: string;
      token: number;
    }>(),
    [graphOpen, setGraphOpen] = useState<{ id: string; token: number }>();
  const [savedGraphs, setSavedGraphs] = useState<Row[]>([]);
  const [paperPreview, setPaperPreview] = useState<Row>();
  const [exportPreview, setExportPreview] = useState<{
    content: string;
    title: string;
    doi: string;
  }>();
  const [commandRemote, setCommandRemote] = useState<Row[]>([]),
    [commandLoading, setCommandLoading] = useState(false);
  const [note, setNote] = useState<Row>({
      id: "scratch",
      title: "研究笔记",
      content: "",
    }),
    [noteDirty, setNoteDirty] = useState(false);
  const [agentState, setAgentState] = useState<Row>({ connected: false }),
    [models, setModels] = useState<Row[]>([]),
    [model, setModel] = useState("");
  const [agentIssue, setAgentIssue] = useState<ConnectionIssue & { feedbackScope?: string }>();
  const [agentConnecting, setAgentConnecting] = useState(false);
  const agentConnectionAttempt = useRef(0);
  const agentStateRefreshRequest = useRef(0);
  const agentDisconnectRequested = useRef(false);
  const latestAgentState = useRef<Row>({ connected: false });
  latestAgentState.current = agentState;
  const [prompt, setPrompt] = useState(""),
    [context, setContext] = useState<ReaderContext>(),
    [messages, setMessages] = useState<Row[]>([]),
    [approvals, setApprovals] = useState<Row[]>([]);
  const promptDraft = useRef(prompt);
  promptDraft.current = prompt;
  const [readingSave, setReadingSave] = useState<ReadingSaveState>({ saved: true, saving: false });
  const [readingHistory, setReadingHistory] = useState<Row[]>([]);
  const readingHistoryRequest = useRef(0);
  const commandSkillsRequest = useRef(0);
  const [resumeClue, setResumeClue] = useState<ReadingResumeClue>();
  const [savedNoteLink, setSavedNoteLink] = useState<{ workspaceId: string; noteId: string; title: string }>();
  const noteWindows = useRef(new Map<string, NoteWindowState>());
  const noteWindowEventHandler = useRef<(name: string, value: Row) => Promise<void>>(async () => {});
  const noteWindowsClosing = useRef(false);
  const noteTabOpenRequest = useRef(0);
  const localNotesRefreshRequest = useRef(0);
  const [localDeletion, setLocalDeletion] = useState<LocalDeletion>();
  const [localDeletionBusy, setLocalDeletionBusy] = useState(false);
  const [localDeletionError, setLocalDeletionError] = useState("");
  const localDeletionBusyRef = useRef(false);
  const [localTrashOpen, setLocalTrashOpen] = useState(false);
  const [localTrash, setLocalTrash] = useState<Row[]>([]);
  const [localUndo, setLocalUndo] = useState<Row>();
  const [deletedDraftNote, setDeletedDraftNote] = useState("");
  const [manualDraftNote, setManualDraftNote] = useState("");
  const providerResetRequired = useRef(false);
  const latestWorkspaceSnapshot = useRef<() => Row>(() => ({}));
  const [noteAppendBusy, setNoteAppendBusy] = useState(false);
  const [projectFileEvidence, setProjectFileEvidence] = useState<Row>();
  const [answerReturn, setAnswerReturn] = useState<{ view: AnswerReturnView; section: string; active: string }>();
  const beforeSourceClick = useRef<AnswerReturnView | undefined>(undefined);
  const restoringAnswer = useRef<AnswerReturnView | undefined>(undefined);
  useEffect(() => { setReveal(undefined); setProjectFileEvidence(undefined); setAnswerReturn(undefined); beforeSourceClick.current = undefined; restoringAnswer.current = undefined; }, [workspaceInfo?.id, readingSave.session?.id]);
  useEffect(() => {
    const clear = () => { restoringAnswer.current = undefined; };
    for (const event of ["pointerdown", "keydown", "wheel"]) document.addEventListener(event, clear, true);
    return () => { for (const event of ["pointerdown", "keydown", "wheel"]) document.removeEventListener(event, clear, true); };
  }, []);
  useLayoutEffect(() => {
    if (restoringAnswer.current && messagesViewport.current && !restoreAnswerReturn(messagesViewport.current, restoringAnswer.current, answerReturnOwner())) restoringAnswer.current = undefined;
  });
  const noteAppendBusyRef = useRef(false);
  const noteViewChanging = useRef(false);
  const humanAppendEditors = useRef(new Map<string, (text: string) => Promise<Row>>());
  const [thoughtDrafts, setThoughtDrafts] = useState<Record<string, string>>({});
  const thoughtDraftsRef = useRef(thoughtDrafts);
  thoughtDraftsRef.current = thoughtDrafts;
  const [openThought, setOpenThought] = useState("");
  const [thoughtError, setThoughtError] = useState("");
  const [answerSaveTarget, setAnswerSaveTarget] = useState<AnswerSaveTarget>();
  const answerSaveTargetRef = useRef<AnswerSaveTarget | undefined>(undefined);
  answerSaveTargetRef.current = answerSaveTarget;
  const [answerSaveBusy, setAnswerSaveBusy] = useState(false);
  const answerSaveBusyRef = useRef(false);
  const [answerExports, setAnswerExports] = useState<Row[]>([]);
  const answerExportRequest = useRef(0);
  const managedEditorFlush = useRef<{ sessionId: string; noteId: string; flush: () => Promise<boolean> } | undefined>(undefined);
  const [noteSyncTarget, setNoteSyncTarget] = useState<NoteSyncTarget>();
  const noteSyncTargetRef = useRef<NoteSyncTarget | undefined>(undefined);
  noteSyncTargetRef.current = noteSyncTarget;
  const noteSyncFlush = useRef<{ sessionId: string; workspaceId: string; flush: () => Promise<boolean> } | undefined>(undefined);
  const [noteReview, setNoteReview] = useState<Row>();
  const [readingSourceIssue, setReadingSourceIssue] = useState<Row>();
  const [draftReview, setDraftReview] = useState(false);
  const [draftMerge, setDraftMerge] = useState("");
  const [draftResolving, setDraftResolving] = useState(false);
  const [projectionResolving, setProjectionResolving] = useState(false);
  const [projectionMerge, setProjectionMerge] = useState("");
  const [sourceSyncState, setSourceSyncState] = useState<Row>({});
  const sourceSync = useRef<ReturnType<typeof createSourceSyncController> | undefined>(undefined);
  const latestLibraryRequest = useRef<Row>({});
  const latestOpenTabs = useRef<Tab[]>([]);
  latestOpenTabs.current = tabs;
  const latestClosedTabs = useRef<Tab[]>([]);
  latestClosedTabs.current = closedTabs;
  const messagesViewport = useRef<HTMLDivElement>(null);
  const questionInput = useRef<HTMLTextAreaElement>(null);
  const [questionFocusRequest, setQuestionFocusRequest] = useState(0);
  const [contextCloseKey, setContextCloseKey] = useState(0);
  const stayAtLatest = useRef(true);
  const latestAnswerPending = useRef(true);
  const [showLatest, setShowLatest] = useState(false);
  const latestInput = useRef("");
  const latestReadingInput = useRef<Row>({});
  const historyReplay = useRef(false);
  const operationRecords = useRef(new Map<string, ContextRecord>());
  const retryOf = useRef(new Map<string, string>());
  useEffect(() => { retryOf.current.clear(); }, [workspaceInfo?.id, readingSave.session?.id]);
  const operationActivity = useRef(new Map<string, AgentStreamActivityState>());
  const operationModelRuns = useRef(new Map<string, { runId: string; workspaceId: string }>());
  const operationReceipts = useRef(new Map<string, Row>());
  const operationTerminal = useRef(new Map<string, { status: ReadingAttemptStatus; error?: string; text?: string }>());
  const completingOperations = useRef(new Set<string>());
  const sourceWatchers = useRef(new Map<string, ReturnType<typeof setInterval>>());
  const [readingStore] = useState(() => createReadingStore({
    call,
    workspaceId: () => getWorkspaceIdentity() || "default",
    storage: {
      getItem: key => localStorage.getItem(key),
      setItem: (key, value) => localStorage.setItem(key, value),
      removeItem: key => localStorage.removeItem(key),
      keys: () => Array.from({ length: localStorage.length }, (_, index) => localStorage.key(index)).filter((key): key is string => Boolean(key)),
    },
    changed: setReadingSave,
    restored: (detail) => {
      setMessages(detail.messages || []);
      setResumeClue(readingResumeClue(detail));
      setOpenThought("");
      setThoughtError("");
      setContextCloseKey(value => value + 1);
      setPrompt(detail.session?.draft || "");
      setThreadId(detail.session?.providerThreadId || "");
      historyReplay.current = Boolean(detail.session?.historyReplayRequired);
      const scope = detail.session?.scope;
      changeCommandDraft(restoreCommandDraft(scope?.commandDraft, getWorkspaceIdentity() || ""));
      const restoredTask = savedAgentTask(scope?.agentTask, getWorkspaceIdentity() || "");
      objectTaskRef.current = restoredTask;
      setObjectTask(restoredTask);
      setArchivedAgentRun(undefined);
      setAgentCtx(restoreContextValue(scope, latestGenerationSettings.current.agentContextBudget));
      setContext(detail.session?.readerState?.selection);
      const restoredLayout = detail.session?.readerState?.layout;
      if (["reading", "research", "agent"].includes(restoredLayout)) setLayout(restoredLayout);
    },
  }));
  const businessActivityWorkspace = getWorkspaceIdentity() || "";
  const businessActivitySession = readingStore.sessionId;
  const businessModelActivity = useMemo(() => currentBusinessModelActivity({ workspaceId: businessActivityWorkspace, sessionId: businessActivitySession,
    task: objectTask, projectId: !objectTask && activity === "projects" ? currentProject : undefined, messages, sending: liveBusinessModelRequest }),
    [businessActivityWorkspace, businessActivitySession, objectTask, activity, currentProject, messages, liveBusinessModelRequest]);
  const heldBusinessModelActivity = savedBusinessModelActivity?.key === businessModelActivity?.key ? savedBusinessModelActivity : undefined;
  useEffect(() => {
    if (!businessModelActivity || businessModelActivity.live) return;
    let current = true;
    void loadBusinessModelActivity(businessModelActivity, (op, args) => callInWorkspace(businessModelActivity.workspaceId, op, args)).then(record => {
      if (current && getWorkspaceIdentity() === businessModelActivity.workspaceId) setSavedBusinessModelActivity(record);
    }).catch(error => {
      if (current && getWorkspaceIdentity() === businessModelActivity.workspaceId)
        setSavedBusinessModelActivity({ key: businessModelActivity.key, error: errorText(error) });
    });
    return () => { current = false; };
  }, [businessModelActivity]);
  const [events, setEvents] = useState<Row[]>([]),
    [threadId, setThreadId] = useState(""),
    [adapter, setAdapter] = useState("app-server");
  const [agentRequestGeneration, setAgentRequestGeneration] = useState<GenerationConfig>({});
  const requestGenerationRevision = useRef(0);
  const requestGenerationSnapshots = useRef(new Map<string, ReturnType<typeof generationRequestSnapshot>>());
  const ownerGenerationChoices = useRef(new Map<string, GenerationConfig>());
  const [agentDraftSwitching, setAgentDraftSwitching] = useState(false);
  const [activeDraftOwnerKey, setActiveDraftOwnerKey] = useState("");
  const [agentDraftRetry, setAgentDraftRetry] = useState(0);
  const draftOwner = useRef<AgentDraftOwner | undefined>(undefined);
  const draftOwnerRequest = useRef(0);
  const draftOwnerSessions = useRef(new Map<string, string>());
  const draftOwnerInput = useRef<{ owner: AgentDraftOwner; text: string; defaults: Row } | undefined>(undefined);
  const [discovery, setDiscovery] = useState<Row>(),
    [researchQuestion, setResearchQuestion] = useState(
      "Bayesian composite strength calibration uncertainty",
    );
  const [taskName, setTaskName] = useState("每周文献检索");
  const [projects, setProjects] = useState<Row[]>([]),
    [diagnostics, setDiagnostics] = useState<Row>();
  const [settings, setSettings] = useState<Row>({}),
    [mineru, setMineru] = useState<Row>(),
    [skills, setSkills] = useState<Row[]>([]);
  const [sessionHistory, setSessionHistory] = useState<Row[]>([]);
  const [connectionMode, setConnectionMode] = useState("subscription"),
    [providerCostsAccepted, setProviderCostsAccepted] = useState(false),
    [loginFlow, setLoginFlow] = useState<Row>();
  const [approvalAnswers, setApprovalAnswers] = useState<
    Record<string, string>
  >({});
  const [evidenceQuery, setEvidenceQuery] = useState("");
  const [searchHits, setSearchHits] = useState<Row[]>([]);
  const [skillLogs, setSkillLogs] = useState<Row[]>([]);
  const [sideNote, setSideNote] = useState(false),
    [vaultNotes, setVaultNotes] = useState<Row[]>([]),
    [backlinks, setBacklinks] = useState<Row>();
  const savingNote = useRef(false);
  const noteSavePromise = useRef<Promise<boolean> | undefined>(undefined);
  const sideNoteLoadRequest = useRef(0);
  const noteEditVersion = useRef(0);
  const libraryRequest = useRef(0),
    operationCount = useRef(0);
  const keyboardActions = useRef<(e: KeyboardEvent) => void>(() => {});
  const noteState = useRef(note),
    activeRef = useRef(selected);
  const noteDirtyRef = useRef(noteDirty);
  noteDirtyRef.current = noteDirty;
  noteState.current = note;
  activeRef.current = selected;
  const tab = tabs.find((t) => t.id === active);
  const readingViewRef = useRef<{ active: string; section: string; tab?: Tab }>({ active, section, tab });
  readingViewRef.current = { active, section, tab };
  const managedNoteSessionId = manualDraftNote === note.id && noteDirty ? "" : sessionForNote(note.id, readingHistory, readingStore.session)?.id || "";
  const visibleManagedNote = visibleSessionNote({ note, visible: section === "workspace" && (sideNote && tab?.kind === "pdf" || tab?.kind === "note" && !isNoteReadingTab(tab)), paperId: tab?.paper?.id, history: readingHistory, current: readingStore.session });
  const noteTargetLabel = visibleManagedNote ? `${note.title || "会话笔记"} · 人工补充` : note.paperId === tab?.paper?.id && !managedNoteSessionId && note.title ? note.title : `${tab?.paper ? paperTitle(tab.paper) + " · " : ""}研究笔记`;
  const titledReadingHistory = readingHistoryTitles(readingHistory, [...papers, ...tabs.map(item => item.paper).filter((paper): paper is Row => Boolean(paper))]);
  const sessionMismatch = section === "workspace" && (tab?.kind === "pdf" || tab?.kind === "note" || tab?.kind === "paper") && readingPaperMismatch(readingSave.session, tab.paper?.id);
  useEffect(() => {
    if (!ready || navigationReplay.current) return;
    navigationHistory.current.observe({ section, activity, active, page, collection, project: currentProject, settingsCategory, helpTopic, summaryTarget, summaryFocusId, summaryView: summarySubview, summaryContinueRunId });
    setNavigationRevision(value => value + 1);
  }, [ready, section, activity, active, page, collection, currentProject, settingsCategory, helpTopic, summaryTarget, summaryFocusId, summarySubview, summaryContinueRunId]);
  useEffect(() => {
    const sideDown = (event: MouseEvent) => {
      const direction = sideButtonDirection(event.button);
      if (direction === undefined) return;
      event.preventDefault(); event.stopPropagation();
      if (!document.querySelector('[role="dialog"][aria-modal="true"], dialog[open]')) void navigationAction.current(direction);
    };
    const suppressSideDefault = (event: MouseEvent) => {
      if (sideButtonDirection(event.button) !== undefined) { event.preventDefault(); event.stopPropagation(); }
    };
    document.addEventListener("mousedown", sideDown, true);
    document.addEventListener("mouseup", suppressSideDefault, true);
    document.addEventListener("auxclick", suppressSideDefault, true);
    return () => {
      document.removeEventListener("mousedown", sideDown, true);
      document.removeEventListener("mouseup", suppressSideDefault, true);
      document.removeEventListener("auxclick", suppressSideDefault, true);
    };
  }, []);
  const associatedPaper = readingSessionPaperId(readingSave.session);
  const associatedPaperTitle = titledReadingHistory.find(session => session.id === readingSave.session?.id)?.paperTitle || associatedPaper;
  const activePaperSession = readingHistory.find(session => readingSessionPaperId(session) === tab?.paper?.id && session.id !== readingSave.session?.id);
  // A research page is mounted from the moment it is in front, however it got there (a
  // click, a link from another view, the section restored at startup). Last in the list is
  // the page that was in front most recently.
  useEffect(() => {
    if (!researchNav.some(([id]) => id === section)) return;
    setResearchOpened((opened) =>
      opened[opened.length - 1] === section
        ? opened
        : [...opened.filter((id) => id !== section), section],
    );
  }, [section]);
  // What is in front of the user right now, as the agent's context controls see it.
  const noteAttachment = section === "workspace" && tab?.kind === "note" && tab.id === "note-" + note.id ? attachmentForSessionNote(sessionForNote(note.id, readingHistory, readingStore.session), note.id) : undefined;
  const agentOptions: ScopeOptions = {
    project: currentProject ? { id: currentProject, name: projects.find(project => project.id === currentProject)?.name,
      scope: { kind: "project", projectId: currentProject, mode: "auto" } } : undefined,
    selection: context?.paperId ? context : undefined,
    activeAttachment:
      section === "workspace" &&
      tab?.kind === "pdf" &&
      tab.paper?.id &&
      tab.source?.attachmentKey &&
      tab.source.attachmentKey !== "local"
        ? {
            paperId: tab.paper.id,
            attachmentKey: tab.source.attachmentKey,
            title: paperTitle(tab.paper),
          }
        : noteAttachment,
    activePaper:
      section === "workspace" &&
      (tab?.kind === "paper" || tab?.kind === "pdf") &&
      tab.paper?.id
        ? { paperId: tab.paper.id, title: paperTitle(tab.paper) }
        : noteAttachment ? { paperId: noteAttachment.paperId, title: noteAttachment.title } : undefined,
    checkedPapers: checked.map((id) => {
      const row = papers.find((paper) => paper.id === id);
      return { paperId: id, title: row ? paperTitle(row) : undefined };
    }),
    collection: collection
      ? {
          key: collection,
          name: collections.find((row) => row.key === collection)?.name,
          hasSubcollections: collections.some(
            (row) =>
              String(row.parentKey || row.parentCollection || "") === collection,
          ),
        }
      : undefined,
  };
  // The paper research views treat as current: the one in front, else the one selected.
  const researchPaper = agentOptions.activePaper
    ? {
        id: agentOptions.activePaper.paperId,
        title: agentOptions.activePaper.title,
      }
    : selected?.id
      ? { id: selected.id as string, title: paperTitle(selected) }
      : undefined;
  const agentLatest = useRef({ value: agentCtx, options: agentOptions });
  agentLatest.current = { value: agentCtx, options: agentOptions };
  const materialStatus = useAgentMaterialStatus(agentCtx, agentOptions, ready, workspaceInfo?.id, () => { agentPreview.current = undefined; });
  const showAgent = agentVisible;
  const preferredAgent = Math.min(agentWidth, windowWidth * (layout === "agent" ? 0.68 : 0.38));
  const compactWindow = windowHeight <= 680;
  const preferredLeft = Math.min(leftWidth, windowWidth * 0.27, windowWidth < 1320 ? 220 : 360);
  const contextVisible = !sidebarCollapsed && !(localMode && activity === "library");
  const panes = resolvePaneWidths({ width: windowWidth, left: preferredLeft, agent: preferredAgent, showLeft: contextVisible, showAgent, pdf: tab?.kind === "pdf" });
  const effectiveAgent = panes.agent;
  const effectiveLeft = panes.left;
  const readerWidth = panes.main;
  const executionAgent = selectedAgentKind(settings);
  const routeConfirmation = agentRouteConfirmation(settings, executionAgent);
  const inputOwner = agentDraftOwner(getWorkspaceIdentity() || "", { task: objectTask,
    projectId: activity === "projects" ? currentProject : undefined,
    paperId: section === "workspace" ? tab?.paper?.id || selected?.id : selected?.id });
  const inputOwnerKey = agentDraftOwnerKey(inputOwner);
  const inputOwnerReady = activeDraftOwnerKey === inputOwnerKey && !agentDraftSwitching;
  const agentGeneration = resolveGeneration(settings, "agent", agentRequestGeneration, "agent", undefined, executionAgent).config;
  const agentChoiceOption = agentRouteOption(agentKind(agentState) === executionAgent
    ? { ...agentState, models: agentState.models || models }
    : { agentKind: executionAgent, adapter: executionAgent === "claude-code" ? "claude-cli" : "app-server" }, connectionMode);
  const agentDisplayedGeneration = concreteGeneration(agentChoiceOption, agentRequestGeneration, agentGeneration);
  const canSendQuestion = Boolean(ready && inputOwnerReady && (nativeTarget || routeConfirmation.status === "confirmed" && agentState.inferenceReady) && prompt.trim() &&
    !archivedAgentRun &&
    !agentBusy && !agentState.turnId && !modelSaveIssue && !pendingModelSaves.length && !readingSave.error && !readingSave.draftConflict &&
    !draftResolving && !agentControl.current && !workspaceChanging.current && !noteAppendBusy && !localDeletionBusy && !questionPreparationBusy && !contextAnalysisBusy);
  const currentModelDescriptor = models.find(item => (item.id || item.model || item.modelId) === (agentGeneration.model || agentState.model));
  const effortChoices = reasoningChoices(currentModelDescriptor);
  const sessionRetention = retentionPreference(settings);
  const [modelDirectoryStatus, setModelDirectoryStatus] = useState<ModelDirectoryStatus>({ loading: false, problem: "" });
  const [modelDirectoryRevision, setModelDirectoryRevision] = useState(0);
  const [connectionService] = useState(() => createAgentConnectionService({
    call,
    workspaceId: getWorkspaceIdentity,
    agentKind: () => selectedAgentKind(latestGenerationSettings.current),
    scopeGeneration: () => currentAgentRouteScope()?.generation ?? agentRouteScope.current.generation,
    busy: () => Boolean(workspaceChanging.current || agentControl.current || agentOperations.current.owner),
    publish: (state, config) => {
      agentDisconnectRequested.current = state.autoConnection?.status === "suppressed";
      latestGenerationSettings.current = config;
      setSettings(config);
      if (state.connectionGeneration !== latestAgentState.current.connectionGeneration || state.backendInstance !== latestAgentState.current.backendInstance) modelDirectoryService.invalidate();
      latestAgentState.current = state;
      setAgentState(state);
      setModels(state.models || []);
      const preference = connectionPreferences(config);
      setAdapter(preference.adapter);
      setConnectionMode(preference.mode);
      setProviderCostsAccepted(preference.acceptProviderCosts === true);
      if (state.autoConnection?.status !== "failed") setAgentIssue(undefined);
      window.dispatchEvent(new CustomEvent("rwb-model-routes-changed"));
    },
    failure: message => setAgentIssue({ attempt: agentConnectionAttempt.current, scope: "connection", message }),
  }));
  const [routeConfirmationService] = useState(() => createAgentRouteConfirmationService({ call, scope: currentAgentRouteScope }));
  const [modelDirectoryService] = useState(() => createAgentModelDirectory({
    scope: () => {
      const scope = currentAgentRouteScope();
      return scope ? { workspaceId: scope.workspaceId, agentKind: scope.kind, selectionGeneration: scope.generation, state: latestAgentState.current } : undefined;
    },
    busy: () => Boolean(workspaceChanging.current || agentControl.current || agentOperations.current.owner || latestAgentState.current.turnId || latestAgentState.current.pendingApprovals),
    call: (workspaceId, operation) => callInWorkspace(workspaceId, operation),
    changed: setModelDirectoryStatus,
    publish: state => {
      latestAgentState.current = state;
      setAgentState(state);
      setModels(state.models);
      setModelDirectoryRevision(value => value + 1);
      window.dispatchEvent(new CustomEvent("rwb-model-routes-changed"));
    },
  }));
  function currentAgentRouteScope(): AgentRouteScope | undefined {
    const workspaceId = getWorkspaceIdentity();
    const kind = selectedAgentKind(latestGenerationSettings.current);
    const scope = agentRouteScope.current;
    if (scope.workspaceId !== workspaceId || scope.kind !== kind) {
      agentRouteScope.current = { workspaceId, kind, generation: scope.generation + 1 };
    }
    if (!workspaceId || workspaceChanging.current) return;
    return { workspaceId, kind, generation: agentRouteScope.current.generation };
  }
  function invalidateAgentRouteScope() {
    agentRouteScope.current.generation++;
    routeConfirmationService.invalidate();
    connectionService.invalidate();
    modelDirectoryService.invalidate();
  }
  useEffect(() => {
    const changed = () => {
      setCaptureImportOpen(false);
      setCaptureTarget(undefined);
      setLocalMode(false);
      setLocalEpoch(n => n + 1);
      invalidateAgentRouteScope();
    };
    window.addEventListener("rwb-feedback-workspace-changed", changed);
    return () => { window.removeEventListener("rwb-feedback-workspace-changed", changed); invalidateAgentRouteScope(); };
  }, [routeConfirmationService, connectionService, modelDirectoryService]);
  async function freshAgentRouteSettings() {
    const original = currentAgentRouteScope();
    if (!original) throw Error("当前工作区尚未就绪，请稍后确认 Agent 路由。");
    const fresh = await callInWorkspace(original.workspaceId, "settings.get");
    const current = currentAgentRouteScope();
    if (!current || current.generation !== original.generation || current.workspaceId !== original.workspaceId || current.kind !== original.kind || selectedAgentKind(fresh) !== original.kind)
      throw Error("工作区或 Agent 已切换，请重新确认当前路由；本次操作尚未发送。");
    assertAgentRouteConfirmed(fresh, original.kind);
    return fresh;
  }
  useEffect(() => {
    if (!ready) { connectionService.invalidate(); return; }
    void connectionService.ensure("startup");
    const focus = () => { void connectionService.ensure("focus"); };
    const visible = () => { if (document.visibilityState === "visible") focus(); };
    window.addEventListener("focus", focus);
    document.addEventListener("visibilitychange", visible);
    return () => { connectionService.invalidate(); window.removeEventListener("focus", focus); document.removeEventListener("visibilitychange", visible); };
  }, [ready, connectionService]);
  useEffect(() => { if (ready && agentVisible) void connectionService.ensure("view"); }, [ready, agentVisible, connectionService]);
  function publishModelSaveObservation(detail: ModelRunSaveObservation) {
    try { window.dispatchEvent(new CustomEvent("rwb-model-save-observation", { detail })); }
    catch { /* Passive observation cannot change the save result. */ }
  }
  function beginModelSaveRetry(source: ModelRunSaveSource): ModelRunSaveOptions {
    source = ["mount", "retry-button", "recheck-button"].includes(source) ? source : "other";
    const options: ModelRunSaveOptions = { source };
    try { options.invocationId = crypto.randomUUID(); } catch { /* Saving remains available without observation identity. */ }
    publishModelSaveObservation({ event: "retry-triggered", source, ...(options.invocationId ? { invocationId: options.invocationId } : {}) });
    return options;
  }
  function endModelSaveRetry(options: ModelRunSaveOptions, outcome: "resolved" | "rejected") {
    publishModelSaveObservation({ event: "retry-ended", source: options.source || "other", outcome,
      ...(options.invocationId ? { invocationId: options.invocationId } : {}) });
  }
  async function retryModelResultSave(source: ModelRunSaveSource = "retry-button") {
    const observation = beginModelSaveRetry(source);
    const workspaceId = getWorkspaceIdentity();
    let returned = false;
    try {
      if (!host.models.retrySave) throw Error("模型结果保存入口不可用。");
      const receipts = await host.models.retrySave(undefined, observation);
      returned = true;
      if (workspaceId !== getWorkspaceIdentity()) return;
      const pending = receipts.find(receipt => receipt.status !== "saved");
      if (pending) throw Error(pending.error || "模型结果仍待保存，请稍后只重试保存。");
      window.dispatchEvent(new CustomEvent("rwb-model-save-changed"));
    } catch (error) {
      if (workspaceId !== getWorkspaceIdentity()) return;
      throw error;
    } finally {
      endModelSaveRetry(observation, returned ? "resolved" : "rejected");
    }
  }
  useEffect(() => {
    setPendingModelSaves([]);
    setModelSaveIssue(ready ? "正在核对模型结果保存状态。" : "");
    if (!ready) return;
    const workspaceId = getWorkspaceIdentity();
    let alive = true;
    const current = () => alive && workspaceId === getWorkspaceIdentity();
    const refresh = () => { void host.models.pendingSaves?.().then(items => { if (current()) { setPendingModelSaves(items); if (!items.length) setModelSaveIssue(""); } }).catch(error => { if (current()) setModelSaveIssue("模型结果保存队列尚未确认，请先恢复保存。" + errorText(error)); }); };
    if (host.models.retrySave) {
      const observation = beginModelSaveRetry("mount");
      void host.models.retrySave(undefined, observation).then(() => { endModelSaveRetry(observation, "resolved"); refresh(); })
        .catch(error => { endModelSaveRetry(observation, "rejected"); if (current()) setError("恢复模型结果保存 · " + errorText(error)); refresh(); });
    }
    window.addEventListener("rwb-model-save-changed", refresh);
    return () => { alive = false; window.removeEventListener("rwb-model-save-changed", refresh); };
  }, [ready, host]);
  useEffect(() => { requestGenerationRevision.current++; ownerGenerationChoices.current.clear(); setAgentRequestGeneration({}); }, [executionAgent]);
  useEffect(() => {
    if (!ready) return;
    const workspaceId = getWorkspaceIdentity();
    let alive = true;
    const saved = (event: Event) => {
      const detail = (event as CustomEvent).detail;
      const objectId = detail?.objectId || detail?.noteId;
      if (!alive || !objectId || detail.workspaceId !== workspaceId || workspaceId !== getWorkspaceIdentity()) return;
      void refreshSavedAgentObject({ ...detail, objectId }, () => alive && workspaceId === getWorkspaceIdentity())
        .catch(problem => { if (alive && workspaceId === getWorkspaceIdentity()) setError("修改已保存，刷新对象 · " + errorText(problem)); });
    };
    window.addEventListener("rwb-agent-object-saved", saved);
    window.addEventListener("rwb-business-artifact-saved", saved);
    window.addEventListener("rwb-notes-changed", saved);
    return () => { alive = false; window.removeEventListener("rwb-agent-object-saved", saved); window.removeEventListener("rwb-business-artifact-saved", saved); window.removeEventListener("rwb-notes-changed", saved); };
  }, [ready]);
  const connectionStatus = presentConnection({
    state: agentState.connected ? agentState : { ...agentState, agentKind: executionAgent, adapter }, attempt: agentConnectionAttempt.current, issue: agentIssue?.feedbackScope && agentIssue.feedbackScope !== feedbackScope ? undefined : agentIssue,
    busy: agentBusy, controlling: agentControl.current, connecting: agentConnecting,
    stage: agentOperations.current.owner?.stage, approvalCount: approvals.length,
    sendBlocked: Boolean(readingSave.error || readingSave.draftConflict || draftResolving || noteAppendBusy || answerSaveBusy),
  });
  skillLogsRef.current = skillLogs;
  workspaceInfoRef.current = workspaceInfo;
  const workspaceNamespace =
    workspaceInfo?.id || settings.dataRoot || "default";
  const migrateDefaultDrafts =
    /[\\/]AppData[\\/]Local[\\/]ResearchWorkbench[\\/]?$/i.test(
      workspaceInfo?.path || settings.dataRoot || "",
    );
  useEffect(() => {
    const resized = () => { setWindowWidth(window.innerWidth); setWindowHeight(window.innerHeight); };
    window.addEventListener("resize", resized);
    return () => window.removeEventListener("resize", resized);
  }, []);
  useEffect(() => {
    if (!palette || commandQuery.trim().length < 2) {
      setCommandRemote([]);
      setCommandLoading(false);
      return;
    }
    let disposed = false;
    const timer = setTimeout(() => {
      setCommandLoading(true);
      void Promise.allSettled([
        call("library.search", { query: commandQuery, limit: 10 }),
        call("notes.search", { query: commandQuery }),
        call("projects.list"),
      ])
        .then((results) => {
          if (disposed) return;
          const rows: Row[] = [];
          results.forEach((r, i) => {
            if (r.status === "fulfilled")
              entries(r.value)
                .filter(
                  (p) =>
                    i !== 2 ||
                    String(p.name)
                      .toLowerCase()
                      .includes(commandQuery.toLowerCase()),
                )
                .slice(0, 10)
                .forEach((row) =>
                  rows.push({
                    id: ["paper-", "note-", "project-"][i] + row.id,
                    label: i === 0 ? paperTitle(row) : row.title || row.name,
                    kind: ["paper", "note", "project"][i],
                    row,
                  }),
                );
          });
          setCommandRemote(rows);
        })
        .finally(() => {
          if (!disposed) setCommandLoading(false);
        });
    }, 250);
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [palette, commandQuery]);
  async function run<T>(
    name: string,
    action: () => Promise<T>,
  ): Promise<T | undefined> {
    const operation = ++operationCount.current;
    setBusy(name);
    setError("");
    setNotice("");
    try {
      return await action();
    } catch (e) {
      setError(name + " · " + errorText(e));
    } finally {
      if (operation === operationCount.current) setBusy("");
    }
  }
  function flash(s: string, target?: { workspaceId: string; noteId: string; title: string }) {
    setNoticeRevision(value => value + 1);
    setNotice(s);
    setSavedNoteLink(target);
  }
  function toggleContextSidebar() {
    setSidebarCollapsed(contextVisible);
    setSidebarPinned(!contextVisible);
  }
  function dismissNotice() {
    setNotice("");
    setSavedNoteLink(undefined);
  }
  async function setAgentGenerationField(key: string, value: string) {
    const current = agentFunctionGenerationOverrides(settings, executionAgent).agent || {};
    const preferences = setAgentFunctionGenerationOverride(settings, executionAgent, "agent", { ...current, [key]: value || null });
    await call("settings.set", { key: agentGenerationPreferencesKey, value: preferences });
    setSettings(current => ({ ...current, [agentGenerationPreferencesKey]: preferences }));
    if (key === "model") setModel(value);
  }
  async function ensureReadingProvider(operationId: string, state: Row) {
    const previousProviderId = readingStore.session?.providerThreadId;
    if (previousProviderId && readingProviderIdentity(readingStore.session) && !sameAgentBackend(readingProviderIdentity(readingStore.session), state))
      throw Error("当前阅读会话属于原 Agent 连接，请切回原连接继续，或新建会话使用当前 Agent。");
    const previousAttempt = previousProviderId ? (readingStore.detail.attempts || [])
      .filter((attempt: Row) => (attempt.providerThreadId || attempt.requestReceipt?.threadId) === previousProviderId)
      .sort((a: Row, b: Row) => String(a.startedAt || "").localeCompare(String(b.startedAt || ""))).at(-1) : undefined;
    const resetOversizedContext = needsFreshReadingContext(previousAttempt);
    const restored = await restoreReadingProvider({ state, session: readingStore.session, messages, replayRequired: historyReplay.current, forceNew: providerResetRequired.current || resetOversizedContext, call,
      retention: state.adapter === "acp" ? "retained" : sessionRetention,
      cwd: readingWorkingDirectory(),
      bind: (id, replay, conversation) => readingStore.bindProvider(id, replay, conversation), guard: () => { agentOperations.current.ensure(operationId); } });
    historyReplay.current = restored.replayRequired;
    if (restored.created) providerResetRequired.current = false;
    if (restored.switched) flash(`已切换到 ${agentName(restored.state)}，本地历史会继续作为上下文。`);
    else if (restored.created && resetOversizedContext) flash("已为本次提问建立新会话，避免继续使用此前过大的输入；本地历史与原会话记录保留。");
    setThreadId(restored.state.threadId || "");
    return restored.state;
  }
  function readingWorkingDirectory() {
    return resolveWorkingDirectory({
      historicalDirectory: readingProviderIdentity(readingStore.session)?.cwd,
      taskDirectory: objectTaskRef.current?.cwd || taskWorkingDirectory,
      projectDirectory: projects.find(project => project.id === currentProjectRef.current)?.workingDirectory,
      feature: executionDirectoryFeature(objectTaskRef.current?.origin || { module: activity }, section),
      settings: latestGenerationSettings.current,
      workspaceDirectory: workspaceInfoRef.current?.path,
    }).path;
  }
  async function restoreLocalReadingState(workspace: Row, enabled: boolean) {
    return readingStore.restore(workspace, enabled && (!providerResetRequired.current || Boolean(workspace.readingSessionId)), session => workspaceReadingSessionMatches(workspace, session));
  }
  async function reviewNoteFiles() {
    if (!(await flushVisibleNote())) return;
    const id = readingStore.session?.noteId;
    if (!id) return;
    const result = await call("notes.projection.status", { id });
    const issue = entries(result)[0];
    const note = entries(await call("notes.list", {})).find(item => item.id === id);
    if (noteReview?.noteId !== id) setProjectionMerge(issue.current?.fileContent ?? issue.current?.databaseContent ?? "");
    setNoteReview({ ...issue, note, operationId: crypto.randomUUID() });
  }
  async function repairNoteFile(resolution?: "file" | "database" | "merge") {
    if (!noteReview) return;
    const id = noteReview.noteId || noteReview.note?.id;
    if (!id) throw Error("没有找到待处理的笔记。");
    const pending = noteReview.request;
    if (pending && resolution && pending.resolution !== resolution) throw Error("前一次处理结果仍待确认，请先重试原选择或刷新当前版本。");
    const request = pending || { id, lifecycleToken: noteReview.lifecycleToken || "", ...(resolution ? { resolution, confirmed: true, operationId: noteReview.operationId, expectedDatabaseHash: noteReview.current?.databaseHash, expectedFileHash: noteReview.current?.fileHash, ...(resolution === "merge" ? { content: projectionMerge } : {}) } : {}) };
    if (request.resolution) setNoteReview(current => current?.noteId === id ? { ...current, request } : current);
    setProjectionResolving(true);
    try {
      const result = await call("notes.projection.repair", request);
      if (readingStore.sessionId) readingStore.noteSaved(readingStore.sessionId, await call("reading.get", { sessionId: readingStore.sessionId }));
      if (result.note) setNote(current => current.id === id ? { ...current, ...result.note } : current);
      const completed = request.resolution ? result.resolved === true : result.status === "saved";
      if (completed) { setNoteReview(undefined); flash(request.resolution ? "笔记文件与数据库已对齐，处理前副本已保留" : "笔记文件副本已保存"); }
      else {
        const refreshed = entries(await call("notes.projection.status", { id }))[0];
        const awaiting = request.resolution && !result.invalidated ? request : undefined;
        setNoteReview({ ...refreshed, note: result.note || noteReview.note, operationId: awaiting?.operationId || crypto.randomUUID(), request: awaiting, message: result.message });
        if (result.localSaved) flash("本地笔记和处理记录已保存，文件副本仍待修复。");
      }
    } finally { setProjectionResolving(false); }
  }
  latestGenerationSettings.current = settings;
  const libraryPreferences = libraryTablePreferences(settings[libraryTablePreferencesKey]);
  const tableLibrary = libraryDisplayMode(settings[libraryDisplayModeKey]) === "table";
  latestLibraryRequest.current = { query, collectionKey: collection, includeSubcollections, status: triage, offset, limit: libraryPageSize, sortField: libraryPreferences.sortField, sortDirection: libraryPreferences.sortDirection };
  latestInput.current = prompt;
  const projectForContext = activity === "projects" ? projects.find(project => project.id === currentProject) : undefined;
  latestReadingInput.current = sessionReadingInput(readingStore.session, { title: objectTask?.title || (projectForContext ? `${projectForContext.name} · 讨论` : inputOwner.kind === "paper" ? paperTitle(section === "workspace" && tab?.paper?.id === inputOwner.id ? tab.paper : selected || { id: inputOwner.id }) : "连续阅读会话"), paperId: inputOwner.kind === "paper" ? inputOwner.id : undefined, providerThreadId: threadId || readingStore.session?.providerThreadId || undefined, scope: { ...agentCtx, ...(projectForContext ? { projectId: projectForContext.id } : {}), ...(objectTask ? { agentTask: objectTask } : {}), ...(commandDraft ? { commandDraft } : {}) }, readerState: objectTask ? { ...readingStore.session?.readerState, layout } : projectForContext ? { active: "", page: 1, layout } : { active: tab?.paper?.id === inputOwner.id ? active : "", page: tab?.paper?.id === inputOwner.id ? page : 1, layout, selection: context?.paperId === inputOwner.id ? context : undefined, attachment: tab?.kind === "pdf" && tab.paper?.id === inputOwner.id ? { paperId: tab.paper.id, attachmentKey: tab.source?.attachmentKey || "local", title: paperTitle(tab.paper), sourceSnapshot: tab.source?.sourceSnapshot } : undefined } }, settings.agentContextBudget);
  if (!draftOwnerInput.current) {
    const savedOwner = readingSessionDraftOwner(readingStore.session, inputOwner.workspaceId, projects);
    draftOwnerInput.current = { owner: savedOwner || inputOwner, text: prompt,
      defaults: readingStore.session ? structuredClone(readingStore.session) : structuredClone(latestReadingInput.current) };
  } else if (inputOwnerReady) draftOwnerInput.current = { owner: inputOwner, text: prompt, defaults: structuredClone(latestReadingInput.current) };
  function changeAgentRequestGeneration(value: GenerationConfig) {
    requestGenerationRevision.current++;
    ownerGenerationChoices.current.set(inputOwnerKey, structuredClone(value));
    setAgentRequestGeneration(value);
  }
  function bindRequestGeneration(requestId: string) {
    const snapshot = generationRequestSnapshot(agentRequestGeneration, inputOwnerKey, requestGenerationRevision.current, requestId);
    requestGenerationSnapshots.current.set(requestId, snapshot);
    return snapshot;
  }
  function confirmRequestGeneration(requestId: string) {
    const snapshot = requestGenerationSnapshots.current.get(requestId);
    requestGenerationSnapshots.current.delete(requestId);
    if (!snapshot || !consumeGenerationRequest({ owner: inputOwnerKey, revision: requestGenerationRevision.current }, snapshot, requestId)) return;
    requestGenerationRevision.current++;
    ownerGenerationChoices.current.set(inputOwnerKey, {});
    setAgentRequestGeneration({});
  }
  const commandContext: CommandContext = {
    workspaceId: getWorkspaceIdentity() || undefined, section, activity,
    origin: { module: activity === "projects" ? "projects" : section === "workspace" && tab?.kind === "pdf" ? "reader" : section === "workspace" && tab?.kind === "note" ? "notes" : "agent", ...(currentProject ? { projectId: currentProject } : {}) },
    contextValue: agentCtx, contextOptions: { ...agentOptions, activePaper: agentOptions.activePaper || (researchPaper ? { paperId: researchPaper.id, title: researchPaper.title } : undefined) },
    checkedPaperIds: checked, currentProject: projects.find(project => project.id === currentProject) as CommandContext["currentProject"],
    currentNote: tab?.kind === "note" && note.id !== "scratch" ? { id: note.id, title: note.title } : undefined,
    objectTask, workingDirectory: readingWorkingDirectory(), generation: agentDisplayedGeneration, ready,
    busy: Boolean(agentBusy || agentState.turnId || questionPreparationBusy || commandPrepareBusy || agentControl.current || workspaceChanging.current || localDeletionBusy || noteAppendBusy || answerSaveBusy || contextAnalysisBusy),
    draftResolving, unsavedConflict: Boolean(readingSave.error || readingSave.draftConflict), agentReady: Boolean(agentState.inferenceReady), selectedAgentKind: executionAgent,
  };
  const commandSkills = useMemo(() => skills.map(skill => {
    const reason = skillAvailability(skill, Boolean(settings.skillDisabled?.[skill.id]), Boolean(agentState.inferenceReady), checked.length || (researchPaper ? 1 : 0), Boolean(agentBusy || agentState.turnId));
    return { id: String(skill.id), name: String(skill.name), packageName: skill.packageName, description: skill.description, revision: skill.revision, treeHash: skill.treeHash,
      routeType: skill.route?.type, parameters: skill.parameters, enabled: skill.enabled, disabled: Boolean(settings.skillDisabled?.[skill.id]),
      availability: reason ? { available: false as const, reason } : { available: true as const } };
  }), [skills, settings.skillDisabled, agentState.inferenceReady, agentBusy, agentState.turnId, checked.length, researchPaper?.id]);
  const commandRegistry = useMemo(() => buildCommandRegistry({ skills: commandSkills, custom: settings.agentCommands, quickPrompts: settings.agentQuickPrompts, templates: commandTemplates,
    navigation: [...nav, ...researchNav, ["summaries", "AI 总结"], ...secondaryNav].map(([id, label]) => ({ id, label })) }), [commandSkills, settings.agentCommands, settings.agentQuickPrompts, commandTemplates]);
  const parsedComposerCommand = parseCommandInput(prompt, commandRegistry.commands);
  const canSubmitComposer = inputOwnerReady && !commandPrepareBusy && (parsedComposerCommand ? commandAvailability(parsedComposerCommand.command, commandContext).available : canSendQuestion);
  useEffect(() => {
    if (!ready) { setCommandTemplates(undefined); return; }
    const owner = getWorkspaceIdentity(); let active = true;
    const refresh = () => { void call("summaries.templates.list").then(result => { if (active && owner === getWorkspaceIdentity()) setCommandTemplates(result.items || []); }).catch(error => { if (active) setError("命令模板索引 · " + errorText(error)); }); };
    refresh(); window.addEventListener("rwb-summary-templates-changed", refresh);
    return () => { active = false; window.removeEventListener("rwb-summary-templates-changed", refresh); };
  }, [ready]);
  async function refreshCommandSkills(owner = getWorkspaceIdentity() || ""): Promise<Row[]> {
    if (!owner || owner !== getWorkspaceIdentity() || workspaceChanging.current) throw Error("Skill 索引所属工作区已变化，请重新读取。");
    const request = ++commandSkillsRequest.current;
    const result = await callInWorkspace(owner, "skills.list");
    if (owner !== getWorkspaceIdentity() || workspaceChanging.current) throw Error("Skill 索引所属工作区已变化，请重新读取。");
    if (request !== commandSkillsRequest.current) throw Error("Skill 索引已有更新的读取，请重新选择命令。");
    const current = entries(result);
    setSkills(current);
    return current;
  }
  async function refreshReadingHistory() {
    const request = ++readingHistoryRequest.current;
    const workspaceId = getWorkspaceIdentity();
    const result = await call("reading.list", {});
    if (request === readingHistoryRequest.current && workspaceId === getWorkspaceIdentity()) setReadingHistory(entries(result));
  }
  function stopSourceWatch(operationId: string) {
    const timer = sourceWatchers.current.get(operationId);
    if (timer) clearInterval(timer);
    sourceWatchers.current.delete(operationId);
  }
  async function finishReadingOperation(operationId: string, status: ReadingAttemptStatus, text: string, extra: Row = {}) {
    const owner = agentOperations.current.owner;
    const sessionId = readingStore.operationSessionId(operationId);
    const current = () => owner?.id === operationId && agentOperations.current.owner === owner &&
      owner.feedbackScope === JSON.stringify([getWorkspaceIdentity(), currentProjectRef.current]) &&
      (!sessionId || readingStore.sessionId === sessionId) && !workspaceChanging.current;
    clearRetry(operationId);
    agentOperations.current.freezeOutput(operationId);
    const existing = operationTerminal.current.get(operationId);
    const finalStatus = existing?.status || status;
    const finalText = existing?.text ?? text;
    const finalError = existing?.text !== undefined ? existing.error : existing?.error || extra.error;
    operationTerminal.current.set(operationId, { status: finalStatus, text: finalText, error: finalError });
    const streamActivity = finishOperationActivity(operationId, finalStatus, { error: finalError, generation: operationReceipts.current.get(operationId)?.generation, modelOutputText: finalText });
    stopSourceWatch(operationId);
    setMessages(previous => previous.map(message => message.role === "assistant" && message.uiOperationId === operationId ? { ...message, text: finalText, status: finalStatus, error: finalError, generation: operationReceipts.current.get(operationId)?.generation } : message));
    const confirmation = await readingStore.finish(operationId, finalStatus, finalText, { ...extra, error: finalError, ...(streamActivity ? { streamActivity } : {}) });
    if (finalStatus !== "completed" && current()) {
      readingStore.draft(latestInput.current, latestReadingInput.current);
      await readingStore.flush();
    }
    if (current()) await refreshReadingHistory().catch(error => {
      if (current()) setError("历史列表刷新失败 · " + errorText(error));
    });
    return confirmation;
  }
  function watchSources(operationId: string) {
    const record = operationRecords.current.get(operationId);
    if (!contextSnapshots(record).length || !agentOperations.current.owns(operationId)) return;
    let checking = false;
    const timer = setInterval(() => {
      if (checking || completingOperations.current.has(operationId) || !agentOperations.current.owns(operationId)) return;
      checking = true;
      void verifySourceSnapshots(call, record?.context).catch(async error => {
        if (!agentOperations.current.owns(operationId) || completingOperations.current.has(operationId)) return;
        const owner = agentOperations.current.owner!;
        const message = "原文来源在生成期间变化，已保留部分回答。" + errorText(error);
        operationTerminal.current.set(operationId, { status: "interrupted", error: message });
        agentOperations.current.cancel(operationId);
        try { await finishReadingOperation(operationId, "interrupted", owner.text, { error: message, sourceChanged: true }); }
        finally { await cancelAgentOperation(operationId); setError(message); }
      }).finally(() => { checking = false; });
    }, 6000);
    sourceWatchers.current.set(operationId, timer);
  }
  async function openHistoricalAttachment(record: ContextRecord | undefined, earlier: ContextRecord[], ref: AttachmentRef, target?: { page?: number; quote?: string; sourceSnapshot?: Row }) {
    const owner = answerReturnOwner(), view = beforeSourceClick.current;
    beforeSourceClick.current = undefined;
    const snapshot = target?.sourceSnapshot || [record, ...earlier].map(item => snapshotForAttachment(projectReadEvidenceRecord(item), ref)).find(Boolean);
    if (!snapshot?.contentSha256 || !snapshot.libraryIdentity || snapshot.paperId !== ref.paperId || snapshot.attachmentKey !== ref.attachmentKey) {
      flash("这条历史引用没有可核验的 PDF 内容版本，请查看保存的原文片段并重新核对附件。");
      return;
    }
    try {
      const [verified] = await verifySourceSnapshots(call, { sourceSnapshots: [snapshot] });
      if (!answerNavigationCurrent(owner, view)) return;
      rememberAnswerReturn(view);
      await openAttachment(ref, target, false, verified);
    } catch (error) { flash("历史引用保留在会话中。" + errorText(error)); }
  }
  function answerReturnOwner() { return JSON.stringify([getWorkspaceIdentity(), readingStore.sessionId]); }
  function answerEvidenceOwner(message?: Row, runId?: string) {
    return JSON.stringify([answerReturnOwner(), message?.id, message?.currentAttemptId || message?.attemptId, runId]);
  }
  function answerNavigationCurrent(owner: string, view?: AnswerReturnView) {
    if (owner !== answerReturnOwner()) return false;
    if (!view?.messageId) return true;
    const message = Array.from(messagesViewport.current?.querySelectorAll<HTMLElement>("[data-message-id]") || []).find(node => node.dataset.messageId === view.messageId);
    return Boolean(message && message.dataset.attemptId === view.attemptId && message.dataset.modelRunId === view.runId);
  }
  function rememberAnswerReturn(view = beforeSourceClick.current) {
    const viewport = messagesViewport.current;
    if (!viewport) return;
    beforeSourceClick.current = undefined;
    const message = view?.messageId && Array.from(viewport.querySelectorAll<HTMLElement>("[data-message-id]")).find(node => node.dataset.messageId === view.messageId);
    if (!view || view.owner !== answerReturnOwner() || !message || message.dataset.attemptId !== view.attemptId || message.dataset.modelRunId !== view.runId) return;
    setAnswerReturn({ view, section, active });
  }
  function returnToAnswer() {
    if (!answerReturn || answerReturn.view.owner !== answerReturnOwner()) { setAnswerReturn(undefined); return; }
    stayAtLatest.current = false; latestAnswerPending.current = false;
    restoringAnswer.current = answerReturn.view;
    setSection(answerReturn.section); setActive(answerReturn.active); setAgentVisible(true);
    requestAnimationFrame(() => { if (messagesViewport.current) restoreAnswerReturn(messagesViewport.current, answerReturn.view, answerReturnOwner()); });
    setAnswerReturn(undefined); beforeSourceClick.current = undefined;
  }
  function refreshAgentBusy() {
    setAgentBusy(
      Boolean(agentOperations.current.owner) || agentControl.current || questionPreparing.current || objectTaskPreparing.current,
    );
  }
  async function refreshAgentEventState(isActive: () => boolean = () => true) {
    const owner = getWorkspaceIdentity();
    if (workspaceChanging.current || !isActive()) return;
    const request = ++agentStateRefreshRequest.current;
    const attempt = agentConnectionAttempt.current;
    const current = () => request === agentStateRefreshRequest.current && attempt === agentConnectionAttempt.current && !workspaceChanging.current && getWorkspaceIdentity() === owner && isActive();
    try {
      const state = await call("agent.state");
      if (!current()) return;
      const generation = latestAgentState.current.connectionGeneration;
      if (typeof generation === "number" && typeof state.connectionGeneration === "number" && state.connectionGeneration < generation) return;
      latestAgentState.current = state;
      setAgentState(state);
      window.dispatchEvent(new CustomEvent("rwb-model-routes-changed"));
      return state;
    } catch (error) {
      if (current())
        setError("Agent 状态读取失败 · " + errorText(error));
    }
  }
  function clearRetry(operationId: string) {
    setRetryOwner(previous => previous?.id === operationId ? undefined : previous);
  }
  function releaseAgentOperation(operationId: string) {
    clearRetry(operationId);
    if (agentOperations.current.release(operationId)) refreshAgentBusy();
  }
  async function withAgentControl<T>(action: () => Promise<T>) {
    if (
      agentOperations.current.owner ||
      objectTaskPreparing.current ||
      agentControl.current ||
      agentState.turnId
    )
      throw Error("Agent 正在准备或执行任务，请结束后再修改连接或恢复会话。");
    agentControl.current = true;
    ++agentStateRefreshRequest.current;
    refreshAgentBusy();
    try {
      return await action();
    } finally {
      agentControl.current = false;
      ++agentStateRefreshRequest.current;
      refreshAgentBusy();
    }
  }
  function publishOperationActivity(operationId: string, activity: AgentStreamActivityState) {
    operationActivity.current.set(operationId, activity);
    const model = operationModelRuns.current.get(operationId);
    if (model && model.workspaceId === getWorkspaceIdentity()) host.models.recordActivity?.(model.runId, activity);
    if (operationActivity.current.size > 200) {
      const expired = [...operationActivity.current.keys()].find(id => id !== agentOperations.current.owner?.id);
      if (expired) { operationActivity.current.delete(expired); operationModelRuns.current.delete(expired); }
    }
  }
  function finishOperationActivity(operationId: string, status: string, metadata: Row = {}) {
    const current = operationActivity.current.get(operationId);
    if (!current) return;
    const activity = finishAgentStreamActivity(current, status, metadata);
    if (!activity) return;
    const outputText = metadata.modelOutputText;
    const observedOutput = current.finishedAt === undefined && typeof outputText === "string" && (outputText.length > 0 || status === "completed");
    const measuredActivity = observedOutput && activity.contextMeter ? { ...activity, contextMeter: { ...activity.contextMeter,
      modelOutput: measureContextInput({ modelOutputText: outputText }).modelOutput } } : activity;
    publishOperationActivity(operationId, measuredActivity);
    setMessages(previous => previous.map(message => message.role === "assistant" && message.uiOperationId === operationId ? { ...message, streamActivity: measuredActivity } : message));
    return measuredActivity;
  }
  function applyAgentEvent(event: Row, operationId: string) {
    const owner = agentOperations.current.owner;
    if (!owner || owner.id !== operationId) return;
    if (completingOperations.current.has(operationId)) return;
    if (operationTerminal.current.has(operationId) && (event.kind === "delta" || (event.kind === "item" && event.method === "item/completed"))) return;
    if (owner.cancelRequested && (event.kind === "delta" || (event.kind === "item" && event.method === "item/completed"))) return;
    const viewSessionId = readingStore.operationSessionId(operationId);
    const inView = () => agentOperations.current.owner === owner && !workspaceChanging.current &&
      owner.feedbackScope === JSON.stringify([getWorkspaceIdentity(), currentProjectRef.current]) &&
      (!viewSessionId || readingStore.sessionId === viewSessionId);
    const decision = reduceAgentEvent(owner, event);
    if (!decision.accepted) return;
    const retry = decision.retry;
    if (retry === true) setRetryOwner(owner);
    else if (retry === false) clearRetry(operationId);
    const previousActivity = operationActivity.current.get(operationId);
    const streamActivity = updateAgentStreamActivity(previousActivity, event, {
      operationId, threadId: owner.threadId, turnId: owner.turnId, adapter: owner.adapter,
    });
    if (streamActivity && streamActivity !== previousActivity) {
      publishOperationActivity(operationId, streamActivity);
      if (operationRecords.current.has(operationId)) readingStore.stream(operationId, owner.text, { streamActivity });
      setMessages(previous => previous.map(message => message.role === "assistant" && message.uiOperationId === operationId ? { ...message, streamActivity } : message));
    }
    const text = decision.text;
    if (text !== undefined) {
      if (activeSkill.current?.operationId === operationId)
        activeSkill.current.text = owner.text;
      readingStore.stream(operationId, owner.text);
      setMessages((previous) =>
        previous.map((message) =>
          message.role === "assistant" && message.uiOperationId === operationId
            ? { ...message, text }
            : message,
        ),
      );
    }
    if (event.kind === "approval")
      setApprovals((previous) => [
        ...previous,
        { ...event, uiOperationId: operationId },
      ]);
    if (event.kind === "approvalResolved")
      setApprovals((previous) =>
        previous.filter((approval) => approval.uiOperationId !== operationId || approval.requestId !== event.requestId),
      );
    if (event.kind === "error") {
      if (isAgentRetry(event)) return;
      const failure = agentFailureFromEvent(event);
      void finishReadingOperation(operationId, "failed", owner.text, { error: failure.message }).catch(error => {
        if (inView()) setError("本地保存失败 · " + errorText(error));
      });
      rejectActiveSkill(failure, operationId);
      // A request made through host.models is reported by the view that made it.
      if (inView() && owner.purpose !== "model" && !owner.cancelRequested) setRequestError({ scope: owner.feedbackScope, id: operationId, message: failure.message });
      // Provider errors may precede a terminal event. Keep ownership until the
      // backend confirms it has no active turn or emits completion/disconnection.
      void refreshAgentEventState(() => agentOperations.current.owns(operationId))
        .then((state) => {
          if (!state || !agentOperations.current.owns(operationId)) return;
          if (!state.turnId) releaseAgentOperation(operationId);
        })
        .catch((e) => { if (inView()) setError("Agent 状态读取失败 · " + errorText(e)); });
    }
    if (event.kind === "completed") {
      completingOperations.current.add(operationId);
      agentOperations.current.freezeOutput(operationId);
      const sessionId = readingStore.operationSessionId(operationId);
      const scopeCurrent = () => owner.feedbackScope === JSON.stringify([getWorkspaceIdentity(), currentProjectRef.current]) &&
        (!sessionId || sessionId === readingStore.sessionId) && !workspaceChanging.current;
      const current = () => agentOperations.current.owner === owner && scopeCurrent();
      const previousReceipt = operationReceipts.current.get(operationId) || {};
      const completionReceipt = { ...previousReceipt,
        ...(event.generation ? { generation: event.generation } : {}),
        ...(event.conversation ? { conversation: event.conversation } : {}),
        ...(event.model ? { model: event.model } : {}),
      };
      operationReceipts.current.set(operationId, completionReceipt);
      void (async () => {
        let failure = owner.overflow
          ? "Agent 身份确认前的事件超过缓冲上限，结果未被标记为完成。"
          : owner.cancelRequested ? "已取消，部分回答已保留。" : agentCompletionError(event, owner.text);
        const nativeStatus = event.status || event.params?.turn?.status;
        let status: ReadingAttemptStatus = failure ? owner.cancelRequested ? "cancelled" : nativeStatus === "interrupted" ? "interrupted" : "failed" : "completed";
        const previousTerminal = operationTerminal.current.get(operationId);
        if (previousTerminal && previousTerminal.status !== "completed") {
          status = previousTerminal.status;
          failure = previousTerminal.error || "此前生成已结束，已有部分回答保留。";
        }
        const initialFailure = failure;
        const cancelled = owner.cancelRequested || status === "cancelled" || ["cancelled", "canceled"].includes(nativeStatus);
        let saveFailure = "";
        const refreshTerminal = () => {
          const terminal = operationTerminal.current.get(operationId);
          if (terminal && terminal.status !== "completed") {
            status = terminal.status;
            failure = terminal.error || "此前生成已结束，已有部分回答保留。";
          } else if (owner.cancelRequested) {
            status = "cancelled";
            failure = "已取消，部分回答已保留。";
          }
          return terminal?.text ?? owner.text;
        };
        if (current() && failure && !cancelled && previousTerminal?.status !== "failed" && owner.purpose !== "model") {
          const detail = event.params?.turn?.error?.message || event.error?.message || event.message;
          const message = nativeStatus === "failed" && typeof detail === "string" && !previousTerminal && !owner.overflow
            ? agentFailureFromEvent({ ...event, message: detail }).message : failure;
          setRequestError({ scope: owner.feedbackScope, id: operationId, message });
        }
        try {
          const record = operationRecords.current.get(operationId);
          const completionBinding = operationModelRuns.current.get(operationId);
          const completionRunId = completionBinding?.runId, completionWorkspaceId = completionBinding?.workspaceId;
          const completionProjectId = record?.context?.projectId;
          const progressive = record?.progressiveProject === true || record?.progressivePaper === true;
          const requireCompletionBinding = () => {
            const binding = operationModelRuns.current.get(operationId);
            if (!completionRunId || !completionWorkspaceId || !sessionId || record?.progressiveProject === true && !completionProjectId ||
              agentOperations.current.owner !== owner || workspaceChanging.current || getWorkspaceIdentity() !== completionWorkspaceId ||
              binding?.runId !== completionRunId || binding.workspaceId !== completionWorkspaceId ||
              operationRecords.current.get(operationId) !== record || record?.context?.projectId !== completionProjectId ||
              readingStore.operationSessionId(operationId) !== sessionId)
              throw Error("原资料完成核验的运行或工作区绑定已变化，回答保留为部分结果。");
          };
          if (record) {
            try { await readingStore.receipt(operationId, completionReceipt, record); }
            catch (error) { saveFailure = errorText(error); }
            refreshTerminal();
          }
          if ((progressive || current()) && !failure && record) {
            try {
              if (record.progressiveProject === true) {
                requireCompletionBinding();
                await verifyPreparedContext(call, record.context, record.question);
                refreshTerminal();
                if (!failure) {
                  requireCompletionBinding();
                  await call("business.tools.project.verify", { workspaceId: completionWorkspaceId, runId: completionRunId, projectId: completionProjectId });
                }
                refreshTerminal();
              }
              if (!failure && record.progressivePaper === true) {
                requireCompletionBinding();
                await call("business.tools.paper.verify", { workspaceId: completionWorkspaceId, runId: completionRunId });
                refreshTerminal();
              }
              if (progressive && !failure) requireCompletionBinding();
              if ((progressive || current()) && !failure) await verifySourceSnapshots(call, record.context);
              refreshTerminal();
              if (progressive && !failure) requireCompletionBinding();
            } catch (error) {
              if ((progressive || current()) && !operationTerminal.current.has(operationId)) {
                status = "interrupted";
                failure = (record.progressiveProject === true ? "项目资料或范围在生成期间变化，回答保留为部分结果。" : "原文版本在生成期间变化，回答保留为部分结果。") + errorText(error);
              }
              refreshTerminal();
            }
          }
          const finalText = refreshTerminal();
          const activity = finishOperationActivity(operationId, status, { error: failure || undefined, generation: completionReceipt.generation, usage: event.usage,
            modelOutputText: finalText });
          let confirmation;
          if (record) {
            try { confirmation = await finishReadingOperation(operationId, status, finalText, { error: failure || undefined, completion: event, ...(activity ? { streamActivity: activity } : {}) }); }
            catch (error) { saveFailure = errorText(error); }
            if (confirmation?.confirmed) saveFailure = "";
            refreshTerminal();
          }
          const running = activeSkill.current;
          if (running?.operationId === operationId) {
            activeSkill.current = undefined;
            if (failure) running.reject(Object.assign(Error(failure), { conversation: completionReceipt.conversation, activity }));
            else running.resolve({ content: finalText, threadId: owner.threadId, source: "agent", generation: completionReceipt.generation, conversation: completionReceipt.conversation, activity });
          }
          if (current() && owner.purpose !== "model") {
            if (saveFailure || record && !confirmation?.confirmed)
              setError("本地保存未确认，回答仍在界面中；请重试保存。" + (saveFailure || confirmation?.error || ""));
            if (failure && !initialFailure && !cancelled)
              setRequestError({ scope: owner.feedbackScope, id: operationId, message: failure });
            else if (!failure && confirmation?.confirmed && !saveFailure) flash("本轮回答与会话笔记已在本地保存");
          }
        } catch (error) {
          rejectActiveSkill(Error(errorText(error)), operationId);
          if (current()) setError("本地保存未完成，回答仍在界面中；请重试保存。" + errorText(error));
        } finally {
          const refresh = current();
          stopSourceWatch(operationId);
          completingOperations.current.delete(operationId);
          releaseAgentOperation(operationId);
          setApprovals(previous => previous.filter(approval => approval.uiOperationId !== operationId));
          if (refresh) void refreshAgentEventState(() => !agentOperations.current.owner && scopeCurrent());
        }
      })();
    }
  }
  async function submitAgentOperation(
    operationId: string,
    args: Row,
    ownConversation = false,
    inputParts?: Parameters<typeof measureContextInput>[0],
    inputObserver?: Parameters<AgentTurnHost["turn"]>[1]["inputObserver"],
  ) {
    await freshAgentRouteSettings();
    setAgentIssue(previous => previous?.scope === "request" ? undefined : previous);
    setRequestError(undefined);
    if (typeof args.text === "string" && new TextEncoder().encode(args.text).byteLength > 128 * 1024)
      throw Error("问题文本超过 128KB，请缩小所选范围。");
    agentOperations.current.sending(operationId);
    const serialized = await call("agent.prompt", { text: args.text, context: args.context });
    await freshAgentRouteSettings();
    const contextMeter = inputObserver?.prepare(serialized.prompt, inputParts) || measureContextInput({ ...inputParts,
      initialText: inputParts?.initialText !== undefined ? inputParts.initialText : serializedMaterialText(serialized.prompt, args.context),
      currentInputText: serialized.prompt });
    agentOperations.current.ensure(operationId);
    if (agentOperations.current.owner?.cancelRequested) throw Error("任务已取消，问题尚未发送。");
    const activity = { ...(operationActivity.current.get(operationId) || beginAgentStreamActivity()), operationId, contextMeter };
    publishOperationActivity(operationId, activity);
    setMessages(previous => previous.map(message => message.role === "assistant" && message.uiOperationId === operationId ? { ...message, streamActivity: activity } : message));
    if (operationRecords.current.has(operationId)) readingStore.stream(operationId, agentOperations.current.owner?.text || "", { streamActivity: activity });
    await freshAgentRouteSettings();
    agentOperations.current.ensure(operationId);
    if (agentOperations.current.owner?.cancelRequested) throw Error("任务已取消，问题尚未发送。");
    const sending = call("agent.send", {
      ...args,
      uiOperationId: operationId,
    });
    inputObserver?.submitted();
    const response = await sending;
    confirmRequestGeneration(operationModelRuns.current.get(operationId)?.runId || operationId);
    response.contextMeter = contextMeter;
    operationReceipts.current.set(operationId, response);
    const buffered = agentOperations.current.bind(operationId, response);
    // Complete the record synchronously before replay can capture its identity.
    if (operationRecords.current.has(operationId)) {
      const newestReceipt = operationReceipts.current.get(operationId) || response;
      const record = withReceipt(operationRecords.current.get(operationId)!, newestReceipt, new Date().toISOString());
      operationRecords.current.set(operationId, record);
      setMessages(previous => previous.map(message => message.role === "assistant" && message.uiOperationId === operationId ? { ...message, contextRecord: record } : message));
    }
    // Drain before storage, then persist any completion fields merged during replay.
    for (const event of buffered) applyAgentEvent(event, operationId);
    const record = operationRecords.current.get(operationId);
    if (record) {
      const newestReceipt = operationReceipts.current.get(operationId) || response;
      await readingStore.receipt(operationId, newestReceipt, record).catch(error => setError("请求已发送，回执保存等待重试；请使用本地保存入口。" + errorText(error)));
    }
    // A request in a conversation of its own does not become the chat's conversation.
    if (!ownConversation)
      setThreadId(response.threadId || response.sessionId || threadId);
    if (
      agentOperations.current.owns(operationId) &&
      agentOperations.current.owner!.cancelRequested
    )
      await cancelAgentOperation(operationId);
    return response;
  }
  async function submissionFailed(operationId: string, failure: Error) {
    if (!agentOperations.current.owns(operationId)) return failure;
    rejectActiveSkill(failure, operationId);
    if (agentOperations.current.owner!.stage === "preparing") {
      releaseAgentOperation(operationId);
      return failure;
    }
    try {
      const state = await refreshAgentEventState(() => agentOperations.current.owns(operationId));
      if (!agentOperations.current.owns(operationId)) return failure;
      if (!state) return Error(failure.message + " 当前任务状态未确认，请断开连接后重试。");
      if (!state.connected || !state.turnId) releaseAgentOperation(operationId);
      else
        return Error(
          failure.message +
            " 当前任务仍在运行；可停止已确认的任务，发送身份未确认时请断开连接后重试。",
        );
    } catch {
      return Error(failure.message + " 当前任务状态未确认，请断开连接后重试。");
    }
    return failure;
  }
  async function cancelAgentOperation(operationId?: string) {
    const owner = agentOperations.current.owner;
    if (owner && (!operationId || owner.id === operationId) && (operationRecords.current.get(owner.id)?.progressiveProject === true || operationRecords.current.get(owner.id)?.progressivePaper === true) && !objectTaskCancelled.current) {
      objectTaskCancelled.current = true;
      await host.models.cancel(operationModelRuns.current.get(owner.id)?.runId || objectTaskRunId.current);
      return;
    }
    if (!owner && (objectTaskPreparing.current || questionPreparing.current) && objectTaskRunId.current && (!operationId || operationId === objectTaskRunId.current)) {
      objectTaskCancelled.current = true;
      await host.models.cancel(objectTaskRunId.current);
      flash("任务准备已取消，输入保留；不会发送新的问题。");
      return;
    }
    if (!owner || (operationId && owner.id !== operationId)) return;
    clearRetry(owner.id);
    agentOperations.current.cancel(owner.id);
    if (!operationTerminal.current.has(owner.id)) operationTerminal.current.set(owner.id, { status: "cancelled", error: "用户取消；输入与部分回答保留。" });
    if (operationRecords.current.has(owner.id)) {
      try { await finishReadingOperation(owner.id, "cancelled", owner.text, { error: operationTerminal.current.get(owner.id)?.error }); }
      catch (error) { setError("取消状态保存待重试 · " + errorText(error)); }
    }
    if (owner.stage === "preparing") {
      rejectActiveSkill(Error("Agent 操作已取消。"), owner.id);
      releaseAgentOperation(owner.id);
      flash("Agent 准备已取消");
      return;
    }
    if (owner.stage === "sending") {
      flash("正在确认发送身份，确认后停止当前任务");
      return;
    }
    try {
      await call("agent.cancel", {
        uiOperationId: owner.id,
        threadId: owner.threadId,
        turnId: owner.turnId,
      });
    } catch (e) {
      if (agentOperations.current.owns(owner.id)) throw e;
    }
    // Interrupt/cancel is a request. The matching terminal event owns release.
    if (agentOperations.current.owns(owner.id))
      flash("已请求停止当前 Agent 任务");
  }
  async function disconnectAgent() {
    if (agentControl.current) throw Error("连接操作正在进行，请结束后再断开。");
    agentDisconnectRequested.current = true;
    connectionService.invalidate();
    ++agentConnectionAttempt.current;
    setAgentIssue(undefined);
    const owner = agentOperations.current.owner;
    agentControl.current = true;
    refreshAgentBusy();
    try {
      if (owner?.stage === "preparing") {
        clearRetry(owner.id);
        agentOperations.current.cancel(owner.id);
        rejectActiveSkill(Error("Agent 连接已断开，准备已取消。"), owner.id);
        releaseAgentOperation(owner.id);
      }
      if (owner && operationRecords.current.has(owner.id)) {
        await finishReadingOperation(owner.id, "interrupted", owner.text, { error: "提供方连接已断开，已有部分回答保留。" })
          .catch(error => setError("部分回答仍等待本地保存，连接将断开；可重试保存。" + errorText(error)));
      }
      await call("agent.disconnect");
      if (owner) {
        rejectActiveSkill(Error("Agent 连接已断开，运行未完成。"), owner.id);
        releaseAgentOperation(owner.id);
      }
      setAgentState({ connected: false });
    } finally {
      agentControl.current = false;
      refreshAgentBusy();
    }
  }
  async function loadLibrary(nextOffset = 0) {
    const request = ++libraryRequest.current;
    await run("读取文献", async () => {
      const result = await call(triage ? "papers" : "library.search", {
        query,
        collectionKey: collection,
        status: triage,
        offset: nextOffset,
        limit: libraryPageSize,
        includeSubcollections,
        sortField: libraryPreferences.sortField,
        sortDirection: libraryPreferences.sortDirection,
      });
      if (request !== libraryRequest.current) return;
      setPapers(entries(result));
      setTotal(result.total ?? entries(result).length);
      setOffset(nextOffset);
      setLibraryCoverageWarning(result.partialCoverage ? "当前结果覆盖不完整，列表仅显示已读取的文献；请刷新后核对。" : result.source === "cache" ? "当前显示工作站缓存；Zotero 文献库可能已有变化。" : "");
      setSourceLabel(
        `${result.source || "Zotero"}${result.cachedAt ? " · " + result.cachedAt : ""}`,
      );
    });
  }
  const [libraryPreferencesSaving, setLibraryPreferencesSaving] = useState(false);
  const [libraryCoverageWarning, setLibraryCoverageWarning] = useState("");
  const libraryPreferencesSaveRef = useRef(false);
  async function saveLibraryPreferences(value: LibraryTablePreferences) {
    if (libraryPreferencesSaveRef.current) throw Error("文献列表设置正在保存，请稍后再试。");
    const owner = getWorkspaceIdentity();
    libraryPreferencesSaveRef.current = true;
    setLibraryPreferencesSaving(true);
    try {
      const next = libraryTablePreferences(value);
      await call("settings.set", { key: libraryTablePreferencesKey, value: next });
      if (owner !== getWorkspaceIdentity()) return;
      setSettings(current => ({ ...current, [libraryTablePreferencesKey]: next }));
    } catch (error) {
      setError("保存文献列表设置 · " + errorText(error));
      throw error;
    } finally { libraryPreferencesSaveRef.current = false; setLibraryPreferencesSaving(false); }
  }
  useEffect(() => {
    void run("恢复工作区", async () => {
      const [savedWorkspace, config, descriptor] = await Promise.all([
        call("workspace.get"),
        call("settings.get"),
        call("workspaces.current").catch(() => undefined),
      ]);
      const workspace = config.restoreWorkspace === false ? {} : savedWorkspace;
      setDeletedDraftNote(noteTabTarget({ source: "workbench", noteId: workspace.deletedDraftNote })?.noteId || "");
      setManualDraftNote(noteTabTarget({ source: "workbench", noteId: workspace.manualDraftNote })?.noteId || "");
      providerResetRequired.current = workspace.providerResetRequired === true;
      setWorkspaceInfo(descriptor);
      setWorkspaceIdentity(descriptor?.id);
      const recovered = restoredWorkspace(workspace.tabs, workspace.active);
      const recoveredTabs = recovered.tabs;
      setTabs(recoveredTabs);
      setClosedTabs(restoredTabs(workspace.closedTabs));
      setActive(recovered.active);
      setSelected(typeof workspace.selected?.id === "string" ? workspace.selected : undefined);
      const restored = recoveredTabs.find(
        (t: Tab) => t.id === recovered.active,
      );
      readingViewRef.current = { active: recovered.active, section: workspace.section || (restored ? "workspace" : "library"), tab: restored };
      if (recovered.unresolved)
        // 0.1.3 did not record which attachment such a tab was reading.
        flash(
          `${recovered.unresolved} 个旧版阅读标签没有记录所读的附件，已改为打开文献详情，请在其中选择要阅读的附件。`,
        );
      if (restored?.kind === "pdf" || restored?.kind === "paper") {
        setSelected(restored.paper);
        setSection("workspace");
      }
      if (restored?.kind === "note" && isNoteReadingTab(restored)) {
        setSelected(restored.paper);
        setSection("workspace");
      } else if (restored?.kind === "note") {
        const notes = entries(
          await call("notes.list", { paperId: restored.paper?.id }),
        );
        const existing =
          notes.find((n) => "note-" + n.id === restored.id) || (!restored.noteTarget ? notes[0] : undefined);
        if (existing) {
          setNote(existing);
          setSelected(restored.paper);
          setSection("workspace");
        }
      }
      setPage(restored?.page || workspace.page || 1);
      setTheme(parseAppearance(workspace.theme));
      const restoredMode = layoutMode(workspace.layout, config.defaultLayout);
      const restoredViews = restoreLayoutViews(workspace.layoutViews, windowWidth);
      const restoredView = restoreCurrentLayoutView(workspace, restoredMode, restoredViews, windowWidth);
      setLayout(restoredMode);
      setLayoutViews(restoredViews);
      applyLayoutView(restoredView);
      const restoredLocation = legacyQaLocation(workspace.section || "library", workspace.activity || "library");
      setActivity(restoredLocation.section === "summaries" ? "summaries" : restoredLocation.activity);
      if (restoredLocation.openAnswers) { setAgentVisible(true); setAnswerHistoryRequest(value => value + 1); }
      setSelectedSkillId(workspace.selectedSkillId || "");
      setSkillUseRequest(undefined);
      setSelectedTaskId(workspace.selectedTaskId || "");
      setSettingsCategory(workspace.settingsCategory || "general");
      setHelpTopic(workspace.helpTopic || "start");
      setCollectionExpandedIds(workspace.collectionExpandedIds || []);
      setBottomPanelVisible(Boolean(workspace.bottomPanelVisible));
      setCollection(workspace.collection || "");
      setIncludeSubcollections(workspace.includeSubcollections !== false);
      setTriage(workspace.triage || "");
      setCurrentProject(workspace.currentProject || "");
      setChecked(workspace.checked || []);
      setPrompt(workspace.prompt || "");
      setMessages(workspace.messages || []);
      setContext(workspace.context);
      setThreadId(workspace.threadId || "");
      if (workspace.section) setSection(restoredLocation.section);
      if (workspace.draft?.content) {
        setNote(workspace.draft);
        setNoteDirty(true);
      }
      setSettings(config);
      setAgentCtx((current) => ({
        ...current,
        budget: parseBudgetId(config.agentContextBudget),
      }));
      setResearchQuestion(
        workspace.researchQuestion ||
          config.researchTopic ||
          descriptor?.defaultResearchTopic ||
          "Bayesian composite strength calibration uncertainty",
      );
      setAdapter(connectionPreferences(config).adapter);
      const defaults = await call("user.defaults");
      setConnectionMode(selectedAgentKind(config) === "claude-code" ? "existing-cli" : config.agentConnectionPreferences?.codex?.mode || config.agentMode || defaults.mode || "subscription");
      setProviderCostsAccepted(
        selectedAgentKind(config) === "claude-code" ? config.agentConnectionPreferences?.["claude-code"]?.acceptProviderCosts === true : config.agentConnectionPreferences?.codex?.acceptProviderCosts ?? config.providerCostsAccepted ?? defaults.acceptProviderCosts ?? false,
      );
      setSessionHistory(config.agentHistory || []);
      const localHistory = await restoreLocalReadingState({ ...workspace, tabs: recoveredTabs, active: recovered.active }, config.restoreWorkspace !== false);
      setReadingHistory(entries(localHistory));
      if (readingStore.sessionId) await refreshReadingHistory();
      if (readingStore.sessionId && !recovered.active && (!workspace.section || workspace.section === "workspace")) await restoreSessionSource(readingStore.detail);
      if (recovered.active) setContext(workspace.context);
      if (workspace.layout) { setLayout(restoredMode); applyLayoutView(restoredView); }
      const restoredReadingTab = readingViewRef.current.tab || restored;
      if (restoredReadingTab?.kind === "pdf" && workspace.sideNote && !workspace.draft?.content) await loadSideNoteForPaper(restoredReadingTab.paper, entries(localHistory), restoredReadingTab.id);
      setSkillLogs(
        (config.skillLogs || []).map((entry: Row) =>
          entry.status
            ? entry.status === "Running"
              ? {
                  ...entry,
                  status: "Failed",
                  error: "上次运行在应用关闭前未完成，请重新运行。",
                }
              : entry
            : {
                ...entry,
                id: entry.time,
                status:
                  entry.result?.status === "awaiting_review"
                    ? "Failed"
                    : "Completed",
                error:
                  entry.result?.status === "awaiting_review"
                    ? "旧记录仅准备了指令，未实际执行 Agent。"
                    : undefined,
              },
        ),
      );
      await refreshCommandSkills(descriptor?.id);
      setReady(true);
      const local = await call("library.collections");
      setCollections(entries(local));
    });
  }, []);
  useLayoutEffect(() => {
    if (!ready || !inputOwner.workspaceId) return;
    if (agentDraftSwitching || activeDraftOwnerKey !== inputOwnerKey) readingStore.invalidateView();
    const request = ++draftOwnerRequest.current;
    const current = () => request === draftOwnerRequest.current && inputOwner.workspaceId === getWorkspaceIdentity() && !workspaceChanging.current;
    if (!draftOwner.current) draftOwner.current = readingSessionDraftOwner(readingStore.session, inputOwner.workspaceId, projects) || inputOwner;
    const previousKey = agentDraftOwnerKey(draftOwner.current);
    if (previousKey === inputOwnerKey || readingSessionMatchesOwner(readingStore.session, inputOwner, projects)) {
      draftOwner.current = inputOwner;
      if (readingStore.sessionId) draftOwnerSessions.current.set(inputOwnerKey, readingStore.sessionId);
      setActiveDraftOwnerKey(inputOwnerKey);
      if (agentDraftSwitching && previousKey === inputOwnerKey && draftOwnerInput.current) {
        setPrompt(draftOwnerInput.current.text);
        setAgentCtx(restoreContextValue(draftOwnerInput.current.defaults.scope, settings.agentContextBudget));
        setContext(draftOwnerInput.current.defaults.readerState?.selection);
      }
      setAgentDraftSwitching(false);
      return;
    }
    const outgoing = draftOwnerInput.current;
    setAgentDraftSwitching(true);
    setPrompt("");
    setContext(undefined);
    setReadingSourceIssue(undefined);
    if (agentBusy || agentState.turnId || questionPreparationBusy || agentControl.current || objectTaskPreparing.current) return;
    void (async () => {
      try {
        if (outgoing && readingSessionMatchesOwner(readingStore.session, outgoing.owner, projects)) {
          readingStore.draft(outgoing.text, outgoing.defaults);
          await readingStore.flush();
          if (readingStore.sessionId) draftOwnerSessions.current.set(agentDraftOwnerKey(outgoing.owner), readingStore.sessionId);
          ownerGenerationChoices.current.set(agentDraftOwnerKey(outgoing.owner), structuredClone(agentRequestGeneration));
        }
        if (!current()) return;
        const result = await activateDraftOwner(readingStore, inputOwner, { history: readingHistory, projects,
          preferredId: draftOwnerSessions.current.get(inputOwnerKey), current,
          defaults: objectTask ? { scope: { ...agentCtx, agentTask: objectTask }, readerState: { active: "", page: 1, layout } } : undefined });
        if (!current() || result.superseded) return;
        draftOwner.current = inputOwner;
        if (result.sessionId) draftOwnerSessions.current.set(inputOwnerKey, result.sessionId);
        requestGenerationRevision.current++;
        setAgentRequestGeneration(ownerGenerationChoices.current.get(inputOwnerKey) || {});
        setActiveDraftOwnerKey(inputOwnerKey);
        setAgentDraftSwitching(false);
        setAgentTask(undefined);
        agentPreview.current = undefined;
        providerResetRequired.current = Boolean(readingStore.session?.providerThreadId);
      } catch (failure) {
        if (current()) { setAgentDraftSwitching(false); setError("切换草稿 · " + errorText(failure)); }
      }
    })();
    return () => { if (draftOwnerRequest.current === request) draftOwnerRequest.current++; };
  }, [ready, inputOwnerKey, agentBusy, agentState.turnId, questionPreparationBusy, agentDraftRetry]);
  useEffect(() => {
    if (!ready || !inputOwnerReady) return;
    readingStore.draft(prompt, latestReadingInput.current);
  }, [ready, inputOwnerReady, prompt, threadId, context, agentCtx, commandDraft, active, page, layout]);
  useEffect(() => () => {
    readingStore.dispose();
    for (const timer of sourceWatchers.current.values()) clearInterval(timer);
  }, []);
  useEffect(() => {
    if (!questionFocusRequest || !ready || !showAgent) return;
    const frame = window.requestAnimationFrame(() => {
      const input = questionInput.current;
      if (!input || input.disabled) return;
      input.focus();
      input.setSelectionRange(input.value.length, input.value.length);
    });
    return () => window.cancelAnimationFrame(frame);
  }, [questionFocusRequest, ready, showAgent]);
  useEffect(() => {
    if (!ready) return;
    const owner = getWorkspaceIdentity();
    const controller = createSourceSyncController({
      call,
      changed: setSourceSyncState,
      blocked: () => workspaceChanging.current || getWorkspaceIdentity() !== owner,
      applied: async result => {
        const request = latestLibraryRequest.current;
        const ticket = ++libraryRequest.current;
        const [list, collectionList] = await Promise.all([call(request.status ? "papers" : "library.search", request), call("library.collections")]);
        if (workspaceChanging.current || getWorkspaceIdentity() !== owner || ticket !== libraryRequest.current) return;
        setPapers(entries(list));
        setTotal(list.total ?? entries(list).length);
        setLibraryCoverageWarning(list.partialCoverage ? "当前结果覆盖不完整，列表仅显示已读取的文献；请刷新后核对。" : list.source === "cache" ? "当前显示工作站缓存；Zotero 文献库可能已有变化。" : "");
        setCollections(entries(collectionList));
        setSourceLabel(list.source === "cache" ? "工作站缓存" : "Zotero 已更新");
        const changes = new Set(result.changedPaperIds || []);
        const paperIds = new Set(latestOpenTabs.current.filter(item => item.paper?.id && changes.has(item.paper.id)).map(item => item.paper!.id));
        if (activeRef.current?.id && changes.has(activeRef.current.id)) paperIds.add(activeRef.current.id);
        const metadata = await Promise.all([...paperIds].map(id => call("paper.get", { paperId: id })));
        if (workspaceChanging.current || getWorkspaceIdentity() !== owner) return;
        const byId = new Map(metadata.map(item => [item.id, item]));
        setSelected(current => current && byId.has(current.id) ? byId.get(current.id) : current);
        setTabs(current => current.map(item => item.paper && byId.has(item.paper.id) ? { ...item, paper: byId.get(item.paper.id), title: item.kind === "paper" ? paperTitle(byId.get(item.paper.id)!) : item.title } : item));
        setDetailRefresh(value => value + 1);
      },
    });
    sourceSync.current = controller;
    void controller.start().catch(error => setSourceSyncState(current => ({ ...current, status: "failed", lastError: errorText(error) })));
    return () => { void controller.stop().catch(() => undefined); if (sourceSync.current === controller) sourceSync.current = undefined; };
  }, [ready, workspaceInfo?.id]);
  useEffect(() => {
    if (!ready) return;
    const owner = getWorkspaceIdentity();
    let live = true;
    setJournalRecords([]);
    const subscription = listen<Row>("journal-refresh-completed", ({ payload }) => {
      if (!live || payload.workspaceId !== owner || owner !== getWorkspaceIdentity() || workspaceChanging.current) return;
      const result = journalRefreshResult(payload, owner, getWorkspaceIdentity());
      if (!result) return;
      const { failed, updated } = result;
      if (result.records.length) setJournalRecords(previous => {
        const byId = new Map(previous.map(record => [record.id, record]));
        for (const record of result.records) byId.set(record.id, record);
        return [...byId.values()];
      });
      const id = `journals:${JSON.stringify(payload.paperIds)}:${updated}:${failed}`;
      if (updated > 0 && failed === 0) publishWorkspaceFeedback(`已更新 ${updated} 本期刊信息。`, { id, workspaceId: owner, kind: "success", label: "期刊后台核对" });
      if (failed > 0) {
        const reason = result.failures.join("；");
        publishWorkspaceFeedback(`${updated > 0 ? `已更新 ${updated} 本期刊；` : ""}${failed} 本期刊核对未完成：${reason} 已保留旧指标及年份；Zotero 同步继续完成。`, { id: id + ":failed", workspaceId: owner, kind: "attention", persistent: false, label: "期刊后台核对" });
      }
    });
    return () => { live = false; void subscription.then(unlisten => unlisten()); };
  }, [ready, workspaceInfo?.id]);
  useEffect(() => {
    if (latestAnswerPending.current) {
      if (showLatestAnswer()) latestAnswerPending.current = false;
    } else if (stayAtLatest.current && messagesViewport.current) messagesViewport.current.scrollTop = messagesViewport.current.scrollHeight;
  }, [messages]);
  useEffect(() => {
    setAnswerExports([]);
    const request = ++answerExportRequest.current;
    const sessionId = readingSave.session?.id;
    const workspaceId = getWorkspaceIdentity();
    if (!ready || !sessionId || !workspaceId) return;
    let active = true;
    void invoke<Row>("execute", { op: "reading.zotero.status", args: { sessionId }, workspaceId }).then(result => {
      if (active && request === answerExportRequest.current && workspaceId === getWorkspaceIdentity() && sessionId === readingStore.sessionId) setAnswerExports(result.items || []);
    }).catch(error => { if (active && request === answerExportRequest.current && workspaceId === getWorkspaceIdentity() && sessionId === readingStore.sessionId) setError("Zotero 保存记录 · " + errorText(error)); });
    return () => { active = false; };
  }, [ready, readingSave.session?.id, workspaceInfo?.id]);
  useEffect(() => {
    if (ready && activity === "library" && !localMode) void loadLibrary(0);
  }, [ready, activity, localMode, collection, triage, includeSubcollections, libraryPreferences.sortField, libraryPreferences.sortDirection]);
  useEffect(() => {
    if (!ready) return;
    if (activity === "skills")
      void run("读取 Skills", async () =>
        refreshCommandSkills(),
      );
    if (activity === "projects")
      void run("读取项目与笔记", async () => {
        const [projectRows, notes] = await Promise.all([
          call("projects.list"),
          call("notes.list"),
        ]);
        setProjects(entries(projectRows));
        setVaultNotes(entries(notes));
      });
    if (activity === "graph")
      void run("读取已存图谱", async () =>
        setSavedGraphs(entries(await call("graph.list"))),
      );
  }, [ready, activity]);
  useEffect(() => {
    if (!ready || section !== "vault" || selectingVaultNote.current || !vaultNotes.length || vaultSelectedNoteId === note.id && vaultNotes.some(item => item.id === note.id)) return;
    const id = vaultNotes.some(item => item.id === vaultSelectedNoteId) ? vaultSelectedNoteId : vaultNotes.some(item => item.id === note.id) ? note.id : vaultNotes[0].id;
    void run("选择研究笔记", () => selectVaultNote(id));
  }, [ready, section, workspaceNamespace, vaultNotes, vaultSelectedNoteId, note.id]);
  useEffect(() => {
    const applied = applyAppearance(document.documentElement, theme, settings.appearance);
    if (appearancePreset(applied).scheme === "light") lastLightAppearance.current = applied;
  }, [theme, settings.appearance]);
  useEffect(() => observeSystemAppearance(document.documentElement), []);
  useEffect(() => {
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId) return;
    void getAllWebviewWindows().then(windows => Promise.all(windows.filter(view => view.label.startsWith("note-reader-")).map(view =>
      emitTo(view.label, "note-reader-appearance", { workspaceId, appearance: theme, appearanceConfig: settings.appearance, fontSize: settings.uiFontSize })))).catch(error => setError("独立笔记外观同步 · " + errorText(error)));
  }, [theme, settings.appearance, settings.uiFontSize]);
  useEffect(() => {
    applyTypography(document.documentElement, settings);
  }, [settings.uiFontSize]);
  useEffect(() => {
    if (!ready) return;
    const timer = setTimeout(() => {
      void call("workspace.set", { value: workspaceSnapshot() }).catch((e) =>
        setError("布局保存 · " + errorText(e)),
      );
    }, 500);
    return () => clearTimeout(timer);
  }, [
    ready,
    tabs,
    closedTabs,
    active,
    page,
    theme,
    leftWidth,
    activity,
    selectedSkillId,
    selectedTaskId,
    settingsCategory,
    helpTopic,
    collectionExpandedIds,
    bottomPanelVisible,
    agentWidth,
    layout,
    layoutViews,
    sidebarCollapsed,
    sidebarPinned,
    agentVisible,
    sideNote,
    collection,
    includeSubcollections,
    triage,
    currentProject,
    checked,
    selected,
    section,
    prompt,
    messages,
    context,
    threadId,
    readingSave.session?.id,
    note,
    noteDirty,
    researchQuestion,
  ]);
  useEffect(() => {
    if (!noteDirty || managedNoteSessionId || noteAppendBusy) return;
    const timer = setTimeout(() => {
      void saveNote();
    }, 900);
    return () => clearTimeout(timer);
  }, [note.content, noteDirty, managedNoteSessionId, noteAppendBusy]);
  useEffect(() => {
    const cleanup = listen<Row>("agent-event", ({ payload: event }) => {
      if (
        workspaceChanging.current ||
        event.workspaceId &&
        workspaceInfoRef.current?.id &&
        event.workspaceId !== workspaceInfoRef.current.id
      )
        return;
      const currentGeneration = latestAgentState.current.connectionGeneration;
      if (typeof currentGeneration === "number" && typeof event.connectionGeneration === "number" && event.connectionGeneration < currentGeneration) return;
      setEvents((prev) => [...prev.slice(-49), event]);
      const received = agentOperations.current.receive(event);
      if (event.kind === "error" && !isAgentRetry(event)) {
        const scopedRequest = received === "accept" && !agentOperations.current.owner?.cancelRequested;
        const connectionError = unscopedAgentFailure(event);
        if (scopedRequest || (connectionError && !agentDisconnectRequested.current))
          setAgentIssue({ attempt: agentConnectionAttempt.current, scope: scopedRequest ? "request" : "connection", feedbackScope: scopedRequest ? agentOperations.current.owner?.feedbackScope : undefined, operationId: scopedRequest ? agentOperations.current.owner?.id : undefined, category: event.category || event.errorType, message: agentFailureFromEvent(event).message });
      }
      if (received === "accept")
        applyAgentEvent(event, agentOperations.current.owner!.id);
      if (received === "ignore" && unscopedAgentFailure(event) && !agentDisconnectRequested.current)
        setError(
          "Agent · " +
            agentFailureFromEvent(event).message,
        );
      if (event.kind === "status") {
        if (event.connected === false && event.errorType && !agentDisconnectRequested.current)
          setAgentIssue({ attempt: agentConnectionAttempt.current, scope: "connection", category: event.errorType, message: event.message || "连接已中断。" });
        if (event.connected === false && agentOperations.current.owner) {
          const operationId = agentOperations.current.owner.id;
          const partial = agentOperations.current.owner.text;
          if (operationRecords.current.has(operationId)) void finishReadingOperation(operationId, "interrupted", partial, { error: "连接中断，已保存部分回答；不会自动重新发送。" }).catch(error => setError("中断记录保存失败 · " + errorText(error)));
          rejectActiveSkill(
            Error("Agent 连接已断开，运行未完成。"),
            operationId,
          );
          releaseAgentOperation(operationId);
        }
        if (event.connected === false) setApprovals([]);
        void refreshAgentEventState();
      }
      if (
        event.kind === "authState" ||
        event.kind === "loginCompleted" ||
        event.kind === "loginCancelled"
      ) {
        void refreshAgentEventState();
        if (event.kind !== "authState") setLoginFlow(undefined);
      }
    });
    const drops = getCurrentWindow().onDragDropEvent((e) => {
      if (e.payload.type === "drop")
        for (const path of e.payload.paths.filter((p) =>
          p.toLowerCase().endsWith(".pdf"),
        ))
          void openLocalPdf(path);
    });
    const key = (e: KeyboardEvent) => keyboardActions.current(e);
    const commands = listen<Row>("desktop-command", ({ payload }) =>
      desktopActions.current(payload.command),
    );
    const uiError = (e: Event) => setError(String((e as CustomEvent).detail));
    window.addEventListener("workbench-error", uiError);
    window.addEventListener("keydown", key);
    return () => {
      void cleanup.then((f) => f());
      void drops.then((f) => f());
      void commands.then((f) => f());
      window.removeEventListener("workbench-error", uiError);
      window.removeEventListener("keydown", key);
    };
  }, []);
  keyboardActions.current = (e) => {
    if (e.defaultPrevented) return;
    const key = e.key.toLowerCase(),
      editing = (e.target as HTMLElement)?.matches(
        'input,textarea,[contenteditable="true"]',
      );
    if (e.key === "Escape") {
      setPalette(false);
      setPaperMenu(undefined);
      return;
    }
    if (e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey && ["1", "2", "3"].includes(key)) {
      e.preventDefault();
      void run("切换布局", () => chooseLayout(({ "1": "reading", "2": "research", "3": "agent" } as Record<string, string>)[key]));
      return;
    }
    const accelerated = acceleratorCommand(e);
    if (accelerated) {
      e.preventDefault();
      runMenuCommand(accelerated);
      return;
    }
    if (!e.ctrlKey) return;
    if (key === "f" && section === "workspace" && tab?.kind === "pdf") {
      e.preventDefault();
      desktopActions.current("edit.find");
      return;
    }
    if (key === "b") {
      e.preventDefault();
      setSidebarCollapsed((v) => !v);
    }
    if (key === "k") {
      e.preventDefault();
      setPalette((v) => !v);
      setCommandQuery("");
    }
    if (key === "o") {
      e.preventDefault();
      void choosePdf();
    }
    if (key === "s" && (section === "workspace" || section === "vault")) {
      e.preventDefault();
      void saveNote();
    }
    if (
      key === "f" &&
      !editing &&
      !(section === "workspace" && tab?.kind === "pdf")
    ) {
      e.preventDefault();
      document
        .querySelector<HTMLInputElement>('main input:not([type="checkbox"])')
        ?.focus();
    }
    if (key === "w" && !editing && section === "workspace") {
      e.preventDefault();
      void closeTab(active);
    }
    if (e.key === "Tab" && tabs.length && !editing) {
      e.preventDefault();
      const index = tabs.findIndex((t) => t.id === active);
      void switchTab(
        tabs[(index + (e.shiftKey ? -1 : 1) + tabs.length) % tabs.length],
      );
    }
    if (key === "t" && e.shiftKey && closedTabs.length) {
      e.preventDefault();
      activate(closedTabs[0]);
      setClosedTabs((prev) => prev.slice(1));
    }
  };
  function activate(t: Tab) {
    noteTabOpenRequest.current++;
    readingViewRef.current = { active: t.id, section: "workspace", tab: t };
    setTabs((prev) =>
      prev.some((x) => x.id === t.id)
        ? prev.map((x) =>
            x.id === t.id
              ? { ...x, ...t, page: x.page || 1 }
              : x.id === active
                ? { ...x, page }
                : x,
          )
        : [
            ...prev.map((x) => (x.id === active ? { ...x, page } : x)),
            { ...t, page: t.page || 1 },
          ],
    );
    setActive(t.id);
    setPage(
      t.id === active
        ? page
        : tabs.find((x) => x.id === t.id)?.page || t.page || 1,
    );
    if (t.paper) setSelected(t.paper);
    setSection("workspace");
  }
  async function switchTab(t: Tab, canActivate = () => true) {
    if (!(await flushVisibleNote()) || !canActivate()) return false;
    if (t.kind === "note" && !isNoteReadingTab(t)) {
      return await openNote(t.paper, t.id);
    }
    activate(t);
    setSourceQuote("");
    if (sideNote && t.kind === "pdf") {
      await loadSideNoteForPaper(t.paper, readingHistory, t.id);
    }
    return true;
  }
  async function closeTab(id: string) {
    if (id === active && !(await flushVisibleNote())) return;
    const removed = tabs.find((t) => t.id === id);
    if (!removed) return;
    noteTabOpenRequest.current++;
    setClosedTabs((prev) =>
      [
        { ...removed, page: id === active ? page : removed.page },
        ...prev.filter((t) => t.id !== id),
      ].slice(0, 12),
    );
    const remaining = tabs.filter((t) => t.id !== id);
    setTabs(remaining);
    if (active === id) {
      const next = remaining.at(-1);
      if (next) {
        readingViewRef.current = { active: next.id, section: "workspace", tab: next };
        setActive(next.id);
        setSelected(next.paper);
        setPage(next.page || 1);
        if (next.kind === "note" && !isNoteReadingTab(next)) await openNote(next.paper, next.id);
      } else {
        readingViewRef.current = { active: "", section: "library" };
        setActive("");
        setSection("library");
      }
    }
  }
  /** Opens the detail page of a paper. Reading starts there, with an attachment the user chose. */
  async function openPaper(p: Row, canActivate = () => true, preserveIdentity = false): Promise<boolean> {
    if (!canActivate()) return false;
    const sourceId = String(paperId(p) || "");
    const owned = sourceId && (papers.some((row) => String(paperId(row) || "") === sourceId) ||
      tabs.some((tab) => tab.paper && String(paperId(tab.paper) || "") === sourceId));
    if (!preserveIdentity && !owned && !/^(zotero-|local-pdf-)/.test(sourceId) && p.doi) {
      const local = await run(
        "匹配本地论文",
        async () => {
          try {
            return entries(
              await call("library.search", { query: p.doi, limit: 10 }),
            ).find(
              (candidate) =>
                candidate.doi?.toLowerCase() === p.doi?.toLowerCase(),
            ) || null;
          } catch (failure) {
            if (canActivate()) throw failure;
            return undefined;
          }
        },
      );
      if (!canActivate() || local === undefined) return false;
      if (local) p = local;
    }
    const id = String(paperId(p) || "");
    const existing = tabs.find((t) => t.id === paperTabId(id));
    if (existing) {
      return switchTab(existing, canActivate);
    }
    if (!(await flushVisibleNote()) || !canActivate()) return false;
    let paper = p;
    if (!papers.some((row) => row.id === id) && !/^(zotero-|local-pdf-)/.test(id)) {
      // A candidate the workbench does not hold (a graph node, a search hit) has no detail page.
      const known = await run("打开文献详情", async () => {
        try {
          return (await call("paper.get", { paperId: id })) as Row;
        } catch {
          return null;
        }
      });
      if (!canActivate() || known === undefined) return false;
      if (!known?.id) {
        setPaperPreview(p);
        flash("这篇文献还不在工作站中，先显示已有的题录信息。");
        return false;
      }
      paper = { ...known, ...p, id: known.id };
    }
    activate({
      id: paperTabId(String(paper.id || id)),
      kind: "paper",
      title: paperTitle(paper),
      paper,
    });
    setSourceQuote("");
    return true;
  }
  async function openPaperById(id: string): Promise<boolean> {
    const owner = getWorkspaceIdentity(), project = currentProjectRef.current;
    const canActivate = () => owner === getWorkspaceIdentity() &&
      project === currentProjectRef.current && !workspaceChanging.current;
    if (!canActivate()) return false;
    try {
      const known =
        papers.find((row) => row.id === id) ||
        tabs.find((t) => t.paper?.id === id)?.paper ||
        (await run("读取文献", async () => {
          try { return await call("paper.get", { paperId: id }); }
          catch (failure) {
            if (canActivate()) throw failure;
            return undefined;
          }
        }));
      if (!canActivate()) return false;
      return known ? await openPaper(known, canActivate, true) : false;
    } catch (failure) {
      if (canActivate()) setError("打开文献 · " + errorText(failure));
      return false;
    }
  }
  /** Opens exactly one attachment of a paper in the reader; never another one in its place. */
  async function openAttachment(
    ref: AttachmentRef,
    target?: { page?: number; quote?: string },
    reopen = false,
    expectedSnapshot?: Row,
  ) {
    const id = pdfTabId(ref.paperId, ref.attachmentKey);
    const existing = tabs.find((t) => t.id === id && t.kind === "pdf");
    if (existing) {
      if (!expectedSnapshot) {
        const checked = await run("核对当前附件", () => call("sources.check", { ...ref, forceHash: true }));
        if (!checked) return false;
        if (!checked.usable || !checked.snapshot) { setError(checked.message || "此附件不可访问，原阅读内容仍然保留。"); return false; }
        expectedSnapshot = checked.snapshot;
      }
      if (!(await switchTab(existing))) return false;
      if (reopen || expectedSnapshot) setTabs(previous => previous.map(item => {
        if (item.id !== id) return item;
        const reload = reopen || Boolean(expectedSnapshot && readerSourceNeedsReload(item.source?.sourceSnapshot, expectedSnapshot));
        return { ...item, source: { ...item.source, ...(expectedSnapshot ? { path: expectedSnapshot.path || item.source?.path, sourceSnapshot: expectedSnapshot } : {}), reloadToken: (item.source?.reloadToken || 0) + (reload ? 1 : 0) } };
      }));
      if (target?.page) setPage(target.page);
      setSourceQuote(target?.quote || "");
      return true;
    }
    if (!(await flushVisibleNote())) return false;
    const opened = await run("打开附件", async () => {
      const resolved = await call("attachments.resolve", ref);
      if (resolved.status !== "resolved" || !resolved.attachment?.key)
        throw Error(resolved.message || "此附件无法打开，请在文献详情中重新选择。");
      const paper: Row =
        papers.find((row) => row.id === ref.paperId) ||
        tabs.find((t) => t.paper?.id === ref.paperId)?.paper ||
        (await call("paper.get", { paperId: ref.paperId }));
      const attachment: Row = resolved.attachment;
      activate({
        id,
        kind: "pdf",
        title: pdfTabTitle(
          paperTitle(paper),
          attachment,
          Number(resolved.pdfCount) || 1,
        ),
        paper,
        // A PDF imported from disk is addressed by its path, as when it was first opened.
        source: { ...(ref.attachmentKey === "local" && attachment.path
            ? { path: attachment.path }
            : { attachmentKey: ref.attachmentKey }), ...(expectedSnapshot ? { sourceSnapshot: expectedSnapshot } : {}) },
        page: target?.page,
      });
      setSourceQuote(target?.quote || "");
      return true;
    });
    return Boolean(opened);
  }
  async function openLocalPdf(path: string) {
    await run("导入工作站 PDF", async () => {
      const result = await call("reader.load", { path });
      const p = {
        id: result.paperId || "local-" + result.sha256,
        title: path.split(/[\\/]/).at(-1),
        path,
      };
      setSelected(p);
      activate({
        id: "pdf-" + p.id,
        kind: "pdf",
        title: p.title!,
        paper: p,
        source: { path },
      });
      setPage(1);
    });
  }
  async function choosePdf() {
    const path = await open({
      multiple: false,
      filters: [{ name: "PDF", extensions: ["pdf"] }],
    });
    if (typeof path === "string") await openLocalPdf(path);
  }
  async function link(href: string, quote = "") {
    const code = parseProjectFileLink(href);
    if (href.startsWith("rwb://project-file/")) {
      if (!code) { flash("代码引用缺少可核验的资料版本或行段。"); return; }
      const owner = getWorkspaceIdentity(), navigationOwner = answerReturnOwner(), view = beforeSourceClick.current;
      beforeSourceClick.current = undefined;
      try {
        const value = await readProjectFileTarget((op, args) => callInWorkspace(owner || "", op, args), code);
        if (owner !== getWorkspaceIdentity() || !answerNavigationCurrent(navigationOwner, view)) return;
        rememberAnswerReturn(view); setProjectFileEvidence(value);
      } catch (error) { flash(errorText(error)); }
      return;
    }
    const noteMatch = href.match(/^rwb:\/\/note\/(.+)/);
    if (noteMatch) {
      await run("打开关联笔记", async () => {
        if (!(await flushVisibleNote())) return;
        const found = entries(await call("notes.list")).find(
          (n) => n.id === decodeURIComponent(noteMatch[1]),
        );
        if (!found) throw Error("此笔记不存在");
        setNote(found);
        noteState.current = found;
        setNoteDirty(false);
        activate({ id: "note-" + found.id, kind: "note", title: found.title, paper: papers.find(item => item.id === found.paperId) || tabs.find(item => item.paper?.id === found.paperId)?.paper,
          noteTarget: { source: "workbench", noteId: found.id, paperId: found.paperId }, noteMode: "edit" });
      });
      return;
    }
    const target = parsePaperLink(href);
    if (target) {
      try {
        if (!(await flushVisibleNote())) return;
        const snapshot = await verifyPaperSourceLink(call, href, tab?.kind === "note" || sideNote);
        const { tab: found } = tabForLink(tabs, target, active);
        const source = quote || (context?.paperId === target.paperId && context?.page === target.page ? context.quote : "");
        if (found) {
          const reload = snapshot && readerSourceNeedsReload(found.source?.sourceSnapshot, snapshot);
          activate(snapshot ? { ...found, source: { ...found.source, path: snapshot.path || found.source?.path, sourceSnapshot: snapshot, reloadToken: (found.source?.reloadToken || 0) + (reload ? 1 : 0) } } : found);
          setPage(target.page);
          setSourceQuote(source);
          return;
        }
        // A link written before attachments were tracked: ask instead of guessing.
        const ref = target.attachmentKey
          ? { paperId: target.paperId, attachmentKey: target.attachmentKey }
          : await picker.pick(
              target.paperId,
              `打开第 ${target.page} 页的原文`,
            );
        if (ref)
          await openAttachment(ref, { page: target.page, quote: source }, false, snapshot);
      } catch (error) { flash("历史引用保留在笔记中。" + errorText(error)); }
      return;
    }
    const paperOnly = href.match(/^rwb:\/\/paper\/([^/?#]+)\/?$/);
    if (paperOnly) {
      let id = "";
      try {
        id = decodeURIComponent(paperOnly[1]);
      } catch {
        return;
      }
      void openPaperById(id);
      return;
    }
    if (/^https?:\/\//i.test(href)) openExternal(href);
  }
  async function saveNote(): Promise<boolean> {
    if (managedNoteSessionId) {
      const registered = managedEditorFlush.current;
      if (registered && registered.noteId === noteState.current.id && registered.sessionId === managedNoteSessionId) return registered.flush();
      if (noteDirty) {
        setError("会话笔记编辑器尚未准备好，草稿已保留；请打开该笔记后保存。");
        return false;
      }
      return true;
    }
    if (noteSavePromise.current) {
      await noteSavePromise.current;
      return saveNote();
    }
    const current = noteState.current;
    if (current.id === "scratch" && !current.content) return true;
    savingNote.current = true;
    const operation = (async () => {
      try {
        const r = await call("notes.save", {
          ...current,
          id: current.id === "scratch" ? undefined : current.id,
          expectedUpdatedAt: current.updatedAt,
        });
        const latest = noteState.current;
        if (
          (latest.id === current.id || current.id === "scratch" && latest.id === r.note.id) &&
          latest.paperId === current.paperId &&
          latest.title === current.title
        ) {
          const merged = { ...r.note, content: latest.content };
          noteState.current = merged;
          setNote(merged);
          noteDirtyRef.current = latest.content !== current.content;
          setNoteDirty(noteDirtyRef.current);
          if (!noteDirtyRef.current && manualDraftNote === current.id) setManualDraftNote("");
          if (latest.content !== current.content)
            setTimeout(() => void saveNote(), 0);
        }
        flash("笔记已保存");
        setDetailRefresh((n) => n + 1);
        void refreshLocalNotes(r.note.id).catch(failure => setError("笔记已保存，列表刷新未完成 · " + errorText(failure)));
        void broadcastNoteSaved(r.note.id, r.note.paperId).catch(failure => setError("笔记已保存，其他窗口尚未收到更新 · " + errorText(failure)));
        return true;
      } catch (e) {
        setError("笔记保存 · " + errorText(e));
        return false;
      } finally {
        savingNote.current = false;
      }
    })();
    noteSavePromise.current = operation;
    try {
      return await operation;
    } finally {
      noteSavePromise.current = undefined;
    }
  }
  async function flushVisibleNote(): Promise<boolean> {
    if (noteAppendBusyRef.current) {
      setError("正在保存人工补充，请等待结果后切换页面。");
      return false;
    }
    if (noteSavePromise.current && !(await noteSavePromise.current)) return false;
    const sync = noteSyncFlush.current;
    if (sync && !(await sync.flush())) return false;
    const registered = managedEditorFlush.current;
    if (registered) return registered.flush();
    return noteDirtyRef.current ? saveNote() : true;
  }
  async function openNote(p = selected, noteTabId?: string) {
    return (await run("打开笔记", async () => {
      if (!(await flushVisibleNote()))
        throw Error("请先处理笔记保存错误，草稿已保留。");
      const available = entries(await call("notes.list", { paperId: p?.id }));
      const existing = noteTabId
        ? available.find((n) => "note-" + n.id === noteTabId)
        : researchNoteForPaper(available, readingHistory, readingStore.session);
      if (noteTabId && [...tabs, ...closedTabs].find(item => item.id === noteTabId)?.noteTarget && !existing)
        throw Error("这条笔记已不可用，可在回收站恢复后重新打开。");
      setNote(
        existing || {
          id: "scratch",
          paperId: p?.id,
          title: (p ? paperTitle(p) + " · " : "") + "研究笔记",
          content: "",
        },
      );
      setNoteDirty(false);
      activate({
        id: existing ? "note-" + existing.id : "note-" + (p?.id || "general"),
        kind: "note",
        title: existing?.title || "研究笔记",
        paper: p,
        ...(existing ? { noteTarget: { source: "workbench" as const, noteId: existing.id, paperId: existing.paperId }, noteMode: "edit" as const } : {}),
      });
      return true;
    })) === true;
  }
  async function openNoteTab(target: NoteReaderTarget) {
    const selectedTarget = noteTabTarget(target);
    const workspaceId = getWorkspaceIdentity();
    if (!selectedTarget || !workspaceId || workspaceChanging.current) throw Error("笔记或工作区身份未确认，请重新打开。");
    if (!(await flushVisibleNote())) return false;
    const request = ++noteTabOpenRequest.current;
    const editVersion = noteEditVersion.current;
    const document = await loadNoteDocument(call, selectedTarget);
    const parentId = document.note.paperId || selectedTarget.paperId;
    const parent = papers.find(item => item.id === parentId) || tabs.find(item => item.paper?.id === parentId)?.paper ||
      (parentId ? await call("paper.get", { paperId: parentId }).catch(() => undefined) : undefined);
    if (request !== noteTabOpenRequest.current || workspaceId !== getWorkspaceIdentity() || workspaceChanging.current || editVersion !== noteEditVersion.current) return false;
    activate({ id: noteTabId(selectedTarget), kind: "note", title: document.note.title || "笔记", paper: parent, noteTarget: selectedTarget, noteMode: "read", reloadToken: Date.now() });
    return true;
  }
  async function openIndependentNote(target: NoteReaderTarget) {
    const selectedTarget = noteTabTarget(target);
    const workspaceId = getWorkspaceIdentity();
    if (!selectedTarget || !workspaceId || workspaceChanging.current || noteWindowsClosing.current || localDeletionBusyRef.current)
      throw Error("当前正在切换或关闭工作区，请稍后重新打开笔记。");
    if (!(await flushVisibleNote())) return;
    if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current || noteWindowsClosing.current) return;
    await openNoteReader(selectedTarget, workspaceId, theme, settings.uiFontSize, settings.appearance);
  }
  async function broadcastNoteSaved(noteId: string, paperId?: string, extra: Row = {}) {
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId) return;
    const windows = await getAllWebviewWindows();
    if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
    const payload = { workspaceId, source: "workbench", noteId, paperId, windowLabel: "main", ...extra };
    await Promise.all(windows.filter(item => /^note-reader-[a-f0-9]{24}$/.test(item.label)).map(item => emitTo(item.label, "note-reader-saved", payload)));
  }
  async function refreshSavedAgentObject(detail: Row, current: () => boolean) {
    if (!current()) return;
    if (detail.noteId || detail.kind === "note" || detail.module === "notes") {
      await refreshLocalNotes(detail.objectId);
      if (!current()) return;
      await broadcastNoteSaved(detail.objectId, detail.paperId);
      if (!current()) return;
    }
    if (detail.module === "projects" || detail.projectId) {
      const found = entries(await callInWorkspace(detail.workspaceId, "projects.list"));
      if (current()) setProjects(found);
    } else if (detail.module === "research") {
      const found = entries(await callInWorkspace(detail.workspaceId, "graph.list"));
      if (current()) setSavedGraphs(found);
    }
  }
  async function refreshLocalNotes(noteId?: string, deleted = false) {
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId || workspaceChanging.current) return;
    const request = ++localNotesRefreshRequest.current;
    const editVersion = noteEditVersion.current;
    const sessionId = readingStore.sessionId;
    const [found, detail, trash] = await Promise.all([
      call("notes.list"),
      sessionId ? call("reading.get", { sessionId }).catch(() => undefined) : Promise.resolve(undefined),
      call("local.trash.list", { kind: "note" }),
    ]);
    if (request !== localNotesRefreshRequest.current || workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
    const notes = entries(found);
    setVaultNotes(notes);
    setDetailRefresh(value => value + 1);
    if (detail && readingStore.sessionId === sessionId) readingStore.noteSaved(sessionId, detail);
    const present = new Set(notes.map(item => item.id));
    const missing = new Set([...latestOpenTabs.current, ...latestClosedTabs.current].flatMap(item =>
      item.noteTarget?.source === "workbench" && item.noteTarget.noteId && !present.has(item.noteTarget.noteId) ? [item.noteTarget.noteId] : []));
    for (const record of entries(trash)) if (!present.has(record.objectId) && [...latestOpenTabs.current, ...latestClosedTabs.current].some(item => isLocalNoteTab(item, record.objectId))) missing.add(record.objectId);
    if (noteId && deleted && !present.has(noteId)) missing.add(noteId);
    for (const id of missing) {
      if (request !== localNotesRefreshRequest.current || workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
      await removeLocalNoteTabs(id);
    }
    if (request !== localNotesRefreshRequest.current || workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
    {
      setTabs(previous => previous.map(item => {
        const local = notes.find(note => isLocalNoteTab(item, note.id));
        const matchingZotero = item.noteTarget?.source === "zotero";
        return local || matchingZotero ? { ...item, title: local?.title || item.title, reloadToken: (item.reloadToken || 0) + 1 } : item;
      }));
      const current = notes.find(item => item.id === noteState.current.id);
      if (current && !noteDirtyRef.current && !savingNote.current && editVersion === noteEditVersion.current) {
        const result = await call("notes.get", { id: current.id });
        if (workspaceId === getWorkspaceIdentity() && request === localNotesRefreshRequest.current && !noteDirtyRef.current && editVersion === noteEditVersion.current && noteState.current.id === current.id) {
          noteState.current = result.note;
          setNote(result.note);
        }
      }
    }
    await refreshReadingHistory();
  }
  async function removeLocalNoteTabs(noteId: string) {
    const workspaceId = getWorkspaceIdentity();
    noteTabOpenRequest.current++;
    const currentView = readingViewRef.current;
    const removedDisplayedNote = noteState.current.id === noteId;
    const remaining = latestOpenTabs.current.filter(item => !isLocalNoteTab(item, noteId));
    const closed = latestClosedTabs.current.filter(item => !isLocalNoteTab(item, noteId));
    const removedActive = latestOpenTabs.current.some(item => item.id === currentView.active && isLocalNoteTab(item, noteId));
    const next = removedActive ? remaining.at(-1) : remaining.find(item => item.id === currentView.active);
    setTabs(remaining);
    latestOpenTabs.current = remaining;
    setClosedTabs(closed);
    latestClosedTabs.current = closed;
    if (savedNoteLink?.noteId === noteId) setSavedNoteLink(undefined);
    if (noteState.current.id === noteId) {
      if (noteDirtyRef.current) {
        setDeletedDraftNote(noteId);
        setError("这条笔记已移入回收站；当前未保存的草稿保留，请恢复笔记后再保存。");
      }
      else {
        const empty = { id: "scratch", title: "研究笔记", content: "" };
        noteState.current = empty;
        setNote(empty);
        noteDirtyRef.current = false;
        setNoteDirty(false);
      }
      setSideNote(false);
    }
    if (removedActive) {
      readingViewRef.current = { active: next?.id || "", section: next ? "workspace" : "vault", tab: next };
      setActive(next?.id || "");
      setSelected(next?.paper);
      setPage(next?.page || 1);
      setSection(next ? "workspace" : "vault");
    }
    await persistNoteShellState({ ...(removedDisplayedNote ? { sideNote: false } : {}), ...(noteDirtyRef.current && noteState.current.id === noteId ? { deletedDraftNote: noteId } : {}) });
    if (workspaceId === getWorkspaceIdentity() && !workspaceChanging.current && removedActive && next?.kind === "note" && !isNoteReadingTab(next) && !noteDirtyRef.current) await openNote(next.paper, next.id);
  }
  async function persistNoteShellState(extra: Row = {}) {
    const view = readingViewRef.current;
    await call("workspace.set", { value: { ...latestWorkspaceSnapshot.current(), tabs: latestOpenTabs.current, closedTabs: latestClosedTabs.current, active: view.active, section: view.section,
      draft: noteDirtyRef.current ? noteState.current : null, ...extra } });
  }
  async function handleNoteWindowEvent(name: string, value: Row) {
    const identity = await checkedNoteWindowEvent(value);
    if (!identity) return;
    const actual = await WebviewWindow.getByLabel(identity.windowLabel);
    if (!actual && !noteWindows.current.has(identity.windowLabel)) return;
    if (name === "note-reader-state") {
      if (identity.closed || !actual) noteWindows.current.set(identity.windowLabel, { ...identity, closed: true });
      else noteWindows.current.set(identity.windowLabel, identity);
      return;
    }
    if (identity.workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) {
      if (name === "note-reader-open-link" || name === "note-reader-open-note") flash("这条笔记属于另一个工作区，请先回到原工作区，再打开本地笔记或原文。");
      return;
    }
    if (name === "note-reader-saved") {
      if (identity.source !== "workbench") return;
      await refreshLocalNotes(identity.noteId, value.deleted === true);
      await broadcastNoteSaved(identity.noteId!, identity.paperId, { deleted: value.deleted === true, restored: value.restored === true });
    } else if (name === "note-reader-open-note") await openNoteTab(identity);
    else if (name === "note-reader-open-link" && typeof value.href === "string") await link(value.href);
  }
  noteWindowEventHandler.current = handleNoteWindowEvent;
  useEffect(() => {
    let active = true;
    const off: Array<() => void> = [];
    for (const name of ["note-reader-state", "note-reader-saved", "note-reader-open-link", "note-reader-open-note"])
      void listen<Row>(name, event => { void noteWindowEventHandler.current(name, event.payload).catch(failure => setError("笔记窗口 · " + errorText(failure))); })
        .then(remove => { if (active) off.push(remove); else remove(); }, failure => { if (active) setError("笔记窗口通知尚未准备好 · " + errorText(failure)); });
    return () => { active = false; off.forEach(remove => remove()); };
  }, []);
  async function closeIndependentNotes(noteId?: string) {
    const workspaceId = getWorkspaceIdentity();
    const onlyLabel = noteId && workspaceId ? await noteWindowLabel({ source: "workbench", noteId }, workspaceId) : undefined;
    await closeNoteWindows({ list: getAllWebviewWindows, find: WebviewWindow.getByLabel, onlyLabel, closed: label => noteWindows.current.delete(label) });
  }
  async function requestLocalDeletion(kind: "note" | "session", id: string) {
    if (localDeletionBusyRef.current || workspaceChanging.current) return;
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId) throw Error("工作区身份尚未确认。");
    if (kind === "session" && (agentBusy || agentState.turnId || agentOperations.current.owner)) throw Error("请先正常停止当前回答并完成本地保存，再删除会话。");
    if (!(await flushVisibleNote())) return;
    await readingStore.flush();
    const result = await call(kind === "note" ? "notes.get" : "reading.get", kind === "note" ? { id } : { sessionId: id });
    const record = kind === "note" ? result.note : result.session;
    if (!record || record.id !== id) throw Error("没有取得这条本地记录，请刷新后重试。");
    if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
    setLocalDeletionError("");
    setLocalDeletion({ kind, workspaceId, record, deleteNote: false });
  }
  async function confirmLocalDeletion() {
    const target = localDeletion;
    if (!target || localDeletionBusyRef.current) return;
    if (target.workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) throw Error("工作区已变化，请重新选择要删除的记录。");
    localDeletionBusyRef.current = true;
    setLocalDeletionBusy(true);
    setLocalDeletionError("");
    try {
      if (!(await flushVisibleNote())) return;
      await readingStore.flush();
      if (target.kind === "session" && (agentBusy || agentState.turnId || agentOperations.current.owner)) throw Error("会话仍在运行，请先正常停止回答并保存。");
      const noteId = target.kind === "note" ? target.record.id : target.record.noteId;
      const removedDisplayedNote = (target.kind === "note" || target.deleteNote) && noteState.current.id === noteId;
      if (noteId && (target.kind === "note" || target.deleteNote)) await closeIndependentNotes(noteId);
      if (target.workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) throw Error("工作区已变化，本次删除没有继续，请回到原工作区重新核对。");
      const result = await call(target.kind === "note" ? "notes.delete" : "reading.delete", target.kind === "note"
        ? { id: target.record.id, expectedUpdatedAt: target.record.updatedAt, confirmed: true }
        : { sessionId: target.record.id, expectedRevision: target.record.revision, deleteNote: target.deleteNote, confirmed: true });
      if (target.workspaceId !== getWorkspaceIdentity()) return;
      setLocalUndo({ workspaceId: target.workspaceId, trashId: result.undo?.trashId || result.trash?.id, kind: target.kind, objectId: target.record.id, noteId, title: target.record.title });
      const deletedCurrentSession = target.kind === "session" && readingStore.sessionId === target.record.id;
      if (target.kind === "session") {
        await readingStore.forgetDeleted(target.record.id, result);
        if (deletedCurrentSession) { providerResetRequired.current = true; setAgentTask(undefined); agentPreview.current = undefined; setContext(undefined); setThreadId(""); }
      }
      if (target.kind === "note" || target.deleteNote) await removeLocalNoteTabs(noteId);
      await refreshLocalNotes();
      if (noteId) await broadcastNoteSaved(noteId, target.record.paperId, { deleted: target.kind === "note" || target.deleteNote });
      setLocalDeletion(undefined);
      flash(target.kind === "session" ? result.noteRetained ? "本地会话已移入回收站，研究笔记已保留。" : "本地会话已移入回收站。" : "工作站笔记已移入回收站，可以撤销。");
      if (target.kind === "session") await persistNoteShellState({ ...(removedDisplayedNote ? { sideNote: false } : {}), ...(deletedCurrentSession ? { readingSessionId: "", messages: [], prompt: "", threadId: "" } : {}) });
    } catch (failure) {
      setLocalDeletionError(errorText(failure));
      throw failure;
    } finally { localDeletionBusyRef.current = false; setLocalDeletionBusy(false); }
  }
  async function openLocalTrash() {
    const workspaceId = getWorkspaceIdentity();
    const result = await call("local.trash.list");
    if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
    setLocalTrash(entries(result));
    setLocalDeletionError("");
    setLocalTrashOpen(true);
  }
  function localTrashSource(record: Row) {
    if (record.kind === "project" || !record.paperId) return "当前工作区";
    const paper = papers.find(item => item.id === record.paperId);
    return paper ? `当前工作区 · 关联文献《${paperTitle(paper)}》` : "当前工作区 · 关联文献（名称未加载）";
  }
  async function performLocalPurge(preview: TrashPurgePreview, action: () => Promise<TrashPurgeOperation>): Promise<TrashPurgeOperation> {
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId || preview.workspaceId !== workspaceId || workspaceChanging.current)
      throw Error("工作区已变化，请重新预览要永久删除的记录。");
    if (localDeletionBusyRef.current || agentOperations.current.owner || agentControl.current || agentState.turnId ||
      objectTaskPreparing.current || answerSaveBusyRef.current || noteAppendBusyRef.current || contextAnalysisSaving.current)
      throw Error("请等待当前回答或保存结束，再永久删除本地记录。");
    const noteIds = new Set(preview.objects.filter(item => item.kind === "note").map(item => item.objectId));
    if (noteDirtyRef.current && noteIds.has(noteState.current.id) || [...noteWindows.current.values()].some(item =>
      item.workspaceId === workspaceId && item.source === "workbench" && item.noteId && noteIds.has(item.noteId) && item.dirty && !item.closed))
      throw Error("所选笔记仍有未保存的草稿，请先保留草稿并关闭笔记窗口，再永久删除。");
    localDeletionBusyRef.current = true; setLocalDeletionBusy(true);
    try {
      if (!deletedDraftNote && !(await flushVisibleNote())) throw Error("当前笔记尚未保存，本次永久删除没有继续。");
      await readingStore.flush();
      for (const noteId of noteIds) await closeIndependentNotes(noteId);
      if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) throw Error("工作区已变化，本次永久删除没有继续。");
      return await action();
    } finally { localDeletionBusyRef.current = false; setLocalDeletionBusy(false); }
  }
  async function refreshAfterLocalPurge(result: TrashPurgeOperation) {
    const workspaceId = getWorkspaceIdentity();
    if (!result.databaseDeleted || workspaceId !== result.workspaceId || workspaceChanging.current) return;
    for (const object of result.objects) {
      if (object.kind === "session") {
        const current = readingStore.sessionId === object.objectId;
        await readingStore.forgetDeleted(object.objectId, { status: "deleted", sessionId: object.objectId });
        if (current) { providerResetRequired.current = true; setAgentTask(undefined); agentPreview.current = undefined; setContext(undefined); setThreadId(""); }
      }
      if (object.kind === "note") {
        await removeLocalNoteTabs(object.objectId);
        await broadcastNoteSaved(object.objectId, undefined, { deleted: true, permanentlyDeleted: true });
      }
    }
    if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
    setLocalUndo(previous => previous && result.trashIds.includes(previous.trashId) ? undefined : previous);
    const [trash, projects] = await Promise.all([callInWorkspace(workspaceId!, "local.trash.list"), callInWorkspace(workspaceId!, "projects.list")]);
    if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
    setLocalTrash(entries(trash)); setProjects(entries(projects));
    if (result.objects.some(object => object.kind === "project" && object.objectId === currentProjectRef.current)) selectProjectContext("");
    await refreshReadingHistory(); await refreshLocalNotes();
    flash(result.status === "partial" ? "所选本地数据已永久删除，部分受管文件仍等待清理。" : "所选本地记录已永久删除。");
  }
  async function restoreLocalRecord(record: Row) {
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId || workspaceChanging.current) throw Error("工作区正在切换，请稍后恢复。");
    if (record.workspaceId && record.workspaceId !== workspaceId) throw Error("请回到原工作区再恢复这条记录。");
    if (localDeletionBusyRef.current) return;
    localDeletionBusyRef.current = true;
    setLocalDeletionBusy(true);
    setLocalDeletionError("");
    try {
      if (!deletedDraftNote && !(await flushVisibleNote())) return;
      const result = await call("local.trash.restore", { trashId: record.trashId || record.id, confirmed: true });
      if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
      const kind = result.kind || record.kind;
      if (kind === "project") setProjects(entries(await call("projects.list")));
      const objectId = result.objectId || record.objectId;
      const restoredSession = kind === "session" && !result.noteId && !record.noteId ? await call("reading.get", { sessionId: objectId }) : undefined;
      const noteId = kind === "note" ? objectId : result.noteId || result.note?.id || restoredSession?.session?.noteId || record.noteId;
      let retainedPlainDraft = false;
      if (noteId && noteState.current.id === noteId && noteDirtyRef.current) {
        retainedPlainDraft = true;
        setManualDraftNote(noteId);
        const saved = await call("notes.get", { id: noteId });
        if (saved.note?.id === noteId && workspaceId === getWorkspaceIdentity() && noteState.current.id === noteId) {
          const retained = { ...saved.note, content: noteState.current.content };
          noteState.current = retained;
          setNote(retained);
        }
      }
      await refreshLocalNotes();
      if (noteId === deletedDraftNote) setDeletedDraftNote("");
      if (noteId) await broadcastNoteSaved(noteId, record.paperId, { restored: true });
      setLocalUndo(undefined);
      setLocalTrash(entries(await call("local.trash.list")));
      flash("本地记录已恢复，可以重新打开。", kind === "note" ? { workspaceId: workspaceId!, noteId: objectId, title: record.title || "笔记" } : undefined);
      await persistNoteShellState({ ...(noteId === deletedDraftNote ? { deletedDraftNote: "" } : {}), ...(retainedPlainDraft ? { manualDraftNote: noteId } : {}) });
    } catch (failure) {
      setLocalDeletionError(errorText(failure));
      throw failure;
    } finally { localDeletionBusyRef.current = false; setLocalDeletionBusy(false); }
  }
  async function loadSideNoteForPaper(p?: Row, history = readingHistory, targetTabId = active) {
    const request = ++sideNoteLoadRequest.current;
    const workspaceId = getWorkspaceIdentity();
    const editVersion = noteEditVersion.current;
    const noteBeforeRead = { id: noteState.current.id, paperId: noteState.current.paperId, content: noteState.current.content, updatedAt: noteState.current.updatedAt };
    const available = entries(await call("notes.list", { paperId: p?.id }));
    if (request !== sideNoteLoadRequest.current || workspaceId !== getWorkspaceIdentity() || readingViewRef.current.active !== targetTabId || readingViewRef.current.section !== "workspace") return false;
    if (editVersion !== noteEditVersion.current || noteAppendBusyRef.current || Object.entries(noteBeforeRead).some(([key, value]) => noteState.current[key] !== value)) {
      flash("笔记加载期间出现新输入，已保留当前草稿；保存后可重新打开本篇笔记。");
      return false;
    }
    const session = readingStore.session;
    const found = readingSessionPaperId(session) === p?.id
      ? available.find(note => note.id === session?.noteId) || researchNoteForPaper(available, history, session)
      : researchNoteForPaper(available, history, session);
    const value = found || { id: "scratch", paperId: p?.id, title: (p ? paperTitle(p) + " · " : "") + "研究笔记", content: "" };
    noteState.current = value;
    setNote(value);
    setNoteDirty(false);
    return true;
  }
  async function appendNote(text: string, paper?: Row) {
    if (noteAppendBusyRef.current) throw Error("正在保存摘录，请等待本次结果。");
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId || workspaceChanging.current) throw Error("工作区正在准备，请稍后保存摘录。");
    const p = paper || activeRef.current;
    const displayedSession = visibleSessionNote({ note: noteState.current, visible: section === "workspace" && (sideNote && tab?.kind === "pdf" || tab?.kind === "note" && !isNoteReadingTab(tab)), paperId: p?.id, history: readingHistory, current: readingStore.session });
    noteAppendBusyRef.current = true;
    setNoteAppendBusy(true);
    try {
      if (displayedSession) {
        const result = await appendHumanContent(displayedSession.id, text);
        const title = result.note?.title || note.title || "会话笔记";
        flash(`已加入《${title}》的人工补充${result.projection?.status === "failed" ? "，文件副本待修复" : ""}`, { workspaceId, noteId: result.note.id, title });
        return;
      }
      const available = entries(await call("notes.list", { paperId: p?.id }));
      const stored = researchNoteForPaper(available, readingHistory, readingStore.session) || { paperId: p?.id, title: (p ? paperTitle(p) + " · " : "") + "研究笔记", content: "" };
      const visible = noteState.current.paperId === p?.id && !sessionForNote(noteState.current.id, readingHistory, readingStore.session);
      const scratchDraft = visible && noteState.current.id === "scratch" && Boolean(noteState.current.content);
      if (visible && (noteDirty || scratchDraft) && !(await saveNote())) throw Error("笔记保存失败，草稿已保留。");
      if (scratchDraft && noteState.current.id === "scratch") throw Error("草稿笔记的保存标识尚未确认，未覆盖其他研究笔记；当前内容已保留。");
      const current = visible && noteState.current.id !== "scratch" ? noteState.current : stored;
      const content = appendUniqueExcerpt(current.content || "", text);
      if (content === current.content && current.id) {
        flash(`这段证据已在《${current.title}》中`, { workspaceId, noteId: current.id, title: current.title });
        return;
      }
      const result = await call("notes.save", { ...current, expectedUpdatedAt: current.updatedAt, content });
      if (workspaceId !== getWorkspaceIdentity()) return;
      const latest = noteState.current;
      if (visible && latest.paperId === p?.id && (latest.id === current.id || (latest.id === "scratch" && (!current.id || !latest.content)))) {
        const scratchUsesStored = latest.id === "scratch" && Boolean(current.id);
        const latestContent = scratchUsesStored || latest.content === current.content ? content : appendUniqueExcerpt(latest.content || "", text);
        noteState.current = { ...result.note, content: latestContent };
        setNote(noteState.current);
        setNoteDirty(latestContent !== result.note.content);
      }
      setDetailRefresh(value => value + 1);
      flash(`原文和页码已加入《${result.note.title}》`, { workspaceId, noteId: result.note.id, title: result.note.title });
    } finally {
      noteAppendBusyRef.current = false;
      setNoteAppendBusy(false);
    }
  }

  async function appendHumanContent(sessionId: string, text: string) {
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId || workspaceChanging.current) throw Error("工作区正在切换，人工内容已保留。");
    const isActive = () => workspaceId === getWorkspaceIdentity() && !workspaceChanging.current;
    const scopedCall: typeof call = (op, args = {}) => {
      if (!isActive()) return Promise.reject(Error("原工作区已切换，未继续写入人工补充。"));
      return invoke("execute", { op, args, workspaceId });
    };
    const editor = humanAppendEditors.current.get(`${workspaceId}:${sessionId}`);
    const result = editor ? await editor(text) : await appendSessionHumanContent(scopedCall, sessionId, text, { isActive });
    if (!isActive()) throw Error("保存属于原工作区，请回到该工作区核对；当前内容已保留。");
    if (!result.note?.id || result.note.sessionId !== sessionId) throw Error("尚未确认人工补充保存结果，请核对该会话笔记。");
    readingStore.noteSaved(sessionId, result);
    if (noteState.current.id === result.note.id && !managedEditorFlush.current) {
      noteState.current = result.note;
      setNote(result.note);
    }
    await refreshReadingHistory().catch(error => setError("人工补充已保存，历史刷新失败 · " + errorText(error)));
    return result;
  }

  function thoughtKey(messageId: string) {
    return `rwb:reading-thought:${encodeURIComponent(getWorkspaceIdentity() || workspaceNamespace)}:${encodeURIComponent(readingStore.sessionId)}:${encodeURIComponent(messageId)}`;
  }
  function editThought(key: string, text: string) {
    thoughtDraftsRef.current = { ...thoughtDraftsRef.current, [key]: text };
    setThoughtDrafts(thoughtDraftsRef.current);
    try {
      if (text) localStorage.setItem(key, text);
      else localStorage.removeItem(key);
    } catch { setThoughtError("当前想法仍在输入区，暂时无法保存恢复副本；请保持窗口打开并保存到人工补充。"); }
  }
  function openReadingThought(messageId: string) {
    setThoughtError("");
    const key = thoughtKey(messageId);
    if (!Object.prototype.hasOwnProperty.call(thoughtDraftsRef.current, key)) {
      try { editThought(key, localStorage.getItem(key) || ""); }
      catch { setThoughtError("无法读取想法恢复副本，可以在当前输入区继续记录。"); }
    }
    setOpenThought(current => current === key ? "" : key);
  }
  async function saveReadingThought(message: Row) {
    const key = thoughtKey(message.id);
    const text = thoughtDraftsRef.current[key] || "";
    const sessionId = readingStore.sessionId;
    if (!text.trim() || !sessionId || noteAppendBusyRef.current) return;
    noteAppendBusyRef.current = true;
    setNoteAppendBusy(true);
    setThoughtError("");
    try {
      const result = await appendHumanContent(sessionId, `### 我的想法\n\n${text}`);
      if (thoughtDraftsRef.current[key] === text) editThought(key, "");
      setOpenThought("");
      const workspaceId = getWorkspaceIdentity()!;
      flash(`想法已保存到《${result.note.title}》的人工补充`, { workspaceId, noteId: result.note.id, title: result.note.title });
    } catch (error) { setThoughtError(errorText(error)); }
    finally { noteAppendBusyRef.current = false; setNoteAppendBusy(false); }
  }
  async function connectAgent() {
    try { await freshAgentRouteSettings(); }
    catch (error) { setAgentIssue({ attempt: agentConnectionAttempt.current, scope: "connection", message: errorText(error) }); return false; }
    const attempt = ++agentConnectionAttempt.current;
    agentDisconnectRequested.current = false;
    setAgentIssue(undefined);
    setAgentConnecting(true);
    try {
      const connected = await run(`连接 ${agentName(executionAgent)}`, async () => {
        const result = await connectionService.ensure("explicit");
        if (!result) throw Error("当前任务或工作区操作尚未结束，无法连接。");
        if (result.autoConnection?.status === "failed") throw Error(result.autoConnection.reason || "Agent 连接失败。");
        return true;
      });
      return connected === true;
    } finally {
      if (attempt === agentConnectionAttempt.current) setAgentConnecting(false);
    }
  }
  async function setSessionRetention(value: string) {
    if (agentBusy || agentState.turnId || summaryBusy(host))
      throw Error("请等待当前任务结束后，再修改新会话的保留方式。");
    if (value !== "retained" && value !== "temporary") throw Error("未知的会话保留方式。");
    const next = await routeConfirmationService.patch(routeConfirmationService.capture(), { sessionRetention: value });
    publishRouteSettings(next);
  }

  function publishRouteSettings(next: Row) {
    latestGenerationSettings.current = next;
    setSettings(next);
    const preference = connectionPreferences(next);
    setAdapter(preference.adapter); setConnectionMode(preference.mode); setProviderCostsAccepted(preference.acceptProviderCosts === true);
  }
  async function confirmAgentRoute() {
    const token = routeConfirmationService.capture();
    const mode = executionAgent === "claude-code" ? "existing-cli" : connectionMode;
    const costs = mode === "subscription" ? false : providerCostsAccepted === true;
    const accepted = await confirmNative(`保存 ${agentName(executionAgent)} 的 ${mode === "subscription" ? "订阅" : "现有 CLI"} 路由；费用许可${costs ? "启用" : "未启用"}。保存并准确读回后连接？`, { title: "确认 Agent 路由", kind: "info" });
    if (!accepted) return;
    const next = await routeConfirmationService.save(token, { mode, adapter: executionAgent === "claude-code" ? "claude-cli" : adapter, acceptProviderCosts: costs });
    if (!routeConfirmationService.current(token)) return;
    publishRouteSettings(next);
    flash("Agent 路由已保存并读回，正在连接。");
    await connectionService.ensure("settings");
  }

  async function chooseExecutionAgent(kind: string) {
    if (kind !== "codex" && kind !== "claude-code") return;
    await withAgentControl(() => applyExecutionAgentSelection(kind));
    await connectionService.ensure("settings");
    flash(`已选择 ${agentName(kind as "codex" | "claude-code")}，新任务使用此配置。已有会话保留原身份。`);
  }
  async function applyExecutionAgentSelection(kind: "codex" | "claude-code") {
      invalidateAgentRouteScope();
      const token = routeConfirmationService.capture();
      let currentSettings = await callInWorkspace(token.workspaceId, "settings.get");
      if (!routeConfirmationService.current(token)) throw Error("工作区或 Agent 已切换，身份选择尚未保存。");
      if (agentRouteConfirmation(currentSettings).status === "confirmed") {
        const saved = connectionPreferences(currentSettings);
        currentSettings = await routeConfirmationService.save(token, { adapter: saved.adapter, mode: saved.mode, acceptProviderCosts: saved.acceptProviderCosts === true });
      }
      if (!routeConfirmationService.current(token)) throw Error("工作区或 Agent 已切换，身份选择尚未保存。");
      await callInWorkspace(token.workspaceId, "settings.set", { key: "agentKind", value: kind });
      if (!routeConfirmationService.current(token)) throw Error("身份选择已保存，但回执已过期，请刷新当前工作区。");
      const next = { ...currentSettings, agentKind: kind };
      latestGenerationSettings.current = next;
      invalidateAgentRouteScope();
      const targetToken = routeConfirmationService.capture();
      const target = connectionPreferences(next, kind);
      if (agentRouteConfirmation(next, kind).status === "confirmed") await callInWorkspace(targetToken.workspaceId, "settings.set", { key: "agentAdapter", value: target.adapter });
      const readback = await callInWorkspace(targetToken.workspaceId, "settings.get");
      if (!routeConfirmationService.current(targetToken) || selectedAgentKind(readback) !== kind) throw Error("身份选择已保存，但当前路由已改变，请刷新后连接。");
      publishRouteSettings(readback);
      setAgentRequestGeneration({});
      setModel("");
      window.dispatchEvent(new CustomEvent("rwb-model-routes-changed"));
  }

  async function saveAgentRequestDefaults() {
    const preferences = setAgentFunctionGenerationOverride(settings, executionAgent, "agent", agentDisplayedGeneration);
    await call("settings.set", { key: agentGenerationPreferencesKey, value: preferences });
    await call("settings.set", { key: "agentAnswerDefaultKind", value: executionAgent });
    setSettings(current => ({ ...current, [agentGenerationPreferencesKey]: preferences, agentAnswerDefaultKind: executionAgent }));
    changeAgentRequestGeneration({}); flash(`已保存 ${agentName(executionAgent)} 的问答默认设置。`);
  }

  async function setAgentConnectionMode(mode: string) {
    await withAgentControl(async () => {
      const token = routeConfirmationService.capture();
      setConnectionMode(mode); setProviderCostsAccepted(false);
      const fresh = await callInWorkspace(token.workspaceId, "settings.get");
      if (!routeConfirmationService.current(token)) throw Error("工作区或 Agent 已切换，模式草稿尚未保存。");
      if (agentRouteConfirmation(fresh).status !== "confirmed") return;
      const next = await routeConfirmationService.save(token, { mode, adapter, acceptProviderCosts: false });
      publishRouteSettings(next);
      if (executionAgent === "codex") {
        try { await callInWorkspace(token.workspaceId, "settings.set", { key: "agentMode", value: mode }); }
        catch (error) {
          const readback = await callInWorkspace(token.workspaceId, "settings.get");
          if (routeConfirmationService.current(token)) publishRouteSettings(readback);
          throw Error("Agent 路由已保存；旧版模式保存失败：" + errorText(error));
        }
      }
    });
    await connectionService.ensure("settings");
  }

  async function setAgentAdapter(value: string) {
    if (!["app-server", "acp"].includes(value)) throw Error("未知 Agent 协议。");
    await withAgentControl(async () => {
      const token = routeConfirmationService.capture();
      setAdapter(value);
      const fresh = await callInWorkspace(token.workspaceId, "settings.get");
      if (!routeConfirmationService.current(token)) throw Error("工作区或 Agent 已切换，协议草稿尚未保存。");
      if (agentRouteConfirmation(fresh).status !== "confirmed") return;
      const next = await routeConfirmationService.patch(token, { adapter: value });
      publishRouteSettings(next);
      try { await callInWorkspace(token.workspaceId, "settings.set", { key: "agentAdapter", value }); }
      catch (error) {
        const readback = await callInWorkspace(token.workspaceId, "settings.get");
        if (routeConfirmationService.current(token)) publishRouteSettings(readback);
        throw Error("Agent 路由已保存；旧版协议保存失败：" + errorText(error));
      }
    });
    await connectionService.ensure("settings");
  }

  async function acceptAgentProviderCosts(value: boolean) {
    const token = routeConfirmationService.capture();
    setProviderCostsAccepted(value);
    const fresh = await callInWorkspace(token.workspaceId, "settings.get");
    if (!routeConfirmationService.current(token)) throw Error("工作区或 Agent 已切换，费用草稿尚未保存。");
    if (agentRouteConfirmation(fresh).status !== "confirmed") return;
    publishRouteSettings(await routeConfirmationService.patch(token, { acceptProviderCosts: value }));
    await connectionService.ensure("settings");
  }

  async function startAgentLogin() {
    const token = routeConfirmationService.capture();
    await freshAgentRouteSettings();
    if (connectionMode !== "subscription" || adapter !== "app-server") throw Error("当前连接由已有提供方管理登录。");
    if (!agentState.connected && !await connectAgent()) throw Error("Agent 尚未连接，登录尚未启动。");
    await freshAgentRouteSettings();
    if (!routeConfirmationService.current(token)) throw Error("工作区或 Agent 已切换，登录尚未启动。");
    const flow = await callInWorkspace(token.workspaceId, "agent.login.start", { type: "chatgpt" });
    if (!routeConfirmationService.current(token)) return;
    setLoginFlow(flow);
    if (flow.authUrl) {
      const url = new URL(flow.authUrl);
      if (url.protocol !== "https:" || !(url.hostname === "auth.openai.com" || url.hostname.endsWith(".openai.com") || url.hostname === "chatgpt.com"))
        throw Error("官方登录地址未通过验证");
      await openUrl(flow.authUrl);
    }
  }

  function connectionAction(action: ConnectionAction) {
    if (action === "connect") void connectAgent();
    else if (action === "refresh") void run("刷新连接状态", () => withAgentControl(async () => {
      if (agentState.connected && adapter === "app-server") await call("agent.auth.refresh");
      await refreshAgentEventState();
    }));
    else if (action === "login") void run("官方 ChatGPT 登录", startAgentLogin);
    else if (action === "stop") void run("停止当前任务", () => cancelAgentOperation());
    else if (action === "approvals") { setAgentVisible(true); setContextCloseKey(value => value + 1); }
    else { setSettingsCategory("diagnostics"); void selectSection("diagnostics"); }
  }
  async function openAgentTask(input: AgentTaskContext) {
    const workspaceId = getWorkspaceIdentity() || "";
    const task = savedAgentTask(input, workspaceId);
    if (!task || workspaceChanging.current) throw Error("任务上下文不完整或工作区已切换，请从目标对象重新打开。");
    setAgentVisible(true);
    if (agentOperations.current.owner || agentState.turnId || objectTaskPreparing.current || questionPreparing.current || agentControl.current) {
      setQueuedObjectTask(task);
      flash("当前任务继续运行；新的对象上下文已保留，结束后可切换。");
      return;
    }
    if (localDeletionBusyRef.current || noteAppendBusyRef.current || answerSaveBusyRef.current || contextAnalysisSaving.current)
      throw Error("请等待当前保存或记录操作结束后再打开对象任务。");
    const request = ++objectTaskOpenRequest.current;
    const current = () => request === objectTaskOpenRequest.current && workspaceId === getWorkspaceIdentity() && !workspaceChanging.current;
    await withAgentControl(async () => {
      if (!(await flushVisibleNote())) throw Error("请先保存或处理手工笔记草稿，再切换 Agent 任务。");
      await readingStore.flush();
      if (!current()) return;
      const key = agentTaskKey(task);
      const existing = entries(await callInWorkspace(workspaceId, "reading.list"));
      if (!current()) return;
      const match = existing.find(session => {
        const saved = savedAgentTask(session.scope?.agentTask, workspaceId);
        return saved && agentTaskKey(saved) === key;
      });
      if (match && match.id !== readingStore.sessionId) {
        await loadReadingSession(match.id);
        providerResetRequired.current = false;
      } else if (!match && (!objectTaskRef.current || agentTaskKey(objectTaskRef.current) !== key)) {
        const defaultKind = latestGenerationSettings.current.agentAnswerDefaultKind;
        if ((defaultKind === "codex" || defaultKind === "claude-code") && defaultKind !== selectedAgentKind(latestGenerationSettings.current)) await applyExecutionAgentSelection(defaultKind);
        const cwd = resolveWorkingDirectory({ taskDirectory: task.cwd || task.origin.cwd,
          projectDirectory: projects.find(project => project.id === task.origin.projectId)?.workingDirectory,
          feature: executionDirectoryFeature(task.origin, task.title), settings: latestGenerationSettings.current,
          workspaceDirectory: workspaceInfoRef.current?.path }).path;
        const frozen = { ...task, ...(cwd ? { cwd, origin: { ...task.origin, cwd } } : {}) };
        const nextContext: AgentContextValue = { ...initialContextValue(agentLatest.current.value.budget),
          scope: task.scope ? { mode: "fixed", scope: task.scope, label: scopeLabel(task.scope) } : { mode: "none" } };
        const defaults = { title: task.title, providerThreadId: "", historyReplayRequired: false,
          scope: { ...nextContext, agentTask: frozen }, readerState: { active: "", page: 1, layout } };
        await readingStore.resetView(defaults);
        if (task.question?.trim()) { readingStore.draft(task.question, defaults); await readingStore.flush(); }
        providerResetRequired.current = true;
        changeAgentRequestGeneration({});
        setTaskWorkingDirectory("");
        setAgentCtx(nextContext);
      }
      if (!current()) return;
      setArchivedAgentRun(undefined);
      setQueuedObjectTask(undefined);
      setAgentTask(undefined);
      agentPreview.current = undefined;
      setContext(undefined);
      setReadingSourceIssue(undefined);
      setQuestionFocusRequest(value => value + 1);
      await refreshReadingHistory();
    });
  }
  async function sendObjectTask(text: string, retryRecord?: ContextRecord) {
    const task = objectTaskRef.current;
    const workspaceId = getWorkspaceIdentity() || "";
    if (!task || !savedAgentTask(task, workspaceId) || archivedAgentRun || objectTaskPreparing.current) return;
    if (agentOperations.current.owner || agentControl.current || agentState.turnId || workspaceChanging.current || localDeletionBusyRef.current ||
        noteAppendBusyRef.current || answerSaveBusyRef.current || contextAnalysisSaving.current) throw Error("请等待当前任务或保存操作结束。");
    await freshAgentRouteSettings();
    objectTaskPreparing.current = true;
    questionPreparing.current = true;
    const runId = crypto.randomUUID();
    bindRequestGeneration(runId);
    refreshAgentBusy();
    let sessionId: string;
    try {
      sessionId = (await readingStore.ensure({ title: task.title, draft: text,
        scope: { ...agentLatest.current.value, agentTask: task }, readerState: { active: "", page: 1, layout } })).id;
    } catch (failure) { requestGenerationSnapshots.current.delete(runId); objectTaskPreparing.current = false; questionPreparing.current = false; refreshAgentBusy(); throw failure; }
    host.models.beginPreparation?.(runId, { route: { kind: "agent", agentKind: executionAgent }, ...agentDisplayedGeneration });
    objectTaskPreparing.current = true;
    objectTaskRunId.current = runId;
    objectTaskCancelled.current = false;
    questionPreparing.current = true;
    setQuestionPreparationBusy(true);
    refreshAgentBusy();
    const current = () => !objectTaskCancelled.current && workspaceId === getWorkspaceIdentity() && !workspaceChanging.current && readingStore.sessionId === sessionId &&
      objectTaskRef.current && agentTaskKey(objectTaskRef.current) === agentTaskKey(task);
    try {
      const pending = await host.models.pendingSaves?.();
      if (objectTaskCancelled.current) throw Error("任务准备已取消，输入保留，问题尚未发送。");
      if (!current()) throw Error("对象或工作区已变化，本次问题尚未发送。");
      if (pending?.length || readingSave.error || readingSave.draftConflict) throw Error("请先处理待保存结果或会话草稿，再发送新问题。");
      await readingStore.flush();
      const retry = retryRecord ? prepareSavedRetry(retryRecord, text, workspaceId, new Date().toISOString()) : undefined;
      let evidence = retry?.context || task.context, record: Row | undefined = retry?.record;
      if (evidence) await verifyPreparedContext(call, evidence as ContextBundle, evidence.question || task.contextQuestion);
      else if (task.scope) {
        const frozenValue: AgentContextValue = { ...agentLatest.current.value, scope: { mode: "fixed", scope: task.scope, label: scopeLabel(task.scope) } };
        const prepared = await prepareForSend(call, frozenValue, {}, text, undefined);
        evidence = prepared.context;
        record = prepared.record;
      }
      if (objectTaskCancelled.current) throw Error("任务准备已取消，输入保留，问题尚未发送。");
      if (!current()) throw Error("对象或工作区已变化，本次问题尚未发送。");
      const cwd = retryRecord ? retryRecord.commandInvocation?.cwd || retryRecord.origin?.cwd || task.cwd : readingWorkingDirectory();
      const request = objectAgentRequest(task, text, { runId, sessionId, generation: agentDisplayedGeneration,
        context: evidence, contextRecord: record, cwd,
        businessSessionSnapshot: task.businessTools ? captureBusinessSessionSnapshot(readingStore.session, readingStore.detail.messages || []) : undefined });
      const invocation = submittedCommandInvocation(retryRecord ? retryRecord.commandInvocation : commandDraftRef.current || restoreCommandDraft(task.contextRecord?.commandInvocation, workspaceId), { workspaceId, operationId: runId, modelRunId: runId,
        origin: task.origin, scope: retryRecord?.scope || task.scope, cwd, generation: agentDisplayedGeneration, now: new Date().toISOString() });
      if (invocation) request.contextRecord = { ...request.contextRecord, commandInvocation: invocation };
      questionPreparing.current = false;
      setContextCloseKey(value => value + 1);
      latestAnswerPending.current = false;
      stayAtLatest.current = true;
      setShowLatest(false);
      setLiveBusinessModelRequest(request);
      if (retryRecord?.modelRunId) retryOf.current.set(runId, retryRecord.modelRunId);
      const result = await host.models.run(request);
      if (current()) {
        setPrompt(value => value === text ? "" : value);
        if (commandDraftRef.current?.invocationId === invocation?.invocationId) changeCommandDraft(undefined);
        if (result.proposalError) flash("回答已保留。修改建议需要在对话中继续调整，再到对象页面审核。");
        else if (task.target) flash("完整回答已保留，请在对象页面核对修改差异。");
      }
    } catch (failure) {
      await savePreparationDiagnostic(runId, text, failure, task.origin, task);
      setError(errorText(failure));
    } finally {
      requestGenerationSnapshots.current.delete(runId);
      setLiveBusinessModelRequest(previous => previous?.requestId === runId ? undefined : previous);
      questionPreparing.current = false;
      objectTaskPreparing.current = false;
      objectTaskRunId.current = "";
      setQuestionPreparationBusy(false);
      refreshAgentBusy();
      await refreshReadingHistory();
    }
  }
  async function savePreparationDiagnostic(runId: string, question: string, failure: unknown, origin: Row, task?: AgentTaskContext) {
    const activity = host.models.failPreparation?.(runId, {
      category: objectTaskCancelled.current ? "cancelled" : (failure as Row)?.category || "unknown", message: errorText(failure), retryable: false,
    });
    if (!activity || workspaceChanging.current || readingSave.draftConflict || !readingStore.sessionId) return;
    const record = { requestId: runId, sessionId: readingStore.sessionId, origin, ...(task ? { agentTask: task } : {}),
      question, preparationFailure: true };
    try {
      const begun = await readingStore.begin(runId, { question, requestPrompt: question, context: {}, sources: [], contextRecord: record,
        uiOperationId: runId, messageId: crypto.randomUUID(), assistantMessageId: crypto.randomUUID() });
      if (begun.reused) return;
      await readingStore.finish(runId, activity.execution.status === "cancelled" ? "cancelled" : "failed", "", { error: activity.execution.error?.message,
        streamActivity: { ...activity, operationId: runId } });
      setMessages(readingStore.detail.messages || []);
    } catch (saveFailure) { setModelSaveIssue("准备诊断保存未完成，输入仍保留。" + errorText(saveFailure)); }
  }
  async function openAgentTaskRun(runId: string) {
    const workspaceId = getWorkspaceIdentity() || "";
    if (!workspaceId || workspaceChanging.current || agentOperations.current.owner || objectTaskPreparing.current || questionPreparing.current || agentControl.current || agentState.turnId)
      throw Error("请等待当前任务结束后查看历史回答。");
    await withAgentControl(async () => {
    const request = ++objectTaskOpenRequest.current;
    const current = () => request === objectTaskOpenRequest.current && workspaceId === getWorkspaceIdentity() && !workspaceChanging.current;
    const pending = await host.models.pendingSaves?.();
    if (!current()) return;
    if (pending?.some(entry => (entry.packet || entry).id === runId)) await host.models.retrySave?.(runId);
    if (!current()) return;
    const detail = await callInWorkspace(workspaceId, "model.runs.get", { id: runId, workspaceId });
    const saved = detail.run || detail;
    if (!current() || saved.id !== runId || saved.workspaceId !== workspaceId) throw Error("任务历史的身份未确认。");
    const recipe = agentRunTask(saved, workspaceId), sessionId = saved.request?.contextRecord?.sessionId;
    if (sessionId) {
      const original = await callInWorkspace(workspaceId, "reading.get", { sessionId }).catch(() => undefined);
      if (!current()) return;
      const savedRecipe = savedAgentTask(original?.session?.scope?.agentTask, workspaceId);
      if (recipe && savedRecipe && agentTaskKey(savedRecipe) === agentTaskKey(recipe) || libraryRunSessionMatches(saved, original || {}, workspaceId)) {
        if (!(await flushVisibleNote())) throw Error("请先处理手工笔记草稿，再查看历史回答。");
        await loadReadingSession(sessionId);
        setAgentVisible(true);
        return;
      }
    }
    if (!(await flushVisibleNote())) throw Error("请先处理手工笔记草稿，再查看历史回答。");
    await readingStore.flush();
    if (!current()) return;
    setArchivedAgentRun({ ...saved, observedActivity: persistedModelRunObservation(saved) });
    setAgentVisible(true);
    });
  }
  async function prepareAppCommand(plan: CommandPlan, invocation: CommandInvocation, remainingText: string, command: CommandDefinition): Promise<string> {
    if (commandPreparing.current) throw Error("已有命令正在准备，请等待完成。");
    commandPreparing.current = true; setCommandPrepareBusy(true);
    try {
    const owner = getWorkspaceIdentity() || "";
    const originalDraft = promptDraft.current, originalSession = readingStore.sessionId;
    const ensureDraft = () => {
      if (owner !== getWorkspaceIdentity() || originalSession !== readingStore.sessionId || promptDraft.current !== originalDraft)
        throw Error("会话或输入已变化，命令准备已停止；当前草稿保留。");
    };
    const navigate = async (destination: string) => { if (!(await selectSection(destination))) throw Error("请先处理手工笔记草稿；命令尚未准备。"); };
    if (invocation.workspaceId && invocation.workspaceId !== owner) throw Error("命令所属工作区已切换，请重新选择。");
    const execution = plan.execution;
    let next = remainingText;
    const extra = Object.entries(plan.parameters).filter(([, value]) => value.trim()).map(([key, value]) => `${key}：${value}`).join("\n");
    const requestText = [remainingText.trim(), extra].filter(Boolean).join("\n\n");
    if (execution.kind === "local") {
      if (execution.action === "help") setCommandHelp(true);
      if (execution.action === "history") { setAgentVisible(true); setAnswerHistoryRequest(value => value + 1); await refreshReadingHistory(); }
      if (execution.action === "new") { await freshReadingSession(activity === "projects" ? null : selected); next = remainingText; }
      if (execution.action === "clear") { next = ""; setAgentTask(undefined); agentPreview.current = undefined; changeCommandDraft(undefined); }
    } else if (execution.kind === "configure") {
      if (execution.target === "skill") { await navigate("skills"); setSkillModuleView("installed"); if (execution.skillId) selectInstalledSkill(execution.skillId); }
      else { setAgentVisible(true); setCommandConfiguration(execution.target); }
    } else if (execution.kind === "navigate") {
      await navigate(execution.section);
    } else if (execution.kind === "prepare-skill") {
      const skill = skills.find(item => item.id === execution.skillId);
      if (!skill || settings.skillDisabled?.[skill.id]) throw Error("Skill 已不存在或停用，请重新选择。");
      const reason = skillAvailability(skill, false, Boolean(agentState.inferenceReady), checked.length || (researchPaper ? 1 : 0), Boolean(agentBusy || agentState.turnId));
      if (reason) throw Error(reason);
      const bundle = await readSkillPackage({ workspaceId: owner, call: (op, args) => callInWorkspace(owner, op, args), models: host.models, pickDirectory: async () => undefined, onRegistryChanged: () => {} }, skill.id);
      if (owner !== getWorkspaceIdentity() || bundle.detail.skill?.revision !== skill.revision || bundle.detail.skill?.treeHash !== skill.treeHash ||
          execution.expectedRevision !== undefined && execution.expectedRevision !== bundle.detail.skill.revision || execution.expectedTreeHash && execution.expectedTreeHash !== bundle.detail.skill.treeHash)
        throw Error("Skill 文件版本或工作区已变化，请重新读取命令。");
      const task = isDeepResearchAdaptation(skill) ? await prepareDeepResearchTask((op, args) => callInWorkspace(owner, op, args), {
        workspaceId: owner, skillId: skill.id, question: execution.prompt || requestText || "开展 Deep Research",
        projectId: plan.scope?.kind === "project" ? plan.scope.projectId : currentProject || undefined,
        paperIds: checked.length ? checked : researchPaper ? [researchPaper.id] : [], cwd: readingWorkingDirectory(), allowNetwork: true,
        expectedRevision: execution.expectedRevision, expectedTreeHash: execution.expectedTreeHash,
      }) : createSkillAgentTask({ workspaceId: owner, projectId: currentProject || undefined, skillId: skill.id, mode: "execute", bundle,
        question: execution.prompt || requestText || undefined, scope: plan.scope as ContextScope | undefined });
      if (plan.scope) {
        const prepared = await prepareForSend(call, { ...agentCtx, scope: { mode: "fixed", scope: plan.scope, label: plan.scopeLabel || scopeLabel(plan.scope) } }, commandContext.contextOptions, task.question || "使用此 Skill", undefined);
        task.context = prepared.context; task.contextQuestion = prepared.text;
        task.contextRecord = { ...task.contextRecord, ...prepared.record };
      }
      task.contextRecord = { ...task.contextRecord, commandInvocation: invocation };
      ensureDraft();
      await navigate("skills"); ensureDraft(); selectInstalledSkill(skill.id);
      await openAgentTask(task); next = task.question || ""; changeCommandDraft(invocation);
    } else if (execution.kind === "prepare-prompt") {
      if (plan.scope) changeAgentContext({ ...agentLatest.current.value, scope: { mode: "fixed", scope: plan.scope, label: plan.scopeLabel || scopeLabel(plan.scope) } });
      else if (execution.scope === "none") changeAgentContext({ ...agentLatest.current.value, scope: { mode: "none" } });
      setAgentTask(undefined); agentPreview.current = undefined;
      const consumedArguments = command.execution.kind === "prepare-prompt" && /\{\{\s*arguments\s*\}\}/.test(command.execution.prompt);
      next = [execution.prompt, consumedArguments ? "" : remainingText.trim()].filter(Boolean).join("\n\n"); changeCommandDraft(invocation);
    } else {
      const workflow = execution.workflow;
      if (extra && ["discover", "matrix", "graph", "report", "note"].includes(workflow)) throw Error("此命令打开业务配置页；任务参数请在该页设置，或改用提示词命令。");
      if (workflow === "find-skill") {
        await navigate("skills"); setSkillModuleView("discovery");
        if (requestText) {
          const task = createSkillDiscoveryTask({ workspaceId: owner, query: requestText, projectId: currentProject || undefined, cwd: readingWorkingDirectory() });
          ensureDraft(); await openAgentTask(task); next = task.question || ""; changeCommandDraft(invocation);
        }
      } else if (workflow === "summarize") {
        const scope = plan.scope;
        const target: SummaryTarget = scope?.kind === "collection" ? { collectionKey: scope.collectionKey, includeSubcollections: scope.includeSubcollections }
          : { papers: commandPaperTargets(scope, checked.length ? checked : researchPaper ? [researchPaper.id] : [], projects) };
        if (execution.templateId) target.templateId = execution.templateId;
        if (requestText) target.researchQuestion = requestText;
        target.commandInvocation = invocation;
        await navigate("summaries"); ensureDraft();
        setSummaryTarget(target); setSummarySubview("generate"); setSummaryRequest(value => value + 1);
      } else if (workflow === "compare") {
        const targets = commandPaperTargets(plan.scope, [...new Set(checked)], projects);
        const task = await prepareComparison(call, { papers: targets.map(item => typeof item === "string" ? taskSources([item])[0] : item), excluded: agentCtx.excluded, attachmentChoices: attachmentChoices(),
          budget: { maxCharacters: contextBudget(agentCtx).maxCharacters }, pickAttachment: host.pickAttachment });
        ensureDraft();
        if (requestText) task.prompt += `\n\n用户要求：\n${requestText}`;
        task.record.commandInvocation = invocation; stageTask(task, "比较资料已准备，请核对来源后发送。"); next = task.prompt; changeCommandDraft(invocation);
      } else if (["translate", "explain", "qa", "plan"].includes(workflow)) {
        const scope = workflow === "plan" && currentProject ? { kind: "project" as const, projectId: currentProject, mode: "all" as const } : plan.scope;
        if (scope) changeAgentContext({ ...agentLatest.current.value, scope: { mode: "fixed", scope, label: scopeLabel(scope) } });
        setAgentTask(undefined); agentPreview.current = undefined;
        next = commandQuestion(workflow as "translate" | "explain" | "qa" | "plan", requestText); changeCommandDraft(invocation);
      } else if (workflow === "report") {
        const currentSkills = await refreshCommandSkills(owner);
        ensureDraft();
        const skill = currentSkills.find(item => item.id === "zotero-journal-club");
        if (!skill) throw Error("组会汇报 Skill 尚未登记，请在 Skills 中检查安装状态。");
        await navigate("skills"); ensureDraft(); selectInstalledSkill(skill.id);
        setSkillObjectAction(undefined);
        setSkillUseRequest({ workspaceId: owner, skillId: skill.id, serial: ++skillUseSerial.current });
      } else {
        await navigate(commandWorkflowSections[workflow as keyof typeof commandWorkflowSections]);
        if (workflow === "review" && requestText) setReviewQuestion(requestText);
      }
    }
    if (owner && owner !== getWorkspaceIdentity()) throw Error("工作区已切换，命令未提交。");
    if (owner) {
      const usage = recordCommandUse(latestGenerationSettings.current.agentCommandUsage, command.id, new Date().toISOString());
      await callInWorkspace(owner, "settings.set", { key: "agentCommandUsage", value: usage });
      if (owner === getWorkspaceIdentity()) setSettings(previous => ({ ...previous, agentCommandUsage: usage }));
    }
    setAgentVisible(true);
    return next;
    } finally { commandPreparing.current = false; setCommandPrepareBusy(false); }
  }
  async function send(
    text = prompt,
    value: AgentContextValue = agentCtx,
    selection: ReaderContext | undefined = context,
    // False for a question that arrives with its own scope: a staged task is not sent with it.
    staged = true,
    retryMessageId?: string,
    retryRecord?: ContextRecord,
  ) {
    if (!inputOwnerReady) return;
    if (staged && !retryMessageId) {
      const parsed = parseCommandInput(text, commandRegistry.commands);
      if (parsed) {
        try {
          const plan = prepareCommandPlan(parsed.command, commandContext, { arguments: parsed.arguments });
          const invocation = createCommandInvocation(parsed.command, plan, commandContext, crypto.randomUUID(), new Date().toISOString());
          const next = await prepareAppCommand(plan, invocation, parsed.remainingText, parsed.command);
          setPrompt(previous => previous === text ? next : previous);
        } catch (error) { setError("命令准备 · " + errorText(error)); }
        return;
      }
    }
    if (!text.trim() || questionPreparing.current || objectTaskPreparing.current || contextAnalysisSaving.current) return;
    if (nativeTarget) { await sendNativeQuestion(text, value); return; }
    // Keep the UI's duplicate-send latch while reading settings; no Agent reservation exists yet.
    questionPreparing.current = true;
    try { await freshAgentRouteSettings(); }
    finally { questionPreparing.current = false; }
    const projectScope = resolveScope(value, agentLatest.current.options).scope;
    if (!objectTaskRef.current && !agentTask && activity === "projects" &&
        (retryRecord?.context?.readingMode === "progressive" || !retryRecord && (value.scope.mode === "auto" || projectScope?.kind === "project"))) {
      await sendProjectQuestion(text, value, retryRecord);
      return;
    }
    if (objectTaskRef.current && staged) { await sendObjectTask(text); return; }
    if (objectTaskRef.current) { setError("当前会话属于对象任务。请新建对话，再使用其他资料提问。"); return; }
    // Toolbar callbacks enable staged dispatch by default, even without a prepared task.
    if (!agentTask && !selection && (!agentPreview.current || retryRecord?.progressivePaper) &&
        (retryRecord?.context?.bundleKind === "paper-reading" || ["attachment", "papers"].includes(projectScope?.kind || ""))) {
      await sendPaperQuestion(text, value, retryRecord);
      return;
    }
    const operationId = crypto.randomUUID();
    bindRequestGeneration(operationId);
    questionPreparing.current = true;
    setQuestionPreparationBusy(true);
    refreshAgentBusy();
    try {
    if (activity === "projects" && !retryRecord) {
      staged = false;
      const project = projects.find(item => item.id === currentProject);
      if (!project) { setError("请选择项目，再开始项目讨论。"); return; }
      try {
        const automaticScope = value.scope.mode === "auto";
        const current = await ensureProjectSession(project);
        if (automaticScope) {
          value = { ...value, scope: { mode: "fixed", scope: { kind: "project", projectId: current.id, mode: "auto" }, label: `项目“${current.name}”` } };
          selection = undefined;
        }
        // Starting a project conversation must retain explicitly selected materials.
        changeAgentContext(value);
        setContext(selection);
      } catch (failure) { setError(errorText(failure)); return; }
    }
    if (localDeletionBusyRef.current) { setError("正在处理本地记录，请等待结果后发送。"); return; }
    if (noteAppendBusyRef.current) { setError("正在保存人工补充，请等待结果后发送。"); return; }
    if (readingSourceIssue && value.scope.mode !== "none" && !retryRecord) { setError(readingSourceIssue.message); return; }
    try {
      const workspaceId = getWorkspaceIdentity();
      const pending = await host.models.pendingSaves?.();
      if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current) return;
      if (pending?.length) { setPendingModelSaves(pending); setError("请先保存待处理的模型结果，再开始新的问题。"); return; }
      setModelSaveIssue("");
    } catch (error) { setModelSaveIssue("模型结果保存队列尚未确认。" + errorText(error)); return; }
    const connection = await connectionService.ensure("view", readingProviderIdentity(readingStore.session)?.connectionDefaultCwd);
    if (!connection || connection.autoConnection?.status === "failed") { setError(connection?.autoConnection?.reason || "当前 Agent 连接尚未确认，请在诊断中检查连接。"); return; }
    await freshAgentRouteSettings();
    if (
      workspaceChanging.current ||
      agentControl.current ||
      !agentOperations.current.begin(operationId, "normal", adapter, feedbackScope)
    ) {
      setError("Agent 正在准备或执行任务，请结束后再提问。");
      return;
    }
    if (!retryMessageId) { latestAnswerPending.current = false; stayAtLatest.current = true; setShowLatest(false); }
    setContextCloseKey(value => value + 1);
    refreshAgentBusy();
    await run("向 Agent 提问", async () => {
      try {
        let current = await call("agent.state");
        agentOperations.current.ensure(operationId);
        agentOperations.current.configure(
          operationId,
          current.adapter || adapter,
        );
        setAgentState(current);
        if (!current.inferenceReady)
          throw Error(
            "当前连接尚未准备好，请检查连接模式、登录状态及错误信息。",
          );
        if (current.turnId) throw Error("Agent 正在回答，请结束后再提问。");
        if (agentKind(current) !== selectedAgentKind(latestGenerationSettings.current) || current.adapter !== connectionPreferences(latestGenerationSettings.current).adapter)
          throw Error("所选 Agent 配置尚未连接成功，请在诊断中查看失败原因。原连接与会话已保留。");
        current = await ensureReadingProvider(operationId, current);
        // Keep the complete selected evidence locally. The adapter sends a bounded
        // projection with the same retained scientific text and citation identities.
        const task = staged ? agentTask : undefined;
        if (task) await verifyPreparedContext(call, task.context);
        const options = { ...agentLatest.current.options, selection };
        const applicationHelp = retryRecord?.applicationHelp || (!task ? await prepareApplicationHelp(call, text) : undefined);
        agentOperations.current.ensure(operationId);
        const prepared = retryRecord ? prepareSavedRetry(retryRecord, text, getWorkspaceIdentity() || "", new Date().toISOString()) : task
          ? {
              text,
              context: task.context,
              // Edited instructions are another request on the same material.
              record:
                text.trim() === task.prompt.trim()
                  ? task.record
                  : { ...task.record, material: undefined },
            }
          : applicationHelp && value.scope.mode === "auto" && resolveScope(value, options).mode === "library"
          ? await prepareAsk(call, { question: text, scopeLabel: "本轮应用帮助，不附加文献资料" })
          : await prepareForSend(
              call,
              value,
              options,
              text,
              agentPreview.current,
            ).catch((failure) => {
              // Nothing was sent. Say how a question that needs no literature is asked.
              const hint = withoutLiteratureHint(value, options);
              throw Error(errorText(failure) + (hint ? " " + hint : ""));
            });
        agentOperations.current.ensure(operationId);
        materialStatus.showPrepared(prepared.context);
        if (abstractOnlyMaterialNotice(prepared.context)) {
          await new Promise<void>(resolve => window.requestAnimationFrame(() => resolve()));
          agentOperations.current.ensure(operationId);
        }
        if (retryRecord) await verifyPreparedContext(call, prepared.context, prepared.context?.question || prepared.record.question);
        const snapshots = await verifySourceSnapshots(call, prepared.context);
        const history = historyReplay.current ? historyWindow(messages, 24_000, continuationHistory(readingStore.session)) : undefined;
        const requestPrompt = (history?.text || "") + applicationHelpPrompt(prepared.text, applicationHelp);
        const evidence = requestContext(prepared.context, snapshots, history?.range);
        const origin: ModelRunOrigin = retryRecord?.origin as ModelRunOrigin || { module: activity === "projects" ? "projects" : section === "workspace" && tab?.kind === "pdf" ? "reader" : section === "workspace" && tab?.kind === "note" ? "notes" : "agent", objectId: tab?.paper?.id || selected?.id, ...(currentProject ? { projectId: currentProject } : {}), cwd: readingWorkingDirectory() };
        const configured = resolveGeneration(settings, "agent", agentRequestGeneration, "agent", undefined, executionAgent);
        const generation = configured.config;
        const cwd = retryRecord ? retryRecord.commandInvocation?.cwd || retryRecord.origin?.cwd : readingWorkingDirectory();
        const invocation = submittedCommandInvocation(retryRecord ? prepared.record.commandInvocation : commandDraftRef.current || prepared.record.commandInvocation, { workspaceId: getWorkspaceIdentity() || "", operationId,
          origin, scope: prepared.record.scope || task?.record.scope, cwd, generation, now: new Date().toISOString() });
        const record: ContextRecord = { ...prepared.record, origin, context: evidence, sourceSnapshots: snapshots, ...(history ? { historyRange: history.range } : {}), ...(applicationHelp ? { applicationHelp } : {}), ...(invocation ? { commandInvocation: invocation } : {}) };
        await freshAgentRouteSettings();
        operationRecords.current.set(operationId, record);
        const generationAudit = { requested: generation, sent: {}, confirmed: { model: null, reasoningEffort: null, temperature: null, maxTokens: null }, configurationSource: configured.configurationSource, capabilitySource: "pending-validation" };
        const begun = await readingStore.begin(operationId, {
          question: prepared.text,
          requestPrompt,
          context: evidence || {},
          contextRecord: record,
          sources: snapshots,
          generation: generationAudit,
          uiOperationId: operationId,
          ...(retryMessageId ? { retryMessageId } : { messageId: crypto.randomUUID(), assistantMessageId: crypto.randomUUID() }),
        }, { title: selected ? paperTitle(selected) : "连续阅读会话", paperId: selected?.id, providerThreadId: current.threadId || threadId, sources: snapshots });
        agentOperations.current.ensure(operationId);
        if (begun.reused) throw Error("此生成尝试已登记，请读取保存结果或明确发起新的重试；本次没有重新请求模型。");
        setMessages((begun.messages || []).map((message: Row) => message.id === begun.assistantMessageId || message.uiOperationId === operationId ? { ...message, uiOperationId: operationId, contextRecord: record, status: message.role === "assistant" ? "generating" : message.status, ...(message.role === "assistant" ? { streamActivity: beginAgentStreamActivity() } : {}) } : message));
        const response = await submitAgentOperation(operationId, {
          text: requestPrompt,
          context: evidence,
          cwd,
          generation,
          configurationSource: configured.configurationSource,
        }, false, { historyText: history?.text || "" });
        setTaskWorkingDirectory("");
        if (commandDraftRef.current?.invocationId === invocation?.invocationId) changeCommandDraft(undefined);
        if (historyReplay.current) {
          await readingStore.bindProvider(response.threadId || response.sessionId || threadId, false);
          historyReplay.current = false;
        }
        const sent = withReceipt(
          record,
          response,
          new Date().toISOString(),
        );
        setMessages((prev) =>
          prev.map((message) =>
            message.uiOperationId === operationId
              ? { ...message, contextRecord: sent, generation: response.generation }
              : message,
          ),
        );
        watchSources(operationId);
        agentPreview.current = undefined;
        if (task)
          setAgentTask((current) => (current === task ? undefined : current));
        setPrompt((currentPrompt) =>
          currentPrompt === text && !["cancelled", "interrupted", "failed"].includes(operationTerminal.current.get(operationId)?.status || "") && !agentOperations.current.owner?.cancelRequested ? "" : currentPrompt,
        );
        void call("agent.state")
          .then(setAgentState)
          .catch((e) => setError(errorText(e)));
      } catch (e) {
        if (operationRecords.current.has(operationId)) {
          const owner = agentOperations.current.owner;
          try { await finishReadingOperation(operationId, operationTerminal.current.get(operationId)?.status || "failed", owner?.id === operationId ? owner.text : "", { error: errorText(e) }); }
          catch (saveError) { setError("本地记录保存待重试 · " + errorText(saveError)); }
        }
        throw await submissionFailed(operationId, Error(errorText(e)));
      }
    });
    } finally {
      requestGenerationSnapshots.current.delete(operationId);
      questionPreparing.current = false;
      setQuestionPreparationBusy(false);
      refreshAgentBusy();
    }
  }
  async function sendNativeQuestion(text: string, value: AgentContextValue) {
    const target = nativeTarget;
    if (!target || objectTaskRef.current || agentTask) { setError("原生后端目前只支持论文选区与项目只读问答。"); return; }
    const resolved = resolveScope(value, agentLatest.current.options).scope;
    const projectId = activity === "projects" ? currentProjectRef.current : "";
    if (activity === "projects" && (!projectId || resolved?.kind !== "project" || resolved.projectId !== projectId ||
      !["auto", "all", "selected", "papers", "notes"].includes(resolved.mode))) {
      setError("原生项目问答仅支持当前项目资料范围。请先选择项目范围，输入已保留。");
      return;
    }
    const workspaceId = getWorkspaceIdentity() || "", runId = crypto.randomUUID();
    const contextIdentity = JSON.stringify(agentLatest.current.value);
    const ownsInput = () => workspaceId === getWorkspaceIdentity() && !workspaceChanging.current &&
      (!projectId || currentProjectRef.current === projectId && JSON.stringify(agentLatest.current.value) === contextIdentity);
    if (questionPreparing.current || agentBusy || workspaceChanging.current) return;
    let accepted: boolean;
    try {
      accepted = await confirmNative(`本次固定使用 ${target.providerId} / ${target.model}，仅发送本轮问题和只读资料。最多 13 次模型请求；费用未知，由服务方收取。继续？`, { title: "原生只读问答", kind: "warning" });
    } catch (error) {
      setError("原生问答确认失败 · " + errorText(error));
      return;
    }
    if (!accepted) return;
    if (!ownsInput()) { setError("项目或资料范围已变化，输入已保留，请重新核对后发送。"); return; }
    questionPreparing.current = true; objectTaskRunId.current = runId; objectTaskPreparing.current = true; objectTaskCancelled.current = false;
    setQuestionPreparationBusy(true); refreshAgentBusy();
    let sessionId = "", partialText = "", sequence = 0;
    const current = () => !objectTaskCancelled.current && ownsInput() && (!sessionId || readingStore.sessionId === sessionId);
    let unlisten: (() => void) | undefined;
    try {
      if ((await host.models.pendingSaves?.())?.length) throw Error("请先处理待保存结果。");
      if (!current()) throw Error("项目或资料范围已变化，输入已保留。");
      const session = await readingStore.ensure(latestReadingInput.current); sessionId = session.id;
      if (!current()) throw Error("项目或讨论已变化，输入已保留。");
      if (session.providerThreadId) throw Error("当前讨论绑定外部 Agent。请新建本地讨论后选择原生后端，原历史保留。");
      await readingStore.flush();
      if (!current()) throw Error("项目或讨论已变化，输入已保留。");
      let request: ModelRequest;
      if (activity === "projects" && currentProjectRef.current) {
        const project = projects.find(item => item.id === currentProjectRef.current);
        if (!project) throw Error("项目不存在。");
        if (resolved?.kind !== "project" || resolved.projectId !== project.id) throw Error("项目资料范围已变化，输入已保留，请重新选择后发送。");
        const scope = resolved;
        const bundle = await call("context.project.catalog", { projectId: project.id, question: text.trim(), scope, currentSessionId: sessionId });
        request = projectQuestionRequest({ workspaceId, project, question: text.trim(), bundle, sessionId, runId, messages: [], route: target,
          continuationText: continuationNavigationText(continuationHistory(readingStore.session)) });
      } else if (!context && ["attachment", "papers"].includes(resolved?.kind || "")) {
        const input = askInput(value, agentLatest.current.options, text.trim());
        const bundle = await preparePaperQuestion(call, { question: text.trim(), scope: input.scope, excluded: input.excluded, attachmentChoices: input.attachmentChoices }, async sources => {
          const { preparePdfSources } = await import("../features/reader/pdf-material");
          return preparePdfSources(call, workspaceId, sources);
        });
        request = paperQuestionRequest({ workspaceId, question: text.trim(), bundle, sessionId, runId, messages: [], route: target, origin: { module: "reader", objectId: tab?.paper?.id },
          continuationText: continuationNavigationText(continuationHistory(readingStore.session)) });
      } else {
        const prepared = await prepareForSend(call, value, { ...agentLatest.current.options, selection: context }, text, undefined);
        const built = await call("agent.prompt", { text: prepared.text, context: prepared.context });
        request = { route: target, requestId: runId, prompt: built.prompt, userQuestion: text, purpose: "原生只读问答", context: prepared.context, contextRecord: prepared.record, origin: { module: "agent" } };
      }
      if (!current()) throw Error("工作区已变化，未发送。");
      Object.assign(request, { costConfirmed: true, preparedWorkspaceId: workspaceId, model: target.model });
      const record: Row = { ...request.contextRecord, workspaceId, modelRunId: runId, sessionId, nativeBackend: "workbench-native", origin: request.origin, context: request.context };
      const begun = await readingStore.begin(runId, { question: text, requestPrompt: request.prompt, context: request.context || {}, contextRecord: record, sources: [], uiOperationId: runId, messageId: crypto.randomUUID(), assistantMessageId: crypto.randomUUID(),
        generation: { requested: { model: target.model }, sent: {}, confirmed: { model: null, reasoningEffort: null, temperature: null, maxTokens: null }, configurationSource: "native-fixed-task", capabilitySource: "pending-validation" } });
      if (!current()) throw Error("项目或讨论已变化，输入已保留。");
      if (begun.reused) throw Error("此请求已登记，不会重复发送。");
      setMessages(begun.messages || []); setLiveBusinessModelRequest(request);
      unlisten = await listen<Row>("native-agent-event", ({ payload: event }) => {
        if (!current() || event.workspaceId !== workspaceId || event.runId !== runId || event.sequence <= sequence || readingStore.sessionId !== sessionId) return;
        sequence = event.sequence;
        if (event.kind === "text.delta") {
          partialText += event.detail.delta || "";
          setMessages(previous => previous.map(message => message.id === begun.assistantMessageId ? { ...message, text: partialText.replaceAll("[", "［").replaceAll("]", "］"), status: "generating" } : message));
        }
      });
      if (!current()) throw Error("项目或讨论已变化，输入已保留。");
      const result = await host.models.run(request);
      const status = result.nativeReceipt?.completed ? "completed" : (result as Row).status === "cancelled" ? "cancelled" : "failed";
      const finalRecord = { ...record, nativeReceipt: result.nativeReceipt, toolTrace: result.toolTrace,
        ...(record.progressiveProject ? { projectReadTrace: result.toolTrace } : {}),
        ...(record.progressivePaper ? { paperReadTrace: result.toolTrace } : {}) };
      await readingStore.finish(runId, status, result.text, { error: (result as Row).message, generation: result.generation, contextRecord: finalRecord });
      if (workspaceId === getWorkspaceIdentity() && readingStore.sessionId === sessionId) {
        setMessages((readingStore.detail.messages || []).map((message: Row) => message.id === begun.assistantMessageId ? { ...message, text: result.text, status, contextRecord: finalRecord } : message));
        if (status === "completed") setPrompt(previous => previous === text ? "" : previous);
        else setError((result as Row).message || "回答未完成，已保留部分正文。");
      }
      if (result.persistence?.status === "pending") setModelSaveIssue("模型结果保存待重试，只恢复保存，不再次调用模型。");
    } catch (error) {
      if (sessionId) await readingStore.finish(runId, "failed", partialText, { error: errorText(error) }).catch(() => undefined);
      setError(errorText(error));
    } finally {
      unlisten?.(); questionPreparing.current = false; objectTaskPreparing.current = false; objectTaskRunId.current = "";
      setQuestionPreparationBusy(false); setLiveBusinessModelRequest(undefined); refreshAgentBusy(); await refreshReadingHistory();
    }
  }
  /** Ordinary project questions use the existing persisted Agent tool loop in this discussion. */
  async function sendProjectQuestion(text: string, value: AgentContextValue, retryRecord?: ContextRecord) {
    const workspaceId = getWorkspaceIdentity() || "", projectId = currentProjectRef.current;
    const project = projects.find(item => item.id === projectId);
    if (!project) { setError("请选择项目，再开始项目讨论。"); return; }
    if (agentOperations.current.owner || agentControl.current || agentState.turnId || workspaceChanging.current ||
        localDeletionBusyRef.current || noteAppendBusyRef.current || answerSaveBusyRef.current) {
      setError("请等待当前任务或保存操作结束。"); return;
    }
    const runId = crypto.randomUUID();
    bindRequestGeneration(runId);
    host.models.beginPreparation?.(runId, { route: { kind: "agent", agentKind: executionAgent }, ...agentDisplayedGeneration });
    questionPreparing.current = true;
    objectTaskRunId.current = runId;
    objectTaskCancelled.current = false;
    setQuestionPreparationBusy(true);
    refreshAgentBusy();
    const current = () => !objectTaskCancelled.current && workspaceId === getWorkspaceIdentity() &&
      currentProjectRef.current === projectId && !workspaceChanging.current;
    try {
      const pending = await host.models.pendingSaves?.();
      if (!current()) throw Error("项目或工作区已变化，问题尚未发送。");
      if (pending?.length || readingSave.error || readingSave.draftConflict) throw Error("请先处理待保存结果或会话草稿，再发送新问题。");
      const linked = await ensureProjectSession(project);
      if (!current()) throw Error("项目或工作区已变化，问题尚未发送。");
      objectTaskPreparing.current = true;
      const sessionId = readingStore.sessionId;
      await readingStore.flush();
      const connection = await connectionService.ensure("view", readingProviderIdentity(readingStore.session)?.connectionDefaultCwd);
      if (!current() || sessionId !== readingStore.sessionId) throw Error("项目讨论已变化，问题尚未发送。");
      if (!connection || connection.autoConnection?.status === "failed") throw Error(connection?.autoConnection?.reason || "当前 Agent 连接尚未确认。");
      const state = await call("agent.state");
      if (!state.inferenceReady || state.turnId) throw Error("当前 Agent 尚未就绪，请检查连接状态。");
      const identity = readingProviderIdentity(readingStore.session);
      if (identity && readingStore.session?.providerThreadId && !sameAgentBackend(identity, state))
        throw Error("当前阅读会话属于原 Agent 连接，请切回原连接继续，或新建会话使用当前 Agent。");
      const resolved = resolveScope(value, agentLatest.current.options).scope;
      const scope = resolved?.kind === "project" ? resolved : { kind: "project", projectId, mode: "auto" };
      if (scope.projectId !== projectId) throw Error("资料范围属于另一项目，问题尚未发送。");
      let bundle = retryRecord?.context || await call("context.project.catalog", { projectId, question: text.trim(), scope, currentSessionId: sessionId });
      await verifyPreparedContext(call, bundle, text.trim());
      if (!retryRecord && bundle.projectSelection?.selected?.paperIds?.length) {
        const range = JSON.stringify(scope);
        const preparedCurrent = () => {
          const live = resolveScope(agentLatest.current.value, agentLatest.current.options).scope;
          return current() && sessionId === readingStore.sessionId && range === JSON.stringify(
            live?.kind === "project" ? live : { kind: "project", projectId, mode: "auto" });
        };
        const catalogArgs = { projectId, question: text.trim(), scope, currentSessionId: sessionId };
        const pdfIdentities = new Map<string, { attachmentKey: string; snapshot: Row }>();
        const identityFields = ["workspaceId", "libraryIdentity", "libraryScope", "paperId", "itemKey", "attachmentKey", "attachmentVersion", "associationStatus"];
        let checkpoint = bundle;
        let preparationFailure: Error | undefined;
        const stopPreparation = (message: string): never => { preparationFailure = Error(message); throw preparationFailure; };
        const catalogIdentity = (value: Row, writtenKey?: string) => {
          const projection = structuredClone(value), keys = new Set<string>();
          if (!Array.isArray(projection.snapshot?.catalogVersions)) throw Error("项目目录版本无法核验，问题尚未发送。");
          projection.snapshot.bundleFingerprint = "comparison-only";
          projection.snapshot.sourceCatalogFingerprint = "comparison-only";
          for (const entry of projection.snapshot.catalogVersions) {
            if (keys.has(entry.sourceKey)) throw Error("项目目录包含重复来源，问题尚未发送。");
            keys.add(entry.sourceKey);
            if (entry.sourceKey === writtenKey) {
              if (!entry.version || typeof entry.version !== "object" || !Object.hasOwn(entry.version, "paper") || !Object.hasOwn(entry.version, "indexes"))
                throw Error("项目论文版本无法核验，问题尚未发送。");
              entry.version.indexes = "comparison-only";
            }
          }
          if (writtenKey && !keys.has(writtenKey)) throw Error("已准备论文不属于当前项目目录，问题尚未发送。");
          return JSON.stringify(projection);
        };
        const guardedCall = async (op: string, args: Row = {}): Promise<any> => {
          if (!preparedCurrent()) stopPreparation("项目讨论或资料范围已变化，问题尚未发送。");
          if (op === "fulltext.index.pages" || op === "mineru.auto-verify") {
            const expected = pdfIdentities.get(String(args.paperId));
            if (!expected || args.attachmentKey !== expected.attachmentKey ||
                op === "fulltext.index.pages" && args.sha256 !== expected.snapshot.contentSha256)
              stopPreparation("PDF 索引与已核验来源不一致，问题尚未发送。");
          }
          const result = await callInWorkspace(workspaceId, op, args);
          if (!preparedCurrent()) stopPreparation("项目讨论或资料范围已变化，问题尚未发送。");
          if (op === "reader.load") {
            const expected = pdfIdentities.get(String(args.paperId));
            if (!expected || result.paperId !== args.paperId || result.attachmentKey !== expected.attachmentKey || result.sha256 !== expected.snapshot.contentSha256)
              stopPreparation("读取的 PDF 与已核验来源不一致，问题尚未发送。");
          }
          const refreshedMineru = op === "mineru.auto-verify" && result.reused === false && result.indexCurrent === true;
          if (refreshedMineru) {
            const expected = pdfIdentities.get(String(args.paperId)), snapshot = result.source?.snapshot;
            if (!expected || result.paperId !== args.paperId || result.attachmentKey !== expected.attachmentKey ||
                snapshot?.contentStatus !== "current" || snapshot.contentSha256 !== expected.snapshot.contentSha256 ||
                identityFields.some(key => snapshot[key] !== expected.snapshot[key]))
              stopPreparation("MinerU 核验与已核验 PDF 来源不一致，问题尚未发送。");
          }
          if (op === "fulltext.index.pages" || refreshedMineru) {
            const updated = await guardedCall("context.project.catalog", catalogArgs);
            const writtenKey = `project:${projectId}:paper:${args.paperId}`;
            // Only this completed index or verification may update its paper's derived version.
            if (catalogIdentity(checkpoint, writtenKey) !== catalogIdentity(updated, writtenKey))
              stopPreparation("项目成员或来源在准备期间发生变化，问题尚未发送。");
            await verifyPreparedContext(guardedCall, updated, text.trim());
            checkpoint = updated;
          }
          return result;
        };
        const { preparePdfSources } = await import("../features/reader/pdf-material");
        for (const paperId of bundle.projectSelection.selected.paperIds) {
          const material = await guardedCall("context.build", { scope: { kind: "papers", items: [paperId] }, question: text.trim(),
            sourcesOnly: true, prepare: false, offline: true, allowUnverifiedParse: false });
          const source = (material.sources || []).find((item: Row) => item.paperId === paperId && item.attachmentKey && item.level !== "excluded");
          if (!source) continue;
          const snapshot = source.sourceSnapshot || source.snapshot;
          const sha256 = snapshot?.attachmentSha256 || snapshot?.contentSha256 || snapshot?.currentPdfSha256;
          if (!/^[a-f0-9]{64}$/i.test(sha256 || "")) throw Error("PDF 来源缺少可核验指纹，问题尚未发送。");
          const checked = await guardedCall("sources.check", { paperId, attachmentKey: source.attachmentKey, expectedSha256: sha256, forceHash: true });
          if (checked.usable !== true || checked.changed === true || checked.snapshot?.contentStatus !== "current" ||
              checked.snapshot.workspaceId !== workspaceId || checked.snapshot.paperId !== paperId || checked.snapshot.contentSha256 !== sha256 ||
              identityFields.some(key => checked.snapshot[key] !== snapshot[key]))
            throw Error("PDF 来源在准备期间发生变化，问题尚未发送。请重新准备资料。");
          pdfIdentities.set(paperId, { attachmentKey: source.attachmentKey, snapshot: checked.snapshot });
          await preparePdfSources(guardedCall, workspaceId, [source]);
          if (preparationFailure) throw preparationFailure;
        }
        for (const [paperId, expected] of pdfIdentities) {
          const checked = await guardedCall("sources.check", { paperId, attachmentKey: expected.attachmentKey,
            expectedSha256: expected.snapshot.contentSha256, forceHash: true });
          if (checked.usable !== true || checked.changed === true || checked.snapshot?.contentStatus !== "current" ||
              checked.snapshot.contentSha256 !== expected.snapshot.contentSha256 || identityFields.some(key => checked.snapshot[key] !== expected.snapshot[key]))
            throw Error("PDF 来源在准备期间发生变化，问题尚未发送。请重新准备资料。");
          const material = await guardedCall("context.build", { scope: { kind: "papers", items: [paperId] }, question: text.trim(),
            sourcesOnly: true, prepare: false, offline: true, allowUnverifiedParse: false });
          const chosen = (material.sources || []).find((item: Row) => item.paperId === paperId);
          if (chosen?.attachmentKey !== expected.attachmentKey || chosen.level === "excluded")
            throw Error("PDF 附件选择在准备期间发生变化，问题尚未发送。请重新准备资料。");
        }
        const finalBundle = await guardedCall("context.project.catalog", catalogArgs);
        if (catalogIdentity(checkpoint) !== catalogIdentity(finalBundle))
          throw Error("项目成员或来源在准备期间发生变化，问题尚未发送。请重新准备资料。");
        await verifyPreparedContext(guardedCall, finalBundle, text.trim());
        if (!preparedCurrent()) throw Error("项目讨论或资料范围已变化，问题尚未发送。");
        bundle = finalBundle;
      }
      if (!current() || sessionId !== readingStore.sessionId) throw Error("项目讨论已变化，问题尚未发送。");
      const configured = resolveGeneration(settings, "agent", agentRequestGeneration, "agent", undefined, executionAgent);
      const request = projectQuestionRequest({ workspaceId, project: linked, question: text.trim(), bundle, sessionId, runId,
        continuationText: continuationNavigationText(continuationHistory(readingStore.session)),
        messages: readingStore.detail.messages || [], route: { kind: "agent", agentKind: agentKind(state), adapter: state.adapter, backendInstance: state.backendInstance },
        cwd: retryRecord?.origin?.cwd || readingWorkingDirectory() });
      Object.assign(request, configured.config, { configurationSource: configured.configurationSource });
      materialStatus.showPrepared(bundle);
      setLiveBusinessModelRequest(request);
      questionPreparing.current = false;
      latestAnswerPending.current = false;
      stayAtLatest.current = true;
      setShowLatest(false);
      if (retryRecord?.modelRunId) retryOf.current.set(runId, retryRecord.modelRunId);
      const result = await host.models.run(request);
      if (current() && sessionId === readingStore.sessionId) {
        setPrompt(previous => previous === text ? "" : previous);
        if (result.persistence?.status === "pending") setModelSaveIssue("模型结果保存待重试，请先保存已有成果。");
      }
    } catch (failure) {
      await savePreparationDiagnostic(runId, text, failure, { module: "projects", projectId, objectId: projectId });
      if (current()) setError(errorText(failure));
    }
    finally {
      requestGenerationSnapshots.current.delete(runId);
      setLiveBusinessModelRequest(previous => previous?.requestId === runId ? undefined : previous);
      questionPreparing.current = false;
      objectTaskPreparing.current = false;
      objectTaskRunId.current = "";
      setQuestionPreparationBusy(false);
      refreshAgentBusy();
      await refreshReadingHistory();
    }
  }
  async function sendPaperQuestion(text: string, value: AgentContextValue, retryRecord?: ContextRecord) {
    const workspaceId = getWorkspaceIdentity() || "";
    if (agentOperations.current.owner || agentControl.current || agentState.turnId || workspaceChanging.current ||
        localDeletionBusyRef.current || noteAppendBusyRef.current || answerSaveBusyRef.current) {
      setError("请等待当前任务或保存操作结束。"); return;
    }
    const runId = crypto.randomUUID();
    bindRequestGeneration(runId);
    host.models.beginPreparation?.(runId, { route: { kind: "agent", agentKind: executionAgent }, ...agentDisplayedGeneration });
    questionPreparing.current = true; objectTaskRunId.current = runId; objectTaskCancelled.current = false;
    setQuestionPreparationBusy(true); refreshAgentBusy();
    const input = askInput(value, agentLatest.current.options, text.trim());
    const originalRange = JSON.stringify({ scope: input.scope, excluded: input.excluded, choices: input.attachmentChoices });
    let sessionId = readingStore.sessionId;
    const current = () => objectTaskRunId.current === runId && !objectTaskCancelled.current && workspaceId === getWorkspaceIdentity() && !workspaceChanging.current &&
      (!sessionId || sessionId === readingStore.sessionId) &&
      originalRange === JSON.stringify((() => { const next = askInput(agentLatest.current.value, agentLatest.current.options, text.trim());
        return { scope: next.scope, excluded: next.excluded, choices: next.attachmentChoices }; })());
    const origin: ModelRunOrigin = retryRecord?.origin as ModelRunOrigin || { module: section === "workspace" ? "reader" : "agent", objectId: tab?.paper?.id || selected?.id, cwd: readingWorkingDirectory() };
    try {
      const pending = await host.models.pendingSaves?.();
      if (!current()) throw Error("论文资料范围或工作区已变化，问题尚未发送。");
      if (pending?.length || readingSave.error || readingSave.draftConflict) throw Error("请先处理待保存结果或会话草稿，再发送新问题。");
      const preparedSession = await readingStore.ensure(latestReadingInput.current);
      sessionId = preparedSession.id;
      if (!current() || sessionId !== readingStore.sessionId) throw Error("论文讨论或资料范围已变化，问题尚未发送。");
      await readingStore.flush(); objectTaskPreparing.current = true;
      const connection = await connectionService.ensure("view", readingProviderIdentity(readingStore.session)?.connectionDefaultCwd);
      if (!connection || connection.autoConnection?.status === "failed") throw Error(connection?.autoConnection?.reason || "当前 Agent 连接尚未确认。");
      const state = await call("agent.state");
      if (!current() || sessionId !== readingStore.sessionId) throw Error("论文讨论或资料范围已变化，问题尚未发送。");
      if (!state.inferenceReady || state.turnId) throw Error("当前 Agent 尚未就绪，请检查连接状态。");
      const identity = readingProviderIdentity(readingStore.session);
      if (identity && readingStore.session?.providerThreadId && !sameAgentBackend(identity, state))
        throw Error("当前讨论属于原 Agent 连接，请切回原连接继续，或新建会话使用当前 Agent。");
      const guardedCall = (op: string, args?: Row) => {
        if (!current()) return Promise.reject(Error("论文资料范围或工作区已变化，准备已停止。"));
        return callInWorkspace(workspaceId, op, args || {});
      };
      const bundle = retryRecord?.context || await preparePaperQuestion(guardedCall, { question: text.trim(), scope: input.scope,
        excluded: input.excluded, attachmentChoices: input.attachmentChoices, maxCharacters: input.budget?.maxCharacters }, async sources => {
        const { preparePdfSources } = await import("../features/reader/pdf-material");
        return preparePdfSources(guardedCall, workspaceId, sources);
      });
      await verifyPreparedContext(call, bundle, text.trim());
      if (!current() || sessionId !== readingStore.sessionId) throw Error("论文讨论或资料范围已变化，问题尚未发送。");
      const configured = resolveGeneration(settings, "agent", agentRequestGeneration, "agent", undefined, executionAgent);
      const request = paperQuestionRequest({ workspaceId, question: text.trim(), bundle, sessionId, runId, origin,
        continuationText: continuationNavigationText(continuationHistory(readingStore.session)),
        continuationSummary: continuationHistory(readingStore.session),
        messages: readingStore.detail.messages || [], route: { kind: "agent", agentKind: agentKind(state), adapter: state.adapter, backendInstance: state.backendInstance },
        cwd: retryRecord?.origin?.cwd || readingWorkingDirectory() });
      Object.assign(request, configured.config, { configurationSource: configured.configurationSource });
      materialStatus.showPrepared(bundle); setLiveBusinessModelRequest(request);
      questionPreparing.current = false; latestAnswerPending.current = false; stayAtLatest.current = true; setShowLatest(false);
      if (retryRecord?.modelRunId) retryOf.current.set(runId, retryRecord.modelRunId);
      const result = await host.models.run(request);
      if (current() && sessionId === readingStore.sessionId) {
        setPrompt(previous => previous === text ? "" : previous);
        if (result.persistence?.status === "pending") setModelSaveIssue("模型结果保存待重试，请先保存已有成果。");
      }
    } catch (failure) {
      await savePreparationDiagnostic(runId, text, failure, origin);
      if (current()) setError(errorText(failure));
    }
    finally {
      requestGenerationSnapshots.current.delete(runId);
      setLiveBusinessModelRequest(previous => previous?.requestId === runId ? undefined : previous);
      if (objectTaskRunId.current === runId) {
        const refresh = current();
        questionPreparing.current = false; objectTaskPreparing.current = false; objectTaskRunId.current = "";
        setQuestionPreparationBusy(false); refreshAgentBusy();
        if (refresh) await refreshReadingHistory();
      }
    }
  }
  function useSelection(s: Selection, action: string) {
    if (objectTaskRef.current) { setError("对象任务使用已确认的资料。请新建对话后加入这段原文。"); setAgentVisible(true); return; }
    // The selection belongs to the attachment it was made in, so its links lead back there.
    const attachmentKey: string =
      s.attachmentKey ||
      (tab?.kind === "pdf" ? tab.source?.attachmentKey : undefined) ||
      "";
    setContext({ ...s, attachmentKey });
    agentPreview.current = undefined;
    if (agentLatest.current.value.scope.mode === "none") changeAgentContext({ ...agentLatest.current.value, scope: { mode: "selection" } });
    setAgentVisible(true);
    setQuestionFocusRequest(value => value + 1);
    if (action !== "加入上下文")
      setPrompt(
        `${action}以下论文原文。保留关键符号与单位，用中文说明，按每页选文分别引用 ${(s.segments?.length ? s.segments : [s]).map((segment) => `[第 ${segment.page} 页](${paperLink(s.paperId, segment.page, attachmentKey, s.sourceSnapshot)})`).join("、")}。`,
      );
  }
  /** Whether the agent may be claimed for a request made through host.models. */
  async function modelBegin(operationId: string, modelRunId = operationId) {
    await freshAgentRouteSettings();
    if (
      questionPreparing.current ||
      (objectTaskPreparing.current && (objectTaskRunId.current !== modelRunId || objectTaskCancelled.current)) ||
      workspaceChanging.current ||
      agentControl.current ||
      !agentOperations.current.begin(operationId, "model", adapter, feedbackScope)
    )
      return false;
    operationModelRuns.current.set(operationId, { runId: modelRunId, workspaceId: getWorkspaceIdentity() || "" });
    publishOperationActivity(operationId, { ...beginAgentStreamActivity(), operationId });
    refreshAgentBusy();
    return true;
  }
  /** One agent turn for host.models; resolves with the final answer. */
  async function modelTurn(
    operationId: string,
    args: Parameters<AgentTurnHost["turn"]>[1],
  ) {
    const modelRunId = args.modelRunId || operationId;
    try {
      await freshAgentRouteSettings();
      if (args.visible && args.contextRecord?.agentTask) {
        const task = savedAgentTask(args.contextRecord.agentTask, getWorkspaceIdentity() || "");
        const sessionTask = savedAgentTask(readingStore.session?.scope?.agentTask, getWorkspaceIdentity() || "");
        if (!task || !sessionTask || args.contextRecord.sessionId !== readingStore.sessionId || agentTaskKey(task) !== agentTaskKey(sessionTask))
          throw Error("模型任务与当前对象会话不一致，原会话保持，本次问题尚未发送。");
      }
      let state = await call("agent.state");
      agentOperations.current.ensure(operationId);
      if (args.visible && args.providerPrepared) {
        const workspaceId = getWorkspaceIdentity() || "";
        const task = savedAgentTask(args.contextRecord?.agentTask, workspaceId);
        const sessionTask = savedAgentTask(readingStore.session?.scope?.agentTask, workspaceId);
        const priorMessages = readingStore.detail.messages || [];
        if (!task?.businessTools || !sessionTask || args.contextRecord?.freshBusinessSession !== true ||
            args.contextRecord.modelRunId !== modelRunId || args.contextRecord.sessionId !== readingStore.sessionId ||
            agentTaskKey(task) !== agentTaskKey(sessionTask) ||
            !matchesBusinessSessionSnapshot(args.contextRecord.businessSessionSnapshot, readingStore.session, priorMessages) ||
            typeof state.threadId !== "string" || !state.threadId.trim() || state.threadId === readingStore.session?.providerThreadId || !state.connected || state.turnId)
          throw Error("已准备的业务线程与当前会话、任务或消息身份不一致，本次问题尚未发送。");
        const adoptedSnapshot = { ...captureBusinessSessionSnapshot(readingStore.session, priorMessages), providerThreadId: state.threadId };
        const replayRequired = priorMessages.length > 0;
        await readingStore.bindProvider(state.threadId, replayRequired, agentConversation(state, state.adapter === "acp" ? "retained" : sessionRetention));
        agentOperations.current.ensure(operationId);
        const adoptedTask = savedAgentTask(readingStore.session?.scope?.agentTask, workspaceId);
        if (workspaceId !== getWorkspaceIdentity() || args.contextRecord.sessionId !== readingStore.sessionId ||
            !adoptedTask || agentTaskKey(task) !== agentTaskKey(adoptedTask) ||
            !matchesBusinessSessionSnapshot(adoptedSnapshot, readingStore.session, readingStore.detail.messages || []))
          throw Error("业务线程尚未被当前会话确认采用，本次问题尚未发送。");
        args.onProviderAdopted?.();
        historyReplay.current = replayRequired;
        providerResetRequired.current = false;
        setThreadId(state.threadId);
      } else if (args.visible) state = await ensureReadingProvider(operationId, state);
      agentOperations.current.configure(operationId, state.adapter || adapter);
      setAgentState(state);
      const snapshots = await verifyModelSourceSnapshots(call, args.context, { modelRunId, question: args.context?.question });
      const history = args.visible && historyReplay.current && args.contextRecord?.progressiveProject !== true && args.contextRecord?.progressivePaper !== true ? historyWindow(args.providerPrepared ? readingStore.detail.messages || [] : messages, 24_000, continuationHistory(readingStore.session)) : undefined;
      const requestText = (history?.text || "") + args.text;
      const evidence = requestContext(args.context, snapshots, history?.range);
      if (args.visible) {
        await freshAgentRouteSettings();
        const record: ContextRecord = { ...legacyRecord(evidence || { items: [], sources: [], characters: 0, partialCoverage: false }, args.userQuestion || args.text)!, ...args.contextRecord, context: evidence, sourceSnapshots: snapshots, ...(history ? { historyRange: history.range } : {}), modelRunId };
        operationRecords.current.set(operationId, record);
        const begun = await readingStore.begin(operationId, { question: args.userQuestion ?? args.purpose, requestPrompt: requestText, context: evidence || {}, contextRecord: record, sources: snapshots, uiOperationId: operationId, messageId: crypto.randomUUID(), assistantMessageId: crypto.randomUUID(), generation: { requested: args.generation || {}, sent: {}, confirmed: { model: null, reasoningEffort: null, temperature: null, maxTokens: null }, configurationSource: args.configurationSource || "model-runner", capabilitySource: "pending-validation" } });
        if (begun.reused) throw Error("此请求已登记，没有重复发起推理。");
        setMessages((begun.messages || []).map((message: Row) => message.id === begun.assistantMessageId ? { ...message, uiOperationId: operationId, contextRecord: record, streamActivity: beginAgentStreamActivity() } : message));
      }
      const completion = new Promise<Row>((resolve, reject) => {
        activeSkill.current = {
          id: "model",
          logId: operationId,
          operationId,
          resolve,
          reject,
          text: "",
        };
      });
      const outcome = completion.then(
        (value) => ({ value }),
        (error) => ({ error }),
      );
      try {
        const response = await submitAgentOperation(
          operationId,
          { text: requestText, context: args.contextRecord?.progressiveProject === true || args.contextRecord?.progressivePaper === true ? undefined : evidence, cwd: args.cwd, generation: args.generation, generationSelection: args.generationSelection, configurationSource: args.configurationSource },
          !args.visible,
          { initialText: typeof args.contextRecord?.initialMaterialText === "string" ? args.contextRecord.initialMaterialText : args.context == null ? null : undefined,
            historyText: history?.text || "",
            readReceipts: args.contextRecord?.projectReadTrace || args.contextRecord?.paperReadTrace,
            identity: { workspaceId: getWorkspaceIdentity() || "", runId: modelRunId, projectId: args.contextRecord?.projectId } },
          args.inputObserver,
        );
        if (args.visible) watchSources(operationId);
        if (args.visible && historyReplay.current) {
          await readingStore.bindProvider(response.threadId || response.sessionId || state.threadId, false);
          historyReplay.current = false;
        }
        void call("agent.state")
          .then(setAgentState)
          .catch(() => undefined);
      } catch (e) {
        throw await submissionFailed(operationId, Error(errorText(e)));
      }
      const ended = await outcome;
      if ("error" in ended) throw ended.error;
      return agentTurnResult(ended.value, operationReceipts.current.get(operationId));
    } catch (failure) {
      // A request that never reached a running turn must not keep the agent claimed.
      if (
        agentOperations.current.owns(operationId) &&
        agentOperations.current.owner!.stage === "preparing"
      )
        releaseAgentOperation(operationId);
      throw failure;
    }
  }
  /** Blocks sending and reconnecting while a request's conversation is switched back. */
  async function modelControl<T>(action: () => Promise<T>) {
    agentControl.current = true;
    ++agentStateRefreshRequest.current;
    refreshAgentBusy();
    try {
      return await action();
    } finally {
      agentControl.current = false;
      refreshAgentBusy();
      void refreshAgentEventState();
    }
  }
  /** Applies a change of the context controls; the budget is the one stored preference. */
  function changeAgentContext(next: AgentContextValue) {
    if (objectTaskRef.current) return;
    if (next.budget !== agentLatest.current.value.budget)
      void call("settings.set", {
        key: "agentContextBudget",
        value: next.budget,
      }).catch((e) => setError("保存资料预算 · " + errorText(e)));
    agentPreview.current = undefined;
    agentLatest.current = { ...agentLatest.current, value: next };
    setAgentCtx(next);
  }
  /** A step offered under a source: choose its PDF, leave it out, restore it. */
  async function contextAction(action: SourceAction) {
    try {
      const outcome = await performSourceAction(action, {
        call,
        pickAttachment: host.pickAttachment,
        current: () => agentLatest.current,
      });
      if (outcome.value) changeAgentContext(outcome.value);
      if (outcome.notice) flash(outcome.notice);
      else if (outcome.value) flash("已用于下一次提问。");
    } catch (e) {
      setError(errorText(e));
    }
  }
  /** Puts a prepared task in front of the user: instructions in the box, evidence fixed. */
  function stageTask(task: PreparedTask, notice: string) {
    if (objectTaskRef.current) {
      void openAgentTask({ formatVersion: 1, workspaceId: getWorkspaceIdentity() || "", origin: { module: "agent" },
        title: task.record.purpose, intent: "discuss", sourceVersion: task.record.material || task.record.preparedAt,
        instructions: task.prompt, question: task.prompt, context: task.context, contextRecord: task.record }).catch(problem => setError(errorText(problem)));
      return;
    }
    if (task.choices.length)
      changeAgentContext({
        ...agentLatest.current.value,
        picks: {
          ...agentLatest.current.value.picks,
          ...Object.fromEntries(
            task.choices.map((ref) => [ref.paperId, ref.attachmentKey]),
          ),
        },
      });
    setAgentTask(task);
    setPrompt(task.prompt);
    setAgentVisible(true);
    const earlier = findEarlierAnswer(messages, task.record.material);
    flash(
      earlier
        ? "这批资料上已经有一条相同任务的回答（见对话中的上一条）；确认需要时再发送。"
        : notice,
    );
  }
  function taskSources(ids: string[]) {
    const { picks } = agentLatest.current.value;
    return ids.map((paperId) =>
      picks[paperId] ? { paperId, attachmentKey: picks[paperId] } : paperId,
    );
  }
  function attachmentChoices(): AttachmentRef[] {
    return Object.entries(agentLatest.current.value.picks).map(
      ([paperId, attachmentKey]) => ({ paperId, attachmentKey }),
    );
  }
  async function readSections(request: SectionRequest) {
    await run("精读章节", async () => {
      const headings = request.sections.map((entry) => entry.heading);
      const task = await prepareSectionReading(call, {
        paperId: request.ref.paperId,
        attachmentKey: request.ref.attachmentKey,
        title: request.title,
        sectionIds: request.sections.map((entry) => entry.sectionId),
        question:
          prompt.trim() ||
          `精读《${request.title}》的以下章节，说明其中的方法、数据与结论：${headings.join("、")}`,
        maxCharacters: documentBudgets[agentLatest.current.value.budget],
      });
      stageTask(task, "章节原文已读取，请在 Agent 面板检查后发送。");
    });
  }
  function recordOf(message: Row): ContextRecord | undefined {
    if (message.contextRecord) return message.contextRecord as ContextRecord;
    // A message stored before records existed: a reader selection or a 0.1.3 bundle.
    const cache = recordCache.current;
    if (!cache.has(message))
      cache.set(
        message,
        legacyRecord(message.context, String(message.text || "")),
      );
    return cache.get(message);
  }
  async function saveWorkbenchAnswer(message: Row, record: ContextRecord, earlier: ContextRecord[] = [], archived = false, selectedText?: string) {
    if (noteAppendBusyRef.current || answerSaveBusyRef.current || localDeletionBusyRef.current || workspaceChanging.current || !message.text?.trim()) return;
    const workspaceId = getWorkspaceIdentity() || "", sessionId = readingStore.sessionId;
    const attemptId = message.currentAttemptId || message.attemptId;
    const input = structuredClone({ record, text: selectedText || message.text, earlier, model: message.model || message.generation?.confirmed?.model || "",
      truncated: message.truncated === true || message.status !== "completed", answeredAt: message.completedAt || message.updatedAt, generation: message.generation });
    noteAppendBusyRef.current = true; setNoteAppendBusy(true);
    try {
      await withAgentControl(async () => {
        if (!workspaceId || workspaceId !== getWorkspaceIdentity() || workspaceChanging.current || !archived && readingStore.sessionId !== sessionId)
          throw Error("回答或工作区已变化，请重新核对本条回答后保存。");
        if (!archived && !messages.some(item => item.id === message.id && (item.currentAttemptId || item.attemptId) === attemptId && item.text === message.text && item.status === message.status && item.contextRecord?.modelRunId === record.modelRunId))
          throw Error("本条回答已有新生成尝试，请重新选择需要保存的回答。");
        if (!archived) await readingStore.flush();
        const requireCurrentAnswer = () => {
          const detail = readingStore.detail;
          const currentMessage = detail.messages?.find((item: Row) => item.id === message.id);
          const currentAttempt = detail.attempts?.find((item: Row) => item.id === attemptId && item.sessionId === sessionId && item.messageId === message.id);
          const current = currentMessage && (currentMessage.currentAttemptId || currentMessage.attemptId) === attemptId &&
            (attemptId ? currentAttempt && currentAttempt.text === message.text && currentAttempt.status === message.status &&
              currentAttempt.contextRecord?.modelRunId === record.modelRunId :
              currentMessage.text === message.text && currentMessage.status === message.status && currentMessage.contextRecord?.modelRunId === record.modelRunId);
          if (workspaceId !== getWorkspaceIdentity() || workspaceChanging.current || !archived && (readingStore.sessionId !== sessionId || !current))
            throw Error("回答或工作区已变化，请重新选择本条回答后保存。");
        };
        requireCurrentAnswer();
        const savedInput = archived ? input : structuredClone({ ...input, ...sessionAnswerSnapshot(message, input.record, readingStore.detail, sessionId) });
        const noteId = await saveAgentAnswerNote((op, args) => { requireCurrentAnswer(); return callInWorkspace(workspaceId, op, args); }, savedInput);
        if (workspaceId !== getWorkspaceIdentity()) return;
        await refreshLocalNotes(noteId);
        flash("本条回答与来源已保存为研究笔记。", { workspaceId, noteId, title: record.question || "研究回答" });
      });
    } finally { noteAppendBusyRef.current = false; setNoteAppendBusy(false); }
  }
  function askAgent(ask: AgentAsk) {
    if (objectTaskRef.current) {
      const task: AgentTaskContext = { formatVersion: 1, workspaceId: getWorkspaceIdentity() || "", origin: { module: "library" },
        title: `文献证据问答 · ${scopeLabel(ask.scope)}`, intent: "discuss", sourceVersion: JSON.stringify([ask.scope, ask.selection || null]),
        instructions: "使用指定资料回答用户问题，给出可核验来源，区分事实、推断和资料缺口。", question: ask.question, scope: ask.scope };
      void openAgentTask(task).then(async () => {
        if (ask.send && ask.question?.trim() && objectTaskRef.current && agentTaskKey(objectTaskRef.current) === agentTaskKey(task)) await sendObjectTask(ask.question);
      }).catch(problem => setError(errorText(problem)));
      return;
    }
    setAgentVisible(true);
    if (!ask.send) setQuestionFocusRequest(value => value + 1);
    setAgentTask(undefined);
    const next = applyAsk(
      agentLatest.current.value,
      ask,
      ask.scope.kind === "selection" ? undefined : scopeLabel(ask.scope),
    );
    changeAgentContext(next);
    const selection = (ask.selection as ReaderContext | undefined) ?? context;
    if (ask.selection) setContext(selection);
    if (ask.question !== undefined) setPrompt(ask.question);
    if (ask.send && ask.question?.trim())
      void send(ask.question, next, selection, false);
  }
  function scopeLabel(scope: ContextScope | ProjectKnowledgeScope) {
    if (scope.kind === "project") return `项目“${projects.find(project => project.id === scope.projectId)?.name || scope.projectId}”`;
    if (scope.kind === "attachment") {
      const title = [...papers, ...tabs.map((t) => t.paper)].find(
        (row) => row?.id === scope.paperId,
      );
      // The attachment leads: the control shortens long labels from the end.
      return `附件 ${scope.attachmentKey} ·《${title ? paperTitle(title) : scope.paperId}》`;
    }
    if (scope.kind === "papers") return `${scope.items.length} 篇文献`;
    if (scope.kind === "collection")
      return `分类“${collections.find((c) => c.key === scope.collectionKey)?.name || scope.collectionKey}”${scope.includeSubcollections ? "（含子分类）" : ""}`;
    if (scope.kind === "library") return "全部已建立索引的文献";
    return "当前选区";
  }
  function openExternal(href: string) {
    if (href.startsWith("rwb://")) {
      link(href);
      return;
    }
    let address: URL;
    try { address = new URL(href); } catch { return; }
    if (!["http:", "https:"].includes(address.protocol) || address.username || address.password) return;
    void openUrl(address.href.replace(/^https:\/\/dx\.doi\.org\//i, "https://doi.org/")).catch(
      (failure) => setError("打开链接 · " + errorText(failure)),
    );
  }
  async function refreshLibrary() {
    const controller = sourceSync.current;
    const workspaceId = getWorkspaceIdentity();
    if (!controller) throw Error("文献库更新尚未准备好，请稍后重试。");
    await controller.refresh(true, false, true);
    if (workspaceId !== getWorkspaceIdentity()) return;
    const result = controller.state;
    if (["failed", "cancelled", "superseded"].includes(result.lastResultStatus)) throw Error(result.lastError || "本次文献库更新未完成，已保存的内容仍可阅读。");
    const counts = result.lastSummary || result.lastCounts;
    if (!counts) { flash("已核对文献库；当前来源尚未返回可确认的变化数量。"); return; }
    const changed = ["added", "updated", "removed", "attachments", "notes", "collections"].some(key => Number(counts[key]) > 0);
    flash(changed ? `文献库已更新：新增 ${counts.added || 0}、更新 ${counts.updated || 0}、移除 ${counts.removed || 0}；附件 ${counts.attachments || 0}、来源笔记 ${counts.notes || 0}、分类 ${counts.collections || 0}。` : "文献库已是最新，没有新增或变更。");
  }

  async function persistChat() {
    if (readingSave.draftConflict || readingSave.draftBackups?.length) { await reviewChatDraft(); return; }
    const workspaceId = getWorkspaceIdentity();
    const projectId = currentProjectRef.current;
    const originalOwner = agentOperations.current.owner;
    const originalSessionId = readingStore.sessionId;
    let sessionId = originalSessionId;
    const current = () => agentOperations.current.owner === originalOwner && workspaceId === getWorkspaceIdentity() && projectId === currentProjectRef.current &&
      (!sessionId || sessionId === readingStore.sessionId) && !workspaceChanging.current;
    const input = inputOwnerReady ? { text: prompt, defaults: latestReadingInput.current } : draftOwnerInput.current;
    if (input) readingStore.draft(input.text, input.defaults);
    const confirmation = await readingStore.flush({ reportUnconfirmed: true });
    if (!current()) return;
    sessionId = readingStore.sessionId;
    if (!confirmation.confirmed || confirmation.sessionId !== sessionId)
      throw Error("本地保存未确认，请先复制当前回答，再重试保存或核对历史记录。");
    if (!inputOwnerReady) setAgentDraftRetry(value => value + 1);
    await refreshReadingHistory();
    if (!current()) return;
    const saved = sessionId ? await call("reading.get", { sessionId }) : undefined;
    if (!current()) return;
    if (saved?.note?.id) {
      readingStore.noteSaved(sessionId, saved);
      setDetailRefresh(value => value + 1);
      const notes = await call("notes.list");
      if (!current()) return;
      setVaultNotes(entries(notes));
      await refreshLocalNotes(saved.note.id);
      if (!current()) return;
      void broadcastNoteSaved(saved.note.id, saved.note.paperId).catch(failure => {
        if (current()) setError("会话已保存，其他笔记窗口尚未收到更新 · " + errorText(failure));
      });
      flash(`会话与草稿已保存到《${saved.note.title}》`, { workspaceId: workspaceId!, noteId: saved.note.id, title: saved.note.title });
    } else flash("会话与草稿已保存在本地。");
  }
  async function reviewChatDraft() {
    const conflict = await readingStore.prepareDraftConflict();
    setDraftMerge(conflict?.local.draft || prompt);
    setDraftReview(true);
  }
  async function resolveChatDraft(resolution: "local" | "incoming" | "merge") {
    setDraftResolving(true);
    try {
      const conflict = readingSave.draftConflict;
      const fields = resolution === "merge" && conflict ? { ...conflict.local, draft: draftMerge } : undefined;
      const result = await readingStore.resolveDraft(resolution, fields);
      if (result?.resolved !== true) throw Error("草稿处理尚未确认，请重新查看当前状态。");
      setDraftReview(false);
      await restoreSessionSource(readingStore.detail);
      flash("草稿处理结果已保存，双方副本保留在会话记录中");
    } finally { setDraftResolving(false); }
  }
  async function restoreChatDraftBackup(value: ReadingDraftBackup) {
    await readingStore.restoreDraftBackup(value);
    setDraftMerge(value.fields.draft || "");
  }
  async function restoreReadingSession(id: string) {
    if (localDeletionBusyRef.current) throw Error("正在处理本地记录，请等待结果后打开会话。");
    if (noteAppendBusyRef.current) throw Error("正在保存人工补充，请等待结果后切换会话。");
    if (answerSaveBusyRef.current) throw Error("正在保存或核对 Zotero 笔记，请等待结果后切换会话。");
    closeAnswerSave();
    if (agentOperations.current.owner || objectTaskPreparing.current || questionPreparing.current || latestAgentState.current.turnId) throw Error("请结束当前回答后再打开会话。");
    await withAgentControl(async () => {
      if (!(await flushVisibleNote())) throw Error("请先保存或处理人工笔记草稿，再打开会话。");
      await loadReadingSession(id);
    });
  }
  async function loadReadingSession(id: string) {
      stayAtLatest.current = true;
      latestAnswerPending.current = true;
      await readingStore.load(id);
      requestGenerationRevision.current++;
      setAgentRequestGeneration({});
      providerResetRequired.current = false;
      await restoreSessionSource(readingStore.detail);
      const restoredTab = readingViewRef.current.tab;
      if (sideNote && restoredTab?.kind === "pdf") await loadSideNoteForPaper(restoredTab.paper, readingHistory, restoredTab.id);
      setAgentTask(undefined);
      agentPreview.current = undefined;
      flash("本地会话已恢复，连接模型后可以继续；不会自动重新发送问题。");
  }
  async function openResearchFromTask(runId: string) {
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId) return false;
    const requestId = ++discoveryOpenRequest.current;
    const saved = await call("research.roles.run.status", { runId });
    if (getWorkspaceIdentity() !== workspaceId || discoveryOpenRequest.current !== requestId || saved.runId !== runId || saved.mode !== "role")
      throw Error("该调研记录未能在当前工作区确认，请刷新记录后重试。");
    const isCurrent = () => getWorkspaceIdentity() === workspaceId && discoveryOpenRequest.current === requestId;
    return waitForTaskPresentation({ target: { workspaceId, requestId, runId }, eventName: "rwb-role-run-opened", isCurrent,
      navigate: async () => {
        if (!(await selectSection("discovery")) || !isCurrent()) return false;
        setDiscoveryHistoryTarget({ id: runId, request: requestId });
        return true;
      },
    });
  }

  async function openSummaryFromTask(paperId: string, summaryId?: string, runId?: string) {
    const workspaceId = getWorkspaceIdentity(), requestId = ++summaryTaskOpenRequest.current;
    if (!workspaceId || (!summaryId && !runId)) return false;
    const isCurrent = () => getWorkspaceIdentity() === workspaceId && summaryTaskOpenRequest.current === requestId;
    if (!(await flushVisibleNote()) || !isCurrent()) return false;
    if (runId) {
      const saved = await call("summaries.run.get", { runId });
      if (!isCurrent() || saved.run?.id !== runId || saved.run?.paperId !== paperId || (summaryId && saved.run?.summaryId !== summaryId)) return false;
    }
    const target = { workspaceId, requestId, paperId, summaryId, runId };
    return waitForTaskPresentation({ target, eventName: "rwb-summary-task-opened", isCurrent,
      navigate: async () => {
        if (!(await selectSection("summaries")) || !isCurrent()) return false;
        setSummaryTarget({ papers: [paperId] });
        setSummaryFocusId(summaryId || "");
        setSummaryContinueRunId(summaryId ? "" : runId || "");
        setSummarySubview(summaryId ? "results" : "generate");
        setSummaryRequest(value => value + 1);
        setSummaryTaskOpenTarget(target);
        return true;
      },
    });
  }
  async function openJournalClubFromTask(runId: string) {
    const workspaceId = getWorkspaceIdentity(), requestId = ++journalTaskOpenRequest.current;
    if (!workspaceId) return false;
    const isCurrent = () => getWorkspaceIdentity() === workspaceId && journalTaskOpenRequest.current === requestId;
    const saved = await call("journal-club.run.get", { id: runId, workspaceId });
    if (!isCurrent() || saved.run?.id !== runId || saved.run?.workspaceId !== workspaceId) return false;
    const target = { workspaceId, requestId, runId };
    return waitForTaskPresentation({ target, eventName: "rwb-journal-club-run-opened", isCurrent,
      navigate: async () => {
        if (!(await selectSection("skills")) || !isCurrent()) return false;
        setSkillModuleView("installed"); setSelectedSkillId("zotero-journal-club");
        setSkillUseRequest({ workspaceId, skillId: "zotero-journal-club", serial: ++skillUseSerial.current });
        setJournalTaskOpenTarget(target);
        return true;
      },
    });
  }
  async function openSummaryConversation(runId: string) {
    if (localDeletionBusyRef.current) throw Error("正在处理本地记录，请等待结果后打开总结问答。");
    await run("打开总结问答", async () => {
      if (agentBusy || agentState.turnId || noteAppendBusyRef.current || answerSaveBusyRef.current)
        throw Error("请等待当前任务结束后，再打开总结对话。");
      if (!(await flushVisibleNote())) return;
      const imported = await call("summaries.conversation.open", { runId });
      if (!imported.sessionId) throw Error("总结对话尚未保存完成。");
      await restoreReadingSession(imported.sessionId);
      setAgentVisible(true);
      await refreshReadingHistory();
      const providerThreadId = imported.session?.providerThreadId;
      const identity = readingProviderIdentity(imported.session);
      if (agentState.connected && agentState.adapter !== "acp" && providerThreadId && sameAgentBackend(identity, agentState)) {
        await withAgentControl(async () => {
          try {
            await call("agent.resume", agentResumeArgs(identity, providerThreadId));
            setAgentState(await call("agent.state"));
            flash("已打开总结问答，可以继续讨论这份总结。");
          } catch (failure) {
            flash(`已打开本地总结问答，${agentName(identity)} 会话尚未恢复。` + errorText(failure));
          }
        });
      } else flash("已打开本地总结问答；连接模型后可以继续，不会自动发送问题。");
    });
  }
  async function freshReadingSession(p: Row | null | undefined = selected) {
    if (localDeletionBusyRef.current) throw Error("正在处理本地记录，请等待结果后新建会话。");
    if (noteAppendBusyRef.current) throw Error("正在保存人工补充，请等待结果后新建会话。");
    if (answerSaveBusyRef.current) throw Error("正在保存或核对 Zotero 笔记，请等待结果后新建会话。");
    closeAnswerSave();
    if (agentBusy || agentState.turnId) throw Error("请先结束当前回答。");
    const defaultKind = settings.agentAnswerDefaultKind;
    if ((defaultKind === "codex" || defaultKind === "claude-code") && defaultKind !== executionAgent) await chooseExecutionAgent(defaultKind);
    changeAgentRequestGeneration({});
    setTaskWorkingDirectory("");
    await withAgentControl(async () => {
    if (!(await flushVisibleNote())) throw Error("请先保存或处理人工笔记草稿，再新建会话。");
    await readingStore.flush();
    stayAtLatest.current = true;
    latestAnswerPending.current = false;
    let providerThreadId = "";
    let providerConversation: Row | undefined;
    const currentAgent = await call("agent.state");
    if (currentAgent.connected) {
      const result = await call("agent.new", { ...newAgentSessionArgs(currentAgent.adapter, sessionRetention), cwd: resolveWorkingDirectory({
        projectDirectory: projects.find(project => project.id === currentProjectRef.current)?.workingDirectory,
        feature: executionDirectoryFeature({module:activity},section),
        settings: latestGenerationSettings.current, workspaceDirectory: workspaceInfoRef.current?.path,
      }).path });
      providerThreadId = result.threadId || result.thread?.id || result.sessionId || "";
      providerConversation = agentConversation({ adapter: currentAgent.adapter, agentKind: agentKind(currentAgent), backendInstance: currentAgent.backendInstance, ...result }, sessionRetention);
      setAgentState(await call("agent.state"));
    }
    const attachment = tab?.kind === "pdf" && tab.paper?.id === p?.id ? { paperId: p?.id, attachmentKey: tab.source?.attachmentKey || "local", title: p ? paperTitle(p) : undefined, sourceSnapshot: tab.source?.sourceSnapshot } : undefined;
    const nextContext: AgentContextValue = { ...agentCtx, scope: attachment && attachment.attachmentKey !== "local" ? { mode: "fixed", scope: { kind: "attachment", paperId: attachment.paperId!, attachmentKey: attachment.attachmentKey }, label: "当前阅读附件" } : { mode: "auto" } };
    const projectSession = p === null && activity === "projects";
    const defaults = sessionReadingInput(undefined, { ...latestReadingInput.current, title: projectSession ? `${projects.find(project => project.id === currentProject)?.name || "项目"} · 讨论` : p ? paperTitle(p) : "连续阅读会话", paperId: p?.id, providerThreadId, scope: nextContext, readerState: projectSession ? { active: "", page: 1, layout } : { active, page, layout, attachment } });
    await readingStore.fresh({ ...defaults, ...(providerConversation ? { providerConversation } : {}) });
    providerResetRequired.current = false;
    setAgentCtx(nextContext);
    setContext(undefined);
    setReadingSourceIssue(undefined);
    setAgentTask(undefined);
    agentPreview.current = undefined;
    await refreshReadingHistory();
    if (sideNote && tab?.kind === "pdf" && tab.paper?.id === p?.id) await loadSideNoteForPaper(p || undefined, readingHistory, tab.id);
    });
  }
  function selectProjectContext(projectId: string) {
    if (projectKnowledgeSaving.current) { setError("项目资料正在保存，请等待本次操作完成后切换项目。"); return; }
    setTaskWorkingDirectory("");
    setCurrentProject(projectId);
    currentProjectRef.current = projectId;
    setResearchQuestion(projects.find(project => project.id === projectId)?.question || "");
    changeAgentContext({ ...agentLatest.current.value, scope: { mode: "auto" }, picks: {}, excluded: [] });
    setAgentTask(undefined);
    agentPreview.current = undefined;
    setContext(undefined);
    setAgentVisible(Boolean(projectId));
  }
  async function ensureProjectSession(project: Row, allocate = true) {
    const workspaceId = getWorkspaceIdentity();
    const ensureProject = () => { if (workspaceId !== getWorkspaceIdentity() || currentProjectRef.current !== project.id) throw Error("当前项目已切换，尚未发送问题。请在目标项目中重新打开讨论。"); };
    const current = (await call("projects.get", { id: project.id })).project;
    ensureProject();
    const owner = agentDraftOwner(workspaceId || "", { projectId: current.id });
    if (!readingSessionMatchesOwner(readingStore.session, owner, projects)) {
      const outgoing = draftOwnerInput.current;
      if (outgoing && readingSessionMatchesOwner(readingStore.session, outgoing.owner, projects)) readingStore.draft(outgoing.text, outgoing.defaults);
      const history = entries(await call("reading.list"));
      await activateDraftOwner(readingStore, owner, { history, projects, preferredId: draftOwnerSessions.current.get(agentDraftOwnerKey(owner)),
        current: () => workspaceId === getWorkspaceIdentity() && currentProjectRef.current === current.id });
      ensureProject();
    }
    if (!readingStore.sessionId && !allocate) return current;
    if (!readingStore.sessionId) {
      await readingStore.ensure({ title: `${current.name} · 讨论`, draft: promptDraft.current,
        scope: { ...agentLatest.current.value, scope: { mode: "fixed", scope: { kind: "project", projectId: current.id, mode: "auto" }, label: `项目“${current.name}”` } },
        readerState: { active: "", page: 1, layout } });
      ensureProject();
    }
    if (!projectLinks(current as any, "sessionIds").includes(readingStore.sessionId)) {
      const sessionId = readingStore.sessionId;
      if (!sessionId) throw Error("项目讨论尚未建立，请重试。");
      const saved = await call("projects.save", { id: current.id, expectedUpdatedAt: current.updatedAt, sessionIds: associateProjectRecords(current.sessionIds, [sessionId]), ...(readingStore.session?.noteId ? { noteIds: associateProjectRecords(current.noteIds, [readingStore.session.noteId]) } : {}) });
      ensureProject();
      const nextProjects = entries(await call("projects.list"));
      ensureProject();
      setProjects(nextProjects);
      setCurrentProject(saved.id);
    }
    return current;
  }
  async function openProjectAgent(project: Row, seedQuestion = true) {
    const current = await ensureProjectSession(project, false);
    changeAgentContext({ ...agentLatest.current.value, scope: { mode: "fixed", scope: { kind: "project", projectId: current.id, mode: "auto" }, label: `项目“${current.name}”` } });
    setAgentTask(undefined);
    agentPreview.current = undefined;
    setContext(undefined);
    setAgentVisible(true);
    if (seedQuestion && !readingStore.session?.draft?.trim()) { setPrompt(current.question || `围绕“${current.name}”分析项目资料，并引用可核验来源。`); setQuestionFocusRequest(value => value + 1); }
    return current;
  }
  async function restoreSessionSource(detail: Row) {
    const reader = detail.session?.readerState || {};
    const attachment = reader.attachment || (reader.selection?.paperId && reader.selection?.attachmentKey ? { paperId: reader.selection.paperId, attachmentKey: reader.selection.attachmentKey, sourceSnapshot: reader.selection.sourceSnapshot } : undefined);
    if (!attachment?.paperId || !attachment.attachmentKey) { setReadingSourceIssue(undefined); return; }
    const snapshot = attachment.sourceSnapshot || snapshotForAttachment({ sourceSnapshots: detail.session?.sources }, attachment);
    const savedMode = detail.session?.scope?.scope?.mode;
    if (["auto", "current-attachment", "current-paper"].includes(savedMode)) setAgentCtx(current => ({ ...current, scope: { mode: "fixed", scope: { kind: "attachment", paperId: attachment.paperId, attachmentKey: attachment.attachmentKey }, label: "恢复的阅读附件" } }));
    try {
      if (!snapshot) throw Error("这段阅读状态缺少内容版本，请明确重新选择附件后继续。");
      const [verified] = await verifySourceSnapshots(call, { sourceSnapshots: [snapshot] });
      if (reader.active?.startsWith("pdf-")) await openAttachment(attachment, { page: reader.page || 1, quote: reader.selection?.quote || "" }, false, verified);
      setReadingSourceIssue(undefined);
    } catch (error) {
      setReadingSourceIssue({ ...attachment, page: reader.page, message: "历史会话已恢复，原文需要重新核对。" + errorText(error) });
    }
  }
  async function recheckReadingSource() {
    if (!readingSourceIssue) return;
    const result = await call("sources.check", { paperId: readingSourceIssue.paperId, attachmentKey: readingSourceIssue.attachmentKey, forceHash: true });
    if (!result.usable) throw Error(result.message || "此附件仍不可访问，请在文献详情中选择来源。");
    if (!(await openAttachment(readingSourceIssue as AttachmentRef, { page: readingSourceIssue.page || 1 }, true, result.snapshot))) return;
    setContext(undefined);
    setReadingSourceIssue(undefined);
    flash("附件版本已重新核验，后续问题使用当前原文；历史证据保留原版本。");
  }
  async function openSessionNote() {
    const sessionId = readingStore.sessionId;
    const workspaceId = getWorkspaceIdentity();
    const saved = await readingStore.note();
    if (sessionId !== readingStore.sessionId || workspaceId !== getWorkspaceIdentity())
      throw Error("会话已切换，请在当前会话中重新打开笔记。");
    if (!saved?.id) { flash("首个问题保存后会生成会话笔记。"); return; }
    await link("rwb://note/" + encodeURIComponent(saved.id));
  }
  async function returnToResumePage() {
    const clue = resumeClue;
    if (!clue?.page || !clue.attachment?.paperId || !clue.attachment.attachmentKey || clue.sessionId !== readingStore.sessionId) return;
    await openAttachment(clue.attachment as AttachmentRef, { page: clue.page }, false, clue.attachment.sourceSnapshot);
  }
  function closeAnswerSave() {
    if (answerSaveBusyRef.current) return;
    answerSaveTargetRef.current = undefined;
    setAnswerSaveTarget(undefined);
  }
  function showLatestAnswer() {
    const viewport = messagesViewport.current;
    const latest = Array.from(viewport?.querySelectorAll<HTMLElement>(".message.assistant") || []).at(-1);
    if (!viewport || !latest) return false;
    stayAtLatest.current = false;
    viewport.scrollTo({ top: Math.max(0, viewport.scrollTop + latest.getBoundingClientRect().top - viewport.getBoundingClientRect().top - 5), behavior: "instant" });
    setShowLatest(false);
    return true;
  }
  async function refreshAnswerExports(target: AnswerSaveTarget) {
    const request = ++answerExportRequest.current;
    try {
      const result = await target.call("reading.zotero.status", { sessionId: target.sessionId });
      if (request === answerExportRequest.current && getWorkspaceIdentity() === target.workspaceId && readingStore.sessionId === target.sessionId) setAnswerExports(result.items || []);
    } catch (error) {
      if (request === answerExportRequest.current && getWorkspaceIdentity() === target.workspaceId && readingStore.sessionId === target.sessionId) setError("Zotero 保存记录刷新 · " + errorText(error));
    }
  }
  async function openAnswerSave(message: Row) {
    if (!ready || agentBusy || agentState.turnId || answerSaveBusyRef.current || noteAppendBusyRef.current || workspaceChanging.current)
      throw Error("请等待当前操作完成后保存这条回答。");
    const sessionId = readingStore.sessionId;
    const workspaceId = getWorkspaceIdentity();
    const attemptId = message.currentAttemptId || message.attemptId;
    if (!sessionId || !workspaceId || !message.id || !attemptId || message.role !== "assistant" || !message.text?.trim())
      throw Error("这条回答尚未形成完整的本地保存记录。");
    await withAgentControl(async () => {
      await readingStore.flush();
      if (sessionId !== readingStore.sessionId || workspaceId !== getWorkspaceIdentity()) throw Error("会话已切换，请重新选择要保存的回答。");
      const scopedCall: typeof call = (op, args = {}) => {
        if (workspaceId !== getWorkspaceIdentity() || sessionId !== readingStore.sessionId) return Promise.reject(Error("预览所属会话已切换，请重新打开保存入口。"));
        return invoke("execute", { op, args, workspaceId });
      };
      const scopedHost: WorkbenchHost = { ...host, openLink: href => {
        if (workspaceId !== getWorkspaceIdentity() || sessionId !== readingStore.sessionId || answerSaveBusyRef.current) return;
        closeAnswerSave();
        host.openLink(href);
      } };
      const target = { sessionId, workspaceId, messageId: message.id as string, attemptId: attemptId as string, call: scopedCall, host: scopedHost };
      answerSaveTargetRef.current = target;
      setAnswerSaveTarget(target);
    });
  }
  async function openNoteSync() {
    await withAgentControl(async () => {
      if (!(await flushVisibleNote())) throw Error("请先保存笔记草稿，再查看 Zotero 协同。");
      await readingStore.flush();
      const sessionId = readingStore.sessionId;
      const workspaceId = getWorkspaceIdentity();
      if (!sessionId || !workspaceId) throw Error("会话尚未保存到当前工作区。");
      const detail = await call("reading.get", { sessionId });
      if (sessionId !== readingStore.sessionId || workspaceId !== getWorkspaceIdentity())
        throw Error("会话已切换，请重新查看当前会话的协同计划。");
      if (!detail.session?.noteId) throw Error("首个问题保存后可以建立会话笔记的协同计划。");
      const scopedCall: typeof call = (op, args = {}) => invoke("execute", { op, args, workspaceId });
      setNoteSyncTarget({ sessionId, workspaceId, call: scopedCall });
    });
  }
  async function closeNoteSync() {
    const target = noteSyncTargetRef.current;
    if (!target) return;
    const registered = noteSyncFlush.current;
    if (registered?.sessionId === target.sessionId && registered.workspaceId === target.workspaceId && !(await registered.flush()))
      return;
    if (noteSyncTargetRef.current !== target) return;
    noteSyncFlush.current = undefined;
    noteSyncTargetRef.current = undefined;
    setNoteSyncTarget(undefined);
  }
  async function refreshSyncNote(target: NoteSyncTarget) {
    const result = await target.call("reading.get", { sessionId: target.sessionId });
    if (getWorkspaceIdentity() !== target.workspaceId || noteSyncTargetRef.current !== target) return;
    readingStore.noteSaved(target.sessionId, result);
    if (result.note && noteState.current.id === result.note.id && !noteDirty) {
      noteState.current = result.note;
      setNote(result.note);
    }
    await refreshReadingHistory();
  }
  function sessionNoteEditor(sessionId: string) {
    const noteId = note.id;
    const workspaceId = getWorkspaceIdentity() || workspaceNamespace;
    return <ManagedSessionNote
      key={`${workspaceNamespace}:${sessionId}`}
      sessionId={sessionId}
      workspaceId={workspaceInfo?.id || workspaceNamespace}
      call={call}
      onLink={href => void link(href)}
      onError={setError}
      onOpenResearchNote={() => void openNote(tab?.paper || selected)}
      onDelete={() => void run("核对工作站笔记", () => requestLocalDeletion("note", noteId))}
      deleteDisabled={localDeletionBusy || savingNote.current || Boolean(agentBusy && readingSave.session?.noteId === noteId)}
      onRegisterHumanAppend={append => {
        const key = `${workspaceId}:${sessionId}`;
        humanAppendEditors.current.set(key, append);
        return () => { if (humanAppendEditors.current.get(key) === append) humanAppendEditors.current.delete(key); };
      }}
      onDirty={dirty => { if (noteState.current.id === noteId) { if (dirty) noteEditVersion.current++; noteDirtyRef.current = dirty; setNoteDirty(dirty); } }}
      onSaved={(result, stillDirty) => {
        if (result.note && noteState.current.id === noteId) {
          noteState.current = result.note;
          setNote(result.note);
          noteDirtyRef.current = stillDirty;
          setNoteDirty(stillDirty);
        }
        readingStore.noteSaved(sessionId, result);
        void refreshReadingHistory().catch(error => setError("笔记已保存，历史列表刷新失败 · " + errorText(error)));
        void refreshLocalNotes(result.note?.id).catch(error => setError("笔记已保存，列表刷新未完成 · " + errorText(error)));
        if (result.note?.id) void broadcastNoteSaved(result.note.id, result.note.paperId).catch(error => setError("笔记已保存，其他窗口尚未收到更新 · " + errorText(error)));
      }}
      registerFlush={flush => {
        if (flush) managedEditorFlush.current = { sessionId, noteId, flush };
        else if (managedEditorFlush.current?.sessionId === sessionId && managedEditorFlush.current.noteId === noteId) managedEditorFlush.current = undefined;
      }}
    />;
  }
  function researchNoteEditor(draftKey: string, legacyDraftKey?: string, compact = false) {
    const related = readingHistory.find(session => readingSessionPaperId(session) === note.paperId && session.noteId);
    return <div className="research-note-pane">
      <header hidden={compact} className="research-note-heading">
        <strong title={note.title}>{note.title || "研究笔记"}</strong>
        <p>论文选文与译文；会话想法和 AI 记录见会话笔记。</p>
        {related && <button onClick={() => void link("rwb://note/" + encodeURIComponent(related.noteId))}>查看关联会话笔记</button>}
      </header>
      <div hidden={compact && vaultNoteView !== "content"}><NoteEditor key={`${workspaceNamespace}:${note.id}:${note.paperId || "general"}`} id={note.id}
        draftKey={draftKey} legacyDraftKey={legacyDraftKey} content={note.content}
        onSave={() => void saveNote()} saveState={noteDirty ? "pending" : "saved"}
        onDelete={() => void run("核对工作站笔记", () => requestLocalDeletion("note", note.id))}
        deleteDisabled={localDeletionBusy || savingNote.current || Boolean(agentBusy && readingSave.session?.noteId === note.id)}
        onChange={content => { noteEditVersion.current++; noteDirtyRef.current = true; setNote(previous => ({ ...previous, content })); setNoteDirty(true); }} onLink={link} /></div>
      {note.id && <details open={compact && vaultNoteView === "review" ? true : undefined} hidden={compact && vaultNoteView !== "review"}><summary>笔记 AI 分析与修改建议</summary><ModelTaskPanel key={`${workspaceNamespace}:${note.id}`} host={host} origin={{ module: "notes", ...(currentProject ? { projectId: currentProject } : {}) }} object={note} kind="note" disabled={noteDirty || savingNote.current} onSaved={async saved => {
        const workspaceId = getWorkspaceIdentity();
        const editVersion = noteEditVersion.current;
        const currentView = () => workspaceId === getWorkspaceIdentity() && !workspaceChanging.current && noteState.current.id === note.id && editVersion === noteEditVersion.current && !noteDirtyRef.current;
        const current = entries(await call("notes.list", { id: note.id })).find(item => item.id === note.id) || saved;
        if (!currentView() || current.id !== note.id) return;
        setNote(current); noteState.current = current;
        await refreshLocalNotes(note.id);
        if (currentView()) await broadcastNoteSaved(note.id, note.paperId);
      }} /></details>}
    </div>;
  }
  async function compare(explicitIds?: string[]) {
    await run("读取比较资料", async () => {
      const ids =
        explicitIds ||
        (checked.length ? checked : selected ? [selected.id] : []);
      if (!ids.length) throw Error("请先勾选论文。");
      const { value } = agentLatest.current;
      // Every aspect is searched in every paper; a paper with several PDFs asks which one.
      const task = await prepareComparison(call, {
        papers: taskSources(ids),
        excluded: value.excluded,
        attachmentChoices: attachmentChoices(),
        budget: { maxCharacters: contextBudget(value).maxCharacters },
        pickAttachment: host.pickAttachment,
      });
      stageTask(task, "比较资料已准备，请在 Agent 面板检查来源后发送。");
    });
  }
  async function exportBytes(name: string, data: Uint8Array, beforeWrite?: () => Promise<void>) {
    const owner = getWorkspaceIdentity() || "";
    const outputs = await callInWorkspace(owner, "directories.outputs.get");
    const directory = outputs.paths?.general;
    const path = await save({
      defaultPath: typeof directory === "string" && directory
        ? directory.replace(/[\\/]$/, "") + "/" + name
        : name,
    });
    if (path) {
      if (owner !== getWorkspaceIdentity()) throw Error("导出预览所属工作区已切换，本次文件未保存。");
      await beforeWrite?.();
      if (owner !== getWorkspaceIdentity()) throw Error("导出预览所属工作区已切换，本次文件未保存。");
      await invoke("export_file", {
        path,
        content: Array.from(data),
        workspaceId: owner,
      });
      flash("已导出：" + path);
    }
  }
  async function journalClub() {
    await run("准备汇报提纲资料", async () => {
      if (!selected) throw Error("请选择论文。");
      const open = agentLatest.current.options.activeAttachment;
      const task = await prepareJournalClub(call, {
        paperId: selected.id,
        attachmentKey:
          (open && open.paperId === selected.id
            ? open.attachmentKey
            : undefined) ||
          agentLatest.current.value.picks[selected.id],
        title: paperTitle(selected),
        maxCharacters: documentBudgets[agentLatest.current.value.budget],
        pickAttachment: host.pickAttachment,
      });
      stageTask(
        task,
        "已按章节读取原文；在 Agent 面板发送后取得提纲，再导出可编辑 PPTX。",
      );
    });
  }
  async function exportPpt() {
    await run("准备汇报预览", async () => {
      const matchingNote = !selected || note.paperId === selected.id;
      const content: string =
        (matchingNote ? note.content : "") ||
        messages
          .filter((m) => m.role === "assistant")
          .map((m) => m.text)
          .join("\n");
      if (!content.trim()) throw Error("先保存有来源的笔记或取得 Agent 提纲。");
      const ids = [
        ...new Set(
          [...content.matchAll(/rwb:\/\/paper\/([^/]+)\/page/g)].map((m) =>
            decodeURIComponent(m[1]),
          ),
        ),
      ];
      const title =
        ids.length > 1
          ? "多文献研究汇报"
          : matchingNote && selected
            ? paperTitle(selected)
            : note.title || "研究汇报";
      setExportPreview({
        content,
        title,
        doi: ids.length <= 1 && matchingNote ? selected?.doi || "" : "",
      });
    });
  }
  /** Opens the research graph starting from a paper: by id when the workbench holds it. */
  function seedGraph(paper: Row | undefined) {
    if (paper) {
      const held =
        typeof paper.id === "string" &&
        (papers.some((row) => row.id === paper.id) ||
          tabs.some((t) => t.paper?.id === paper.id));
      const doi = paper.doi || undefined;
      const openalexId = paper.openalexId || undefined;
      if (held || doi || openalexId)
        setGraphSeed({
          paperId: held || (!doi && !openalexId) ? paper.id : undefined,
          doi,
          openalexId,
          token: Date.now(),
        });
    }
    void selectSection("graph");
  }
  async function runSkill(s: Row, input: SkillInput) {
    if (workspaceChanging.current || skillRunId.current || skillRouteChecking.current) return;
    if (s.route?.type === "agent") {
      skillRouteChecking.current = true;
      try { await freshAgentRouteSettings(); }
      finally { skillRouteChecking.current = false; }
    }
    const workspaceId = getWorkspaceIdentity();
    if (isDeepResearchAdaptation(s)) {
      try {
        if (!workspaceId) throw Error("请先打开工作区。");
        const task = await prepareDeepResearchTask((op, args) => callInWorkspace(workspaceId, op, args), {
          workspaceId, skillId: s.id, question: input.question.trim() || "开展 Deep Research",
          paperIds: checked.length ? checked : researchPaper ? [researchPaper.id] : [], projectId: currentProject || undefined,
          cwd: input.cwd || readingWorkingDirectory(), allowNetwork: true, expectedRevision: s.revision, expectedTreeHash: s.treeHash,
        });
        if (workspaceId !== getWorkspaceIdentity()) throw Error("工作区已切换，请重新准备研究任务。");
        await host.openAgentTask(task);
      } catch (failure) { setError("Deep Research · " + errorText(failure)); }
      return;
    }
    const logId = crypto.randomUUID();
    const requiresPapers = (s.parameters || []).some((parameter: string) => ["paperId", "paperIds"].includes(parameter));
    const ids = !requiresPapers ? [] : (s.parameters || []).includes("paperIds") ? checked.length ? checked : selected ? [paperId(selected)] : [] : selected ? [paperId(selected)] : checked.slice(0, 1);
    const log: Row = { id: logId, skillId: s.id, time: new Date().toISOString(), status: "Running", input: { ...input, paperIds: ids }, steps: ["已提交工作流输入"] };
    skillRunId.current = logId;
    setRunningSkillId(s.id);
    const update = (changes: Row) => {
      if (workspaceId !== getWorkspaceIdentity()) return;
      const next = skillLogsRef.current.map(entry => entry.id === logId ? { ...entry, ...changes } : entry);
      skillLogsRef.current = next; setSkillLogs(next);
    };
    skillLogsRef.current = [log, ...skillLogsRef.current].slice(0, 30);
    setSkillLogs(skillLogsRef.current);
    try {
      if (settings.skillDisabled?.[s.id]) throw Error("此 Skill 已停用。");
      if (!["core", "agent"].includes(s.route?.type)) throw Error("此 Skill 执行接口尚未实现。");
      if ((s.parameters || []).some((key: string) => ["paperId", "paperIds"].includes(key)) && !ids.length) throw Error("请先打开或勾选论文。");
      if ((s.parameters || []).some((key: string) => ["query", "question"].includes(key)) && !input.question.trim()) throw Error("请填写研究问题或检索词。");
      await call("settings.set", { key: "skillLogs", value: skillLogsRef.current });
      let result: Row;
      if (s.route.type === "core") {
        update({ steps: [...log.steps, "正在执行 " + s.route.operation] });
        result = await call(s.route.operation, { name: input.name, query: input.question, question: input.question, paperId: ids[0], paperIds: ids, fields: input.fields.split(/[,，]/).map(value => value.trim()).filter(Boolean), schedule: "weekly", frequency: "weekly", limit: Math.max(1, Math.min(30, input.limit)) });
      } else {
        const instructions = await call("skills.read", { id: s.id });
        if (instructions.skill?.id !== s.id ||
            (s.revision !== undefined && instructions.skill.revision !== s.revision) ||
            (s.treeHash !== undefined && instructions.skill.treeHash !== s.treeHash))
          throw Error("Skill 已变化，请重新读取当前文件包后执行。");
        const skillExecution = { id: s.id, revision: instructions.skill.revision, treeHash: instructions.skill.treeHash };
        update({ steps: [...log.steps, "正在读取 Skill 与任务资料"] });
        const { value } = agentLatest.current;
        const task = await prepareSkillEvidence(call, { skill: { id: s.id, name: s.name, prompt: s.prompt }, instructions: instructions.instructions, question: input.question, papers: taskSources(ids), allowWithoutPapers: !requiresPapers, selection: requiresPapers && context?.paperId ? context : undefined, excluded: value.excluded, attachmentChoices: attachmentChoices(), budget: contextBudget(value), documentCharacters: documentBudgets[value.budget], pickAttachment: host.pickAttachment });
        task.record.skill = { ...skillExecution, source: instructions.skill.origin || s.origin || "builtin" };
        if (workspaceId !== getWorkspaceIdentity()) throw Error("工作区已切换，原任务没有发起模型推理。");
        update({ steps: [...log.steps, "资料已准备，正在独立任务会话中执行"] });
        const answer = await host.models.run({ route: { kind: "agent" }, origin: { module: "skills", objectId: s.id, ...(currentProject ? { projectId: currentProject } : {}) }, purpose: `Skill · ${s.name}`, prompt: task.prompt, context: task.context, contextRecord: task.record, skillExecution, requestId: `skill-${logId}`, conversation: "fresh", cwd: input.cwd || undefined, ...(input.generation || {}) });
        result = { status: "completed", content: answer.text, modelRunId: answer.runId, contextRecord: task.record, context: task.context, generation: answer.generation, conversation: answer.conversation, persistence: answer.persistence };
      }
      if (result?.status === "failed" || result?.state === "failed") throw Error(result.error || "工作流执行失败。");
      update({ status: coreSkillStatus(result), result, steps: [...(skillLogsRef.current.find(entry => entry.id === logId)?.steps || []), result.persistence?.status === "pending" ? "回答已完成，任务档案保存待重试" : "执行完成，结果已保存在当前工作区"] });
      if (workspaceId === getWorkspaceIdentity()) flash("Skill " + coreSkillStatus(result) + "：" + s.name);
    } catch (error) {
      update({ status: (error as { category?: string }).category === "cancelled" ? "Cancelled" : "Failed", error: errorText(error) });
      if (workspaceId === getWorkspaceIdentity()) setError(s.name + " · " + errorText(error));
    } finally {
      if (workspaceId === getWorkspaceIdentity()) await call("settings.set", { key: "skillLogs", value: skillLogsRef.current }).catch(error => setError("运行记录保存失败 · " + errorText(error)));
      if (skillRunId.current === logId) { skillRunId.current = undefined; setRunningSkillId(""); }
    }
  }
  function rejectActiveSkill(error: Error, operationId: string) {
    if (activeSkill.current?.operationId === operationId) {
      activeSkill.current.reject(error);
      activeSkill.current = undefined;
    }
  }
  function resize(side: string, e: React.MouseEvent) {
    e.preventDefault();
    const start = e.clientX,
      width = side === "left" ? leftWidth : agentWidth;
    const move = (m: MouseEvent) =>
      side === "left"
        ? setLeftWidth(Math.max(170, Math.min(360, width + m.clientX - start)))
        : setAgentWidth(
            Math.max(260, Math.min(layout === "agent" ? 720 : 620, width + start - m.clientX)),
          );
    const end = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", end);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", end);
  }
  async function selectSection(kind: string) {
    if (projectKnowledgeSaving.current && kind !== section) { setError("项目资料正在保存，请等待本次操作完成后离开当前页面。"); return false; }
    const owner = getWorkspaceIdentity();
    if (kind === "agent") { setAgentVisible(true); kind = "library"; }
    if (kind === "qa") { setAgentVisible(true); setAnswerHistoryRequest(value => value + 1); kind = "library"; }
    // Professional analyses retain their own structured result views.
    if (kind === "research")
      kind = researchOpened[researchOpened.length - 1] || "review";
    if (section === "workspace" && !(await flushVisibleNote())) return false;
    if (owner !== getWorkspaceIdentity() || workspaceChanging.current) return false;
    if (kind === "diagnostics") setSettingsCategory("diagnostics");
    if (kind === "projects" && activity !== "projects") { changeAgentContext({ ...agentLatest.current.value, scope: { mode: "auto" } }); setAgentVisible(false); setAgentTask(undefined); agentPreview.current = undefined; }
    noteTabOpenRequest.current++;
    setActivity(
      ["evidence", "review"].includes(kind)
        ? "graph"
        : kind === "vault"
          ? "projects"
          : kind,
    );
    setSection(kind);
    if (kind === "vault")
      await run("读取 Vault", async () =>
        setVaultNotes(entries(await call("notes.list"))),
      );
    if (kind === "library" && !localMode && activity === "library") void loadLibrary();
    if (kind === "diagnostics")
      await run("诊断", async () => {
        setDiagnostics(await call("doctor"));
      });
    return true;
  }
  async function selectScope() {
    await run("选择分类论文", async () => {
      const ids: string[] = [];
      let cursor = 0;
      do {
        const r = await call(triage ? "papers" : "library.search", {
          query,
          collectionKey: collection,
          status: triage,
          includeSubcollections,
          offset: cursor,
          limit: 100,
          sortField: libraryPreferences.sortField,
          sortDirection: libraryPreferences.sortDirection,
        });
        const rows = entries(r);
        ids.push(...rows.map((p) => paperId(p)));
        cursor += rows.length;
        if (rows.length < 100 || cursor >= Number(r.total)) break;
      } while (cursor < 1000);
      setChecked([...new Set(ids)]);
      flash(
        `已选择 ${new Set(ids).size} 篇${cursor >= 1000 ? "（每批最多 1000 篇）" : ""}`,
      );
    });
  }
  function currentLayoutView(): LayoutView {
    return { sidebarCollapsed, sidebarPinned, agentVisible, sideNote, leftWidth, agentWidth };
  }
  function applyLayoutView(view: LayoutView) {
    setSidebarCollapsed(view.sidebarCollapsed);
    setSidebarPinned(view.sidebarPinned);
    setAgentVisible(view.agentVisible);
    setSideNote(view.sideNote);
    setLeftWidth(view.leftWidth);
    setAgentWidth(view.agentWidth);
  }
  async function changeNoteView(action: () => void | Promise<void>) {
    if (noteViewChanging.current) return;
    noteViewChanging.current = true;
    try {
      if (!(await flushVisibleNote())) return;
      if (noteAppendBusyRef.current) {
        setError("正在保存人工补充，请等待结果后切换布局。");
        return;
      }
      await action();
    } finally {
      noteViewChanging.current = false;
    }
  }
  async function chooseLayout(value: string) {
    const mode = layoutMode(value);
    if (mode === layout) return;
    await changeNoteView(() => {
      setLayoutViews(current => ({ ...current, [layout]: currentLayoutView() }));
      applyLayoutView(layoutViews[mode] || defaultLayoutView(mode, windowWidth));
      setLayout(mode);
      if (mode === "agent" && !tabs.length) setSection("library");
    });
  }
  async function toggleSideNote() {
    await changeNoteView(async () => {
      if (sideNote) {
        setSideNote(false);
        return;
      }
      if (await loadSideNoteForPaper(tab?.paper, readingHistory, tab?.id))
        setSideNote(true);
    });
  }
  async function resetLayout() {
    await changeNoteView(() => {
      setLayout("research");
      setSidebarCollapsed(false);
      setSidebarPinned(false);
      setAgentVisible(true);
      setSideNote(false);
      setLeftWidth(290);
      setAgentWidth(340);
      setBottomPanelVisible(false);
    });
  }
  async function selectActivity(kind: string) {
    if (projectKnowledgeSaving.current && kind !== "projects") { setError("项目资料正在保存，请等待本次操作完成后离开当前页面。"); return; }
    setSidebarCollapsed(false);
    setSidebarPinned(true);
    if (kind === "summaries") {
      setSummaryTarget(null); setSummaryFocusId(""); setSummaryContinueRunId(""); setSummaryRequest(value => value + 1);
      setSummarySubview("manage");
      await selectSection("summaries"); return;
    }
    if (kind === "library") {
      if (localMode || tableLibrary) { await selectSection("library"); return; }
      noteTabOpenRequest.current++;
      setActivity("library");
      if (!tab) setSection("library");
      else if (tab.kind === "note") await switchTab(tab);
      else {
        if (tab.paper) setSelected(tab.paper);
        setSection("workspace");
      }
      return;
    }
    await selectSection(kind === "graph" ? "research" : kind);
  }
  function workspaceSnapshot() {
    return {
      tabs: tabs.map((t) => (t.id === active ? { ...t, page } : t)),
      closedTabs,
      active,
      page,
      theme,
      leftWidth,
      contextSidebarWidth: leftWidth,
      activity,
      selectedSkillId,
      selectedTaskId,
      settingsCategory,
      helpTopic,
      contextSidebarVisible: !sidebarCollapsed,
      collectionExpandedIds,
      bottomPanelVisible,
      agentWidth,
      layout,
      layoutViews: { ...layoutViews, [layout]: currentLayoutView() },
      sidebarCollapsed,
      contextSidebarPinned: sidebarPinned,
      agentVisible,
      sideNote,
      collection,
      includeSubcollections,
      triage,
      currentProject,
      checked,
      selected,
      section,
      prompt,
      // Older answers keep the opening of each passage once the conversation grows large.
      messages: limitStoredRecords(messages),
      context,
      threadId,
      readingSessionId: readingStore.sessionId,
      researchQuestion,
      draft: noteDirty ? note : null,
      deletedDraftNote,
      manualDraftNote,
      providerResetRequired: providerResetRequired.current,
    };
  }
  latestWorkspaceSnapshot.current = workspaceSnapshot;
  async function switchWorkspace(operation: string, args: Row) {
    if (
      summaryBusy(host) ||
      skillRunId.current ||
      skillManagementSaving.current ||
      projectKnowledgeSaving.current ||
      contextAnalysisSaving.current ||
      agentOperations.current.owner ||
      objectTaskPreparing.current ||
      agentControl.current ||
      agentState.turnId ||
      answerSaveBusyRef.current ||
      noteAppendBusyRef.current ||
      localDeletionBusyRef.current ||
      approvals.length
    )
      throw Error("请等待当前总结、工作流或 Agent 回答结束，再切换工作区；可以先在任务中心停止总结。");
    await withAgentControl(async () => {
      workspaceChanging.current = true;
      let switched = false;
      try {
        if (!(await flushVisibleNote()))
          throw Error("笔记尚未保存，工作区没有切换。");
        const metadataSync = sourceSync.current;
        setReady(false);
        await metadataSync?.stop();
        await readingStore.flush();
        await call("workspace.set", { value: workspaceSnapshot() });
        await call(operation, args);
        switched = true;
        window.location.reload();
      } catch (e) {
        if (!switched) setReady(true);
        throw e;
      } finally {
        if (!switched) workspaceChanging.current = false;
      }
    });
  }
  function openHelp(topic = "start") {
    setHelpTopic(topic);
    void selectSection("help");
  }
  const helpNavigation = useRef(openHelp);
  helpNavigation.current = openHelp;
  useEffect(() => {
    const open = (event: Event) => {
      const topic = (event as CustomEvent<{ topic?: string }>).detail?.topic;
      if (topic) helpNavigation.current(topic);
    };
    window.addEventListener("workbench:help", open);
    return () => window.removeEventListener("workbench:help", open);
  }, []);
  navigationAction.current = async (direction) => {
    if (navigationReplay.current || workspaceChanging.current || !ready) return;
    let destination: NavigationLocation | undefined = navigationHistory.current.target(direction);
    while (destination?.section === "workspace" && ![...tabs, ...closedTabs].some(entry => entry.id === destination!.active)) {
      navigationHistory.current.discardTarget(direction);
      destination = navigationHistory.current.target(direction);
      setNavigationRevision(value => value + 1);
    }
    if (!destination) return;
    navigationReplay.current = true;
    try {
      if (!(await flushVisibleNote())) return;
      if (destination.section === "workspace") {
        const restored = tabs.find(entry => entry.id === destination.active) || closedTabs.find(entry => entry.id === destination.active);
        if (!restored) { flash("该文献标签已关闭，无法返回此位置。"); return; }
        if (!(await switchTab(restored))) return;
        setPage(destination.page || 1);
      } else {
        if (!(await selectSection(destination.section))) return;
      }
      setActivity(legacyQaLocation(destination.section, destination.activity).activity);
      setCollection(destination.collection);
      if (destination.project !== currentProjectRef.current) {
        selectProjectContext(destination.project);
      }
      setSettingsCategory(destination.settingsCategory);
      setHelpTopic(destination.helpTopic);
      setSummaryTarget(destination.summaryTarget as SummaryTarget | null);
      setSummaryFocusId(destination.summaryFocusId);
      setSummaryContinueRunId(destination.summaryContinueRunId || "");
      setSummarySubview(destination.summaryView || (destination.summaryFocusId ? "results" : destination.summaryTarget ? "generate" : "manage"));
      navigationHistory.current.commit(direction);
      setNavigationRevision(value => value + 1);
    } catch (error) { setError("导航 · " + errorText(error)); }
    finally { requestAnimationFrame(() => { navigationReplay.current = false; }); }
  };
  shell.current = {
    notice: flash,
    error: setError,
    openPaper: (id) => openPaperById(id),
    openAttachment: (ref, target) => target?.sourceSnapshot ? void openHistoricalAttachment(undefined, [], ref, target) : void openAttachment(ref, target),
    pickAttachment: (id, purpose) => picker.pick(id, purpose),
    openNote: (id) => link("rwb://note/" + encodeURIComponent(id)),
    openNoteReader: (target) => void run("独立阅读笔记", () => openIndependentNote(target)),
    openNoteTab: (target) => void run("打开笔记标签", () => openNoteTab(target)),
    deleteNote: (id) => void run("核对工作站笔记", () => requestLocalDeletion("note", id)),
    openPaperNote: (id) =>
      void (async () => {
        const paper =
          papers.find((row) => row.id === id) ||
          tabs.find((t) => t.paper?.id === id)?.paper ||
          (await run("读取文献", () => call("paper.get", { paperId: id })));
        if (paper) await openNote(paper);
      })(),
    openLink: openExternal,
    askAgent,
    openAgentTask,
    openAgentTaskRun,
    openSummary: (target) => {
      setSummaryTarget(target);
      setSummarySubview("generate");
      setSummaryFocusId("");
      setSummaryContinueRunId("");
      setSummaryRequest((n) => n + 1);
      void selectSection("summaries");
    },
    openSummaryConversation: (runId) => void openSummaryConversation(runId),
    openEvidence: (ids) => {
      setChecked(ids);
      void selectSection("evidence");
    },
    openCitations: (id) => {
      const paper =
        papers.find((row) => row.id === id) ||
        tabs.find((t) => t.paper?.id === id)?.paper;
      if (paper) setSelected(paper);
      seedGraph(paper || { id });
    },
    openSettings: (category) => {
      setSettingsCategory(category);
      void selectSection("settings");
    },
    begin: modelBegin,
    abandon: releaseAgentOperation,
    turn: modelTurn,
    interrupt: (id) => cancelAgentOperation(id),
    control: modelControl,
    conversation: setThreadId,
    connectionMode: () => connectionMode,
  };
  /** A command from the menu bar or one of its shortcuts. */
  function runMenuCommand(command: string) {
    if (handledByShell(command))
      // Zoom and full screen belong to the window; the shell applies them.
      void invoke("desktop_command", { command }).catch((e) =>
        setError("视图 · " + errorText(e)),
      );
    else desktopActions.current(command);
  }
  desktopActions.current = (command) => {
    if (command === "file.open-pdf") void choosePdf();
    else if (
      command === "file.open-workspace" ||
      command === "file.open-recent"
    ) {
      setSettingsCategory("data");
      void selectSection("settings");
    } else if (command === "file.import-configuration") {
      setSettingsCategory("automation");
      void selectSection("settings");
    } else if (command === "file.export")
      void run("导出当前内容", () =>
        exportBytes(
          "research-note.md",
          new TextEncoder().encode(
            note.content ||
              messages
                .filter((m) => m.role === "assistant")
                .map((m) => m.text)
                .join("\n\n"),
          ),
        ),
      );
    else if (command === "file.preferences") {
      setSettingsCategory("general");
      void selectSection("settings");
    } else if (command === "file.exit")
      void run("保存并退出", async () => {
        if (
          summaryBusy(host) ||
          skillRunId.current ||
          skillManagementSaving.current ||
          projectKnowledgeSaving.current ||
          contextAnalysisSaving.current ||
          agentOperations.current.owner ||
          agentControl.current ||
          agentState.turnId ||
          answerSaveBusyRef.current ||
          localDeletionBusyRef.current ||
          approvals.length
        )
          throw Error("请停止当前工作流并处理审批后退出。");
        await withAgentControl(async () => {
          workspaceChanging.current = true;
          noteWindowsClosing.current = true;
          try {
            if (!(await flushVisibleNote())) return;
            await closeIndependentNotes();
            const metadataSync = sourceSync.current;
            setReady(false);
            await metadataSync?.stop();
            readingStore.draft(prompt, latestReadingInput.current);
            await readingStore.flush();
            await call("workspace.set", { value: workspaceSnapshot() });
            await call("desktop.exit");
          } catch (error) {
            setReady(true);
            throw error;
          } finally {
            workspaceChanging.current = false;
            noteWindowsClosing.current = false;
          }
        });
      });
    else if (["edit.cut", "edit.copy", "edit.select-all"].includes(command))
      // Acts on the selection or editor that had focus when the menu was opened.
      document.execCommand(
        { "edit.cut": "cut", "edit.copy": "copy", "edit.select-all": "selectAll" }[
          command
        ]!,
      );
    else if (command === "edit.paste")
      void navigator.clipboard
        .readText()
        .then((text) => {
          if (text && !document.execCommand("insertText", false, text))
            flash("当前位置不能粘贴。");
        })
        .catch(() => flash("无法读取剪贴板，请使用 Ctrl+V 粘贴。"));
    else if (["edit.undo", "edit.redo", "edit.find"].includes(command)) {
      const unhandled = window.dispatchEvent(
        new CustomEvent("workbench-editor-command", {
          detail: command,
          cancelable: true,
        }),
      );
      if (unhandled && command !== "edit.find")
        document.execCommand(command === "edit.undo" ? "undo" : "redo");
      if (
        command === "edit.find" &&
        unhandled &&
        tab?.kind === "pdf" &&
        section === "workspace"
      )
        window.dispatchEvent(
          new CustomEvent("workbench-reader-command", { detail: "find" }),
        );
    } else if (
      ["view.reading", "view.research", "view.agent"].includes(command)
    )
      void run("切换布局", () => chooseLayout(command.slice(5)));
    else if (command === "view.sidebar") toggleContextSidebar();
    else if (command === "view.agent-panel") setAgentVisible((v) => !v);
    else if (command === "view.bottom-panel") setBottomPanelVisible((v) => !v);
    else if (command === "view.reset-layout") {
      void run("重置布局", resetLayout);
    } else if (command.startsWith("tools."))
      void (command === "tools.summaries" ? selectActivity("summaries") : selectSection(command.slice(6)));
    else if (command.startsWith("help."))
      openHelp(
        (
          {
            "getting-started": "start",
            guide: "layout",
            shortcuts: "shortcuts",
            troubleshooting: "troubleshooting",
            about: "about",
          } as Record<string, string>
        )[command.slice(5)] || "start",
      );
  };
  const allCommands = filterCommands(commandRegistry.commands, commandQuery, commandContext, settings.agentCommandUsage, "zh", true).map(hit => ({
    id: hit.command.id, label: `${hit.command.name ? `/${hit.command.name} · ` : ""}${hit.label}`, description: hit.description,
    disabled: !hit.availability.available, reason: hit.availability.available ? undefined : hit.availability.reason,
    action: async () => {
      if (hit.command.parameters.length) { setAgentVisible(true); setPrompt(previous => `/${hit.command.name}${previous.trim() ? ` ${previous}` : ""}`); setQuestionFocusRequest(value => value + 1); return; }
      const plan = prepareCommandPlan(hit.command, commandContext);
      const invocation = createCommandInvocation(hit.command, plan, commandContext, crypto.randomUUID(), new Date().toISOString());
      const next = await prepareAppCommand(plan, invocation, prompt, hit.command);
      setPrompt(previous => previous === prompt ? next : previous);
    },
  }));
  const commandResults = [
    ...new Map(
      [
        ...allCommands,
        ...tabs.map((t) => ({
          id: t.id,
          label: t.title,
          action: () => void switchTab(t),
        })),
        ...papers.slice(0, 50).map((p) => ({
          id: "paper-" + p.id,
          label: paperTitle(p),
          action: () => void openPaper(p),
        })),
        ...projects.map((p) => ({
          id: "project-" + p.id,
          label: p.name,
          action: () => {
            setCurrentProject(p.id);
            setChecked(p.paperIds || []);
            setResearchQuestion(p.question);
            void selectSection("projects");
          },
        })),
        ...vaultNotes.map((n) => ({
          id: "note-" + n.id,
          label: n.title,
          action: () => link("rwb://note/" + n.id),
        })),
        ...commandRemote.map((c) => ({
          id: c.id,
          label: c.label,
          action: () => {
            if (c.kind === "paper") void openPaper(c.row);
            if (c.kind === "note") link("rwb://note/" + c.row.id);
            if (c.kind === "project") {
              setCurrentProject(c.row.id);
              setChecked(c.row.paperIds || []);
              void selectSection("projects");
            }
          },
        })),
      ]
        .filter((c) => c.id.startsWith("app.") || c.id.startsWith("agent.") || c.id.startsWith("research.") || c.id.startsWith("custom:") || c.id.startsWith("skill:") ||
          c.label?.toLowerCase().includes(commandQuery.toLowerCase()))
        .map((c) => [c.id, c]),
    ).values(),
  ].slice(0, 30);

  const skillManagement: SkillManagement | undefined = workspaceInfo?.id ? {
    workspaceId: workspaceInfo.id,
    call: (op, args = {}) => callInWorkspace(workspaceInfo.id, op, args),
    models: host.models, openAgentTask: host.openAgentTask, openAgentTaskRun: host.openAgentTaskRun,
    pickDirectory: async () => { const result = await open({ directory: true, multiple: false }); return typeof result === "string" ? result : undefined; },
    pickFile: async () => { const result = await open({ multiple: false, filters: [{ name: "Skill ZIP", extensions: ["zip"] }] }); return typeof result === "string" ? result : undefined; },
    projectId: currentProject || undefined,
    onSavingChange: saving => markSkillSaving("management", saving),
    fileDrafts: skillFileDrafts,
    onRegistryChanged: async selectedId => { const owner = workspaceInfo.id; const installed = await refreshCommandSkills(owner); if (owner !== getWorkspaceIdentity() || workspaceChanging.current) return; setSelectedSkillId(previous => installed.some(item => item.id === selectedId) ? selectedId! : installed.some(item => item.id === previous) ? previous : installed[0]?.id || ""); },
  } : undefined;
  function toggleSkill(skill: Row) {
    void run("切换 Skill", async () => { const next = { ...(settings.skillDisabled || {}), [skill.id]: !settings.skillDisabled?.[skill.id] };
      await call("settings.set", { key: "skillDisabled", value: next }); setSettings(previous => ({ ...previous, skillDisabled: next })); });
  }
  function selectInstalledSkill(id: string) { setSkillModuleView("installed"); setSelectedSkillId(id); }
  function requestSkillAction(skill: Row, kind: "edit" | "update" | "remove") { selectInstalledSkill(skill.id); setSkillObjectAction({ skillId: skill.id, kind, serial: Date.now() }); }
  function importSkill(kind: SkillImportKind) { setSkillImport({ kind }); }
  async function completeSkillImport(saved: Row) {
    const importRequest = skillImport, owner = skillManagement?.workspaceId;
    const skillId = saved.skill?.id;
    if (!owner || !skillId || owner !== getWorkspaceIdentity()) throw Error("安装完成后的工作区或 Skill 身份已变化，请重新扫描核对。");
    if (importRequest?.runId && importRequest.candidateId) {
      const loaded = await callInWorkspace(owner, "model.runs.get", { workspaceId: owner, id: importRequest.runId }), run = loaded.run || loaded;
      if (owner !== getWorkspaceIdentity()) return;
      const artifact = (run.result?.artifacts || []).find((item: Row) => item.kind === "skill-discovery" && item.data?.candidates?.some((candidate: Row) => candidate.id === importRequest.candidateId));
      if (!artifact?.fingerprint) throw Error("文件包已安装；原发现成果指纹尚未取得，审核记录未保存。");
      const previous = (run.artifactReviews || []).filter((item: Row) => item.artifactFingerprint === artifact.fingerprint && item.candidateId === importRequest.candidateId).at(-1);
      if (previous?.decision === "imported" && previous.receipt?.id === skillId) { setSkillImport(undefined); selectInstalledSkill(skillId); return; }
      const reviewed = await callInWorkspace(owner, "model.runs.artifact.review", { workspaceId: owner, id: run.id, expectedRevision: run.revision, artifactFingerprint: artifact.fingerprint, candidateId: importRequest.candidateId, decision: "import-reviewed", confirmed: true });
      if (owner !== getWorkspaceIdentity()) return;
      const read = await callInWorkspace(owner, "skills.read", { id: skillId }), installed = read.skill;
      if (owner !== getWorkspaceIdentity()) return;
      if (installed?.id !== skillId) throw Error("文件包已安装；真实安装对象未读取完整，审核记录尚未完成。");
      const completed = await callInWorkspace(owner, "model.runs.artifact.review", { workspaceId: owner, id: run.id, expectedRevision: reviewed.run.revision, artifactFingerprint: artifact.fingerprint, candidateId: importRequest.candidateId, decision: "imported", confirmed: true, target: { kind: "skill", id: installed.id, expectedRevision: installed.revision, expectedTreeHash: installed.treeHash } });
      if (completed.review?.decision !== "imported" || completed.review?.receipt?.id !== skillId) throw Error("安装已完成；成果审核回执尚未确认，请重新核对。");
      window.dispatchEvent(new CustomEvent("rwb-skill-discovery-reviewed", { detail: { workspaceId: owner, runId: run.id } }));
    }
    if (owner === getWorkspaceIdentity()) { setSkillImport(undefined); selectInstalledSkill(skillId); }
  }
  async function selectVaultNote(id: string) {
    if (selectingVaultNote.current) return;
    const owner = getWorkspaceIdentity(); selectingVaultNote.current = true;
    try {
      if (!(await flushVisibleNote())) return;
      const found = entries(await call("notes.list", { id })).find(item => item.id === id);
      if (owner !== getWorkspaceIdentity() || workspaceChanging.current) return;
      if (!found) throw Error("此笔记不存在，请刷新笔记列表。");
      setNote(found); noteState.current = found; noteDirtyRef.current = false; setNoteDirty(false);
      setVaultSelectedNoteId(id); setVaultNoteView("content"); setBacklinks(undefined); setSection("vault");
    } finally { selectingVaultNote.current = false; }
  }
  const skillImportActions = (["directory", "zip", "github", "codex"] as SkillImportKind[]).map(kind => ({ id: kind, label: ({ directory: "从本地目录导入", zip: "从 ZIP 文件导入", github: "从 GitHub 导入", codex: "从 Codex 导入" })[kind], icon: (kind === "github" ? "link" : kind === "zip" ? "file" : "folder") as "link" | "file" | "folder", run: () => importSkill(kind) }));
  const agentConnectionPanel = (
<div className="agent-diagnostics-connection">
            {routeConfirmation.status !== "confirmed" && <section aria-label="Agent 路由确认">
              <p>{routeConfirmation.message}</p>
              <button disabled={agentBusy || Boolean(agentState.turnId)} onClick={() => void run("确认 Agent 路由", confirmAgentRoute)}>确认保存并连接</button>
            </section>}
            <AgentConnectionStatus status={connectionStatus} onAction={connectionAction} />
            {(adapter !== "acp") && <>
              <section className="agent-session-settings" aria-label="会话设置">
                <ToggleRow label="保留会话" title="用于新会话；任务、问答和笔记仍保存在工作站。" checked={sessionRetention === "retained"}
                  disabled={agentBusy || Boolean(agentState.turnId) || Boolean(taskActivity.active)}
                  onChange={event => void run("保存会话保留方式", () => setSessionRetention(event.target.checked ? "retained" : "temporary"))} />
              </section>
            </>}
            {agentState.adapter === "acp" && <p className="agent-session-retention-help">当前后端自行管理会话保留。Codex 的保留选择会在切回 Codex 后使用。</p>}
           <details className="agent-connection-advanced"><summary>高级连接设置</summary>
           {executionAgent === "codex" && <select
            aria-label="Codex 连接方式"
            disabled={agentBusy || Boolean(agentState.turnId)}
            value={connectionMode}
            onChange={(event) => void run("设置连接方式", () => setAgentConnectionMode(event.target.value))}
          >
            <option value="subscription">官方 ChatGPT 订阅</option>
            <option value="existing-cli">
              沿用当前 CLI（使用当前提供方）
            </option>
          </select>}
          {executionAgent === "claude-code" && <p className="agent-session-retention-help">沿用 Claude Code 当前登录与提供方配置。</p>}
          {connectionMode === "existing-cli" && (executionAgent === "codex" || !(agentState.accountType === "oauth" && ["cli-default", "first-party"].includes(agentState.providerClass) && (agentState.credentialProviderClass || agentState.providerClass) === "first-party")) && (
            <label>
              <input
                type="checkbox"
                disabled={agentBusy || Boolean(agentState.turnId)}
                checked={providerCostsAccepted}
                onChange={(e) => {
                  void run("保存提供方费用确认", () => acceptAgentProviderCosts(e.target.checked));
                }}
              />
              我接受当前 CLI 提供方的计费规则
            </label>
          )}
          <div className="toolbar">
            {executionAgent === "codex" && <select
              aria-label="Agent 协议"
              disabled={agentBusy || Boolean(agentState.turnId)}
              value={adapter}
              onChange={(e) => void run("设置 Agent 协议", () => setAgentAdapter(e.target.value))}
            >
              <option value="app-server">Codex App Server</option>
              <option value="acp">ACP</option>
            </select>}
            {!connectionStatus.actions.includes("connect") && <button
              disabled={agentBusy || Boolean(agentState.turnId)}
              onClick={() => void connectAgent()}
            >
              重新连接
            </button>}
            <button
              disabled={!agentState.connected || agentControl.current}
              onClick={() => void run("断开 Agent", disconnectAgent)}
            >
              断开
            </button>
          </div>
          </details>
          <details>
            <summary>连接说明</summary>
            <ConnectionDetails state={agentState.connected ? agentState : { ...agentState, agentKind: executionAgent, adapter }} />
            {connectionMode === "subscription" &&
              !agentState.inferenceReady &&
              !agentState.runtimeHomeMismatch && (
                <p>
                  官方登录未确认时，请在自己的终端执行 codex
                  login；应用不会读取认证文件。
                </p>
              )}
            {connectionMode === "subscription" && (
              <div className="toolbar">
                <button
                  disabled={agentBusy || Boolean(agentState.turnId)}
                  onClick={() => void run("官方 ChatGPT 登录", startAgentLogin)}
                >
                  使用 ChatGPT 登录
                </button>
                <button
                  onClick={() =>
                    void run("刷新登录状态", async () => {
                      await call("agent.auth.refresh");
                      setAgentState(await call("agent.state"));
                    })
                  }
                >
                  刷新状态
                </button>
                {loginFlow && (
                  <button
                    onClick={() =>
                      void run("取消登录", async () => {
                        await call("agent.login.cancel", {
                          loginId: loginFlow.loginId,
                        });
                        setLoginFlow(undefined);
                      })
                    }
                  >
                    取消登录
                  </button>
                )}
              </div>
            )}
          </details>
          </div>
  );

  return (
    <div
      className={
        "workbench workbench-dual layout-" +
        layout +
        (!contextVisible ? " context-hidden" : "")
      }
      style={{
        gridTemplateColumns: `56px ${effectiveLeft}px ${contextVisible ? 4 : 0}px minmax(0,1fr) ${showAgent ? "4px " + effectiveAgent + "px" : "0px 0px"}`,
      }}
    >
      <header className="app-header" data-tauri-drag-region="deep">
        <div className="brand" aria-label="Research Workbench">
          <img className="brand-icon" src={applicationIcon} alt="Research Workbench" draggable={false} />
        </div>
        <div className="app-menu-host" data-tauri-drag-region="false"><MenuBar onCommand={runMenuCommand} /></div>
        <div className="header-right" data-tauri-drag-region="false">
        <div className="layout-switch" aria-label="工作区布局" data-tauri-drag-region="false">
          {[
            ["reading", "阅读"],
            ["research", "研究"],
            ["agent", "Agent"],
          ].map(([id, label]) => (
            <button
              key={id}
              className={layout === id ? "active" : ""}
              aria-pressed={layout === id}
              disabled={noteAppendBusy}
              onClick={() => void run("切换布局", () => chooseLayout(id))}
            >
              {label}
            </button>
          ))}
        </div>
        <div className="header-actions" data-tauri-drag-region="false">
          <button disabled={!ready} onClick={() => { setCaptureTarget(undefined); setCaptureImportOpen(true); }}>导入网页采集</button>
          <button aria-label="打开 PDF" title="打开 PDF" onClick={() => void choosePdf()}>
            <Icon name="file" size={16} />
            <span className="header-open-label">打开 PDF</span>
          </button>
          <button
            aria-label="搜索与命令"
            title="搜索与命令 · Ctrl K"
            onClick={() => {
              setCommandQuery("");
              setPalette(true);
            }}
          >
            <Icon name="search" size={16} />
            <span className="header-command-label">搜索与命令</span> <kbd>Ctrl K</kbd>
          </button>
          <IconButton
            label={showAgent ? "收起 Agent" : "显示 Agent"}
            icon="agent"
            onClick={() => setAgentVisible((v) => !v)}
          />
          <IconButton
            label={appearancePreset(theme).scheme === "dark" ? "切换到浅色外观" : "切换到柔和深色"}
            icon={appearancePreset(theme).scheme === "dark" ? "sun" : "moon"}
            onClick={() => setTheme((current) => toggleAppearance(current, lastLightAppearance.current))}
          />
        </div>
        </div>
        <WindowControls onError={setError} />
      </header>
      <ActivityBar
        active={activity}
        preferences={settings[navigationPreferencesKey]}
        onRefreshLibrary={() => localMode ? setLocalEpoch(n => n + 1) : void run("刷新文献库", refreshLibrary)}
        onTrash={() => void run("查看回收站", openLocalTrash)}
        libraryRefreshing={!ready || sourceSyncState.syncing || workspaceChanging.current}
        taskActivity={{ runningCount: taskActivity.runningCount || 0, unreadCount: taskActivity.unreadCount || 0 }}
        onSelect={(id) => void selectActivity(id)}
        onSettings={() => {
          setSettingsCategory("general");
          void selectSection("settings");
        }}
        onHelp={() => openHelp()}
        onDiagnostics={() => {
          setSettingsCategory("diagnostics");
          void selectSection("diagnostics");
        }}
      />
      {contextVisible && (
        <ContextSidebar
          title={
            activity === "library"
              ? "文献库"
              : activity === "projects"
                ? section === "vault" ? "研究笔记" : "科研项目"
                : activity === "graph"
                  ? "科研分析"
                  : activity === "tasks"
                    ? "任务中心"
                    : activity === "skills"
                      ? "Skills"
                      : activity === "settings" || activity === "diagnostics"
                        ? "设置"
                        : activity === "help"
                          ? "帮助中心"
                          : activity === "summaries"
                            ? "AI 总结"
                            : "文献发现"
          }
          onClose={() => setSidebarCollapsed(true)}
          actions={activity === "skills" ? <><IconButton label="重新扫描 Skills" icon="refresh" disabled={!skillManagement || skillManagementLocked} onClick={() => void run("刷新 Skills", () => refreshCommandSkills(workspaceInfo?.id || ""))} />
            <ActionMenu label="导入" icon="plus" primary disabled={!skillManagement || skillManagementLocked} actions={[...skillImportActions,
              { id: "create", label: "使用 Agent 创建", icon: "agent", run: () => { if (skillManagement) void run("创建 Skill", () => host.openAgentTask(createSkillAgentTask({ workspaceId: skillManagement.workspaceId, projectId: skillManagement.projectId, mode: "create" }))); } },
              { id: "trash", label: "Skill 回收站", icon: "trash", run: () => setSkillTrash({}) }]} /></> : undefined}
        >
          {activity === "library" ? (
            <LibrarySidebar
              collectionsOnly={tableLibrary && section === "library"}
              collections={collections}
              collectionKey={collection}
              expandedIds={collectionExpandedIds}
              onExpandedChange={setCollectionExpandedIds}
              onCollection={(key) => {
                setCollection(key);
                setTriage("");
              }}
              query={query}
              onQuery={setQuery}
              onSearch={() => void loadLibrary(0)}
              papers={papers}
              total={total}
              offset={offset}
              onPage={(cursor) => void loadLibrary(cursor)}
              selectedPaperId={selected?.id}
              checkedIds={checked}
              onTogglePaper={(id) =>
                setChecked((old) =>
                  old.includes(id)
                    ? old.filter((value) => value !== id)
                    : [...old, id],
                )
              }
              onOpenPaper={(paper) => void openPaper(paper)}
              onRefresh={() =>
                void run("刷新分类", async () =>
                  setCollections(entries(await call("library.collections"))),
                )
              }
              triage={triage}
              onTriage={setTriage}
              includeSubcollections={includeSubcollections}
              onIncludeSubcollections={setIncludeSubcollections}
              loading={busy === "读取文献"}
              refreshing={busy === "刷新分类"}
              onCompare={() => void compare()}
            />
          ) : activity === "skills" ? (
            <SkillsSidebar skills={skills} selectedId={selectedSkillId} disabled={settings.skillDisabled || {}} locked={!ready || skillManagementLocked}
              moduleView={skillModuleView} onModuleView={setSkillModuleView} onSelect={selectInstalledSkill} onToggle={toggleSkill}
              actions={skill => [
                { id: "discuss", label: "使用 Agent 分析", icon: "agent", run: () => { if (skillManagement) void run("分析 Skill", async () => host.openAgentTask(createSkillAgentTask({ workspaceId: skillManagement.workspaceId, skillId: skill.id, mode: "explain", bundle: await readSkillPackage(skillManagement, skill.id) }))); } },
                { id: "edit", label: "编辑文件", icon: "file", run: () => requestSkillAction(skill, "edit") },
                ...(skill.storage !== "builtin" || skill.userOverride ? [{ id: "directory", label: "打开所在目录", icon: "folder" as const, run: () => { if (skillManagement) { const owner = skillManagement.workspaceId; void run("打开 Skill 目录", () => openSkillDirectory(skillManagement, skill, () => owner === getWorkspaceIdentity() && !workspaceChanging.current)); } } }] : []),
                { id: "update", label: "检查更新", icon: "refresh", run: () => requestSkillAction(skill, "update") },
                { id: "remove", label: "移除登记", icon: "trash", run: () => requestSkillAction(skill, "remove") },
                { id: "private-delete", label: "回收私有文件", icon: "trash", disabled: skill.origin === "builtin" || skill.origin === "shared" || skill.storage === "external-reference", run: () => setSkillTrash({ skill }) },
              ]} />
          ) : activity === "tasks" ? (
            <ContextList
              items={taskRows.map((t) => ({
                id: t.id,
                title: t.name,
                description: t.query,
                status: t.status,
                icon: "tasks",
              }))}
              selectedId={selectedTaskId}
              onSelect={setSelectedTaskId}
              searchLabel="搜索任务"
              emptyLabel="暂无任务，在中央创建"
            />
          ) : activity === "projects" ? (
            <>
              {section === "vault" ? <>
                <SearchBox label="搜索笔记全文" placeholder="搜索笔记全文…" value={evidenceQuery} onChange={event => setEvidenceQuery(event.target.value)} onKeyDown={event => { if (event.key === "Enter") void run("搜索笔记", async () => setVaultNotes(entries(await call("notes.search", { query: evidenceQuery })))); }} onClear={() => { setEvidenceQuery(""); void run("刷新研究笔记", () => refreshLocalNotes()); }} />
                <ContextList items={vaultNotes.map(item => ({ id: item.id, title: item.title || "研究笔记", description: item.paperId ? "文献笔记" : "研究记录", icon: "notes" }))} selectedId={vaultSelectedNoteId} onSelect={id => void run("选择研究笔记", () => selectVaultNote(id))} searchLabel="筛选当前笔记" emptyLabel="暂无研究笔记" />
                <button onClick={() => void selectSection("projects")}>返回科研项目</button>
              </> : <>
              <ContextList
                items={projects.map((p) => ({
                  id: p.id,
                  title: p.name,
                  description: p.question,
                  icon: "folder",
                }))}
                selectedId={currentProject}
                searchLabel="搜索项目"
                onSelect={(id) => {
                  const p = projects.find((p) => p.id === id);
                  if (p) {
                    selectProjectContext(id);
                    setSection("projects");
                  }
                }}
                emptyLabel="暂无科研项目"
              />
              <button onClick={() => void selectSection("vault")}>
                查看全部研究笔记
              </button>
              <ContextList
                items={vaultNotes
                  .filter((n) => projectLinks(projects.find(project => project.id === currentProject) as any,"noteIds").includes(n.id))
                  .map((n) => ({
                    id: n.id,
                    title: n.title,
                    description: n.paperId,
                    icon: "notes",
                  }))}
                onSelect={(id) => link("rwb://note/" + id)}
                searchLabel="筛选项目笔记"
                emptyLabel="该项目暂无笔记"
              />
              </>}
            </>
          ) : activity === "graph" ? (
            <>
              <ContextList
                items={researchNav.map(([id, title]) => ({
                  id,
                  title,
                  icon:
                    id === "evidence"
                      ? "matrix"
                      : id === "graph"
                        ? "graph"
                        : id === "qa"
                          ? "search"
                          : "review",
                }))}
                selectedId={section}
                onSelect={(id) => void selectSection(id)}
                navigation
                searchLabel="科研分析功能"
                emptyLabel="选择科研工具"
              />
              <ContextList
                items={savedGraphs.map((g) => ({
                  id: g.id,
                  title: g.name || g.id,
                  description: "已保存的关系图视图",
                  icon: "graph",
                }))}
                onSelect={(id) =>
                  {
                    setGraphOpen({ id, token: Date.now() });
                    void selectSection("graph");
                  }
                }
                searchLabel="搜索已保存图谱"
                emptyLabel="尚无已保存图谱"
              />
            </>
          ) : activity === "settings" || activity === "diagnostics" ? (
            <SettingsNavigation
              category={settingsCategory}
              onSelect={(id) => {
                setSettingsCategory(id);
                setSection("settings");
              }}
            />
          ) : activity === "help" ? (
            <ContextList
              items={Object.entries(helpTopics).map(([id, topic]) => ({
                id,
                title: topic.title,
                icon: "info",
              }))}
              selectedId={helpTopic}
              onSelect={setHelpTopic}
              searchLabel="搜索帮助主题"
              emptyLabel="搜索帮助主题"
            />
          ) : activity === "summaries" ? (
            <ContextList items={[{ id: "summaries", title: "总结管理", icon: "notes" }, { id: "templates", title: "总结模板", icon: "settings" }]} selectedId="summaries" onSelect={id => id === "templates" ? host.openSettings("summaryTemplates") : void selectSection("summaries")} navigation searchLabel="总结功能" emptyLabel="AI 总结" />
          ) : (
            <div className="discovery-context-list"><h3>调研角色</h3><ContextList items={discoveryRoles.map(role => ({ id: role.id, title: role.name, description: role.question, icon: "research" }))}
              selectedId={discoveryRoleId} onSelect={id => { if (!discoveryRoleLocked) { setDiscoveryHistoryTarget(undefined); setDiscoveryRoleId(id); } }} searchLabel="搜索调研角色" emptyLabel="正在读取角色" />
              {discoveryRoleLocked && <p className="muted">请先完成当前规则修改或任务。</p>}<DiscoveryHistoryList workspaceId={workspaceInfo?.id || ""} call={(op, args) => callInWorkspace(workspaceInfo?.id || "", op, args)} onOpen={id => { if (discoveryRoleLocked) setError("请先完成当前配置编辑或调研，再打开历史记录。"); else setDiscoveryHistoryTarget({ id, request: ++discoveryOpenRequest.current }); }} /></div>
          )}
        </ContextSidebar>
      )}
      <div
        className="splitter context-splitter"
        style={contextVisible ? undefined : { display: "none" }}
        role="separator" aria-orientation="vertical" aria-label="资源栏宽度" tabIndex={contextVisible ? 0 : -1}
        aria-valuenow={Math.round(leftWidth)} aria-valuemin={170} aria-valuemax={360}
        onDoubleClick={() => setLeftWidth(290)}
        onKeyDown={event => { if (!["ArrowLeft", "ArrowRight"].includes(event.key)) return; event.preventDefault(); setLeftWidth(value => Math.max(170, Math.min(360, value + (event.key === "ArrowRight" ? 12 : -12)))); }}
        onMouseDown={(e) => resize("left", e)}
      />
      <main>
        <div className="workspace-location" data-navigation-revision={navigationRevision}>
          <div className="navigation-history-actions">
            <button aria-label="后退" title="后退 · 鼠标侧键" disabled={!navigationHistory.current.target(-1)} onClick={() => void navigationAction.current(-1)}>‹</button>
            <button aria-label="前进" title="前进 · 鼠标侧键" disabled={!navigationHistory.current.target(1)} onClick={() => void navigationAction.current(1)}>›</button>
          </div>
          <span title={section === "workspace" ? tab?.title : undefined}>{section === "workspace" ? `${tab?.kind === "pdf" ? "PDF 阅读" : tab?.kind === "note" ? "研究笔记" : "文献详情"} · ${tab?.title || "文献"}` : section === "settings" || section === "diagnostics" ? `设置 · ${settingsCategories.find(([id]) => id === resolveSettingsCategory(settingsCategory).category)?.[1] || "诊断"}` : section === "help" ? `帮助 · ${helpTopics[helpTopic]?.title || "帮助中心"}` : [...nav, ...researchNav, ...secondaryNav, ["summaries", "AI 总结"]].find(([id]) => id === section)?.[1] || "文献库"}</span>
        </div>
        <div className="tabbar" hidden={section !== "library" && section !== "workspace"}>
          <div className={section === "library" ? "active" : ""}>
            <button role="tab" aria-selected={section === "library"} title="文献列表" onClick={() => void selectSection("library")}>
              <Icon name="library" size={13} /><span className="tab-title">文献列表</span>
            </button>
          </div>
          {section === "library" && <div>
            <button type="button" aria-pressed={localMode} disabled={!ready || captureImportOpen}
              onClick={() => { libraryRequest.current++; setLocalMode(value => !value); }}>
              <span className="tab-title">{localMode ? "返回来源库" : "本地文献库"}</span>
            </button>
          </div>}
          {tabs.map((t) => (
            <div
              key={t.id}
              className={
                active === t.id && section === "workspace" ? "active" : ""
              }
            >
              <button
                role="tab"
                aria-selected={active === t.id && section === "workspace"}
                title={
                  (t.kind === "paper"
                    ? "文献详情："
                    : t.kind === "note"
                      ? "笔记："
                      : "PDF：") + t.title
                }
                onClick={() => void switchTab(t)}
              >
                <Icon
                  name={
                    t.kind === "paper"
                      ? "info"
                      : t.kind === "note"
                        ? "notes"
                        : "file"
                  }
                  size={13}
                />
                <span className="tab-title">{t.title}</span>
              </button>
              <button aria-label="关闭标签" onClick={() => void closeTab(t.id)}>
                ×
              </button>
            </div>
          ))}
        </div>
        <NotificationStack />
        {requestError?.scope === feedbackScope && <ActionFeedback key={requestError.id} message={"Agent · " + requestError.message}
          kind="error" origin={null} onDismiss={() => setRequestError(undefined)} />}
        {error && <ActionFeedback key={error} message={error} origin={errorOrigin} kind="error" onDismiss={() => setError("")} />}
        {notice && (
          <ActionFeedback key={noticeRevision} message={notice} origin={noticeOrigin} onDismiss={dismissNotice}>
            {savedNoteLink && <button title={savedNoteLink.title} onClick={() => {
              if (savedNoteLink.workspaceId === getWorkspaceIdentity()) void link("rwb://note/" + encodeURIComponent(savedNoteLink.noteId));
            }}>查看笔记</button>}
          </ActionFeedback>
        )}
        {localUndo && localUndo.workspaceId === getWorkspaceIdentity() && <Notice key={localUndo.trashId} onDismiss={() => setLocalUndo(undefined)}>
          《{localUndo.title || "本地记录"}》已移入回收站。
          <button disabled={localDeletionBusy} onClick={() => void run("撤销删除", () => restoreLocalRecord(localUndo))}>撤销</button>
          <button onClick={() => void run("查看回收站", openLocalTrash)}>查看回收站</button>
        </Notice>}
        {deletedDraftNote && <Notice key={`deleted-draft:${deletedDraftNote}`}>已回收笔记的未保存草稿仍保留，恢复后可继续编辑。
          <button onClick={() => void run("恢复笔记与草稿", openLocalTrash)}>打开本地回收站</button>
        </Notice>}
        {manualDraftNote && !deletedDraftNote && noteDirty && <Notice key={`manual-draft:${note.id}`}>恢复后的人工草稿保持在原编辑器中，保存后可继续使用会话笔记。</Notice>}
        <Suspense
          fallback={
            <div className="section">
              <StatusIndicator status="loading" label="正在加载工作区…" />
            </div>
          }
        >
          {section === "workspace" && tab?.kind === "paper" && tab.paper?.id && (
            <PaperDetail
              paperId={tab.paper.id}
              host={host}
              onHelp={openHelp}
              compared={checked.includes(tab.paper.id)}
              onToggleCompare={() => {
                const id = tab.paper!.id as string;
                setChecked((previous) =>
                  previous.includes(id)
                    ? previous.filter((item) => item !== id)
                    : [...previous, id],
                );
              }}
              refreshToken={detailRefresh}
              journalRecords={journalRecords}
              onStatusChange={(id, status) =>
                setPapers((previous) =>
                  previous.map((row) =>
                    row.id === id ? { ...row, status } : row,
                  ),
                )
              }
              onLoaded={(paper, detail) => {
                const title = paperTitle(paper);
                if (!title) return;
                const pdfs: Row[] = (detail.attachments || []).filter(
                  (a: Row) => a.isPdf,
                );
                // Reader tabs follow the roles the user gives the attachments.
                const titleOf = (t: Tab) => {
                  if (t.id === tab.id) return title;
                  if (t.kind !== "pdf" || t.paper?.id !== paper.id) return t.title;
                  const shown = pdfs.find(
                    (a) => a.key === t.source?.attachmentKey,
                  );
                  return shown ? pdfTabTitle(title, shown, pdfs.length) : t.title;
                };
                setTabs((previous) =>
                  previous.some((t) => titleOf(t) !== t.title)
                    ? previous.map((t) => ({ ...t, title: titleOf(t) }))
                    : previous,
                );
              }}
            />
          )}
          {section === "summaries" && (
            <SummaryWorkspace
              host={host}
              target={summaryTarget}
              requestId={summaryRequest}
              focusSummaryId={summaryFocusId || undefined}
              continueRunId={summaryContinueRunId || undefined}
                taskOpenTarget={summaryTaskOpenTarget}
              view={summarySubview}
              onLocationChange={location => {
                setSummarySubview(location.view);
                if (location.view === "results" && location.paperId) {
                  setSummaryTarget(current => current?.papers?.length === 1 && current.papers[0] === location.paperId ? current : { papers: [location.paperId!] });
                  setSummaryFocusId(location.summaryId || ""); setSummaryContinueRunId("");
                } else if (location.view === "manage") { setSummaryTarget(null); setSummaryFocusId(""); setSummaryContinueRunId(""); }
                else {
                  if (location.paperId) setSummaryTarget(current => current?.papers?.length === 1 && current.papers[0] === location.paperId ? current : { papers: [location.paperId!] });
                  setSummaryContinueRunId(location.runId || ""); setSummaryFocusId("");
                }
              }}
              checkedPaperIds={checked}
              collection={
                collection
                  ? {
                      key: collection,
                      name: collections.find((c) => c.key === collection)?.name,
                    }
                  : null
              }
            />
          )}
          {section === "workspace" && tab?.kind === "pdf" && (
            <div className="toolbar reader-workflow-actions" style={{ padding: "4px 10px" }}>
              {tab.paper?.id && !tab.source?.path && (
                <button onClick={() => void openPaperById(tab.paper!.id)}>
                  文献详情
                </button>
              )}
              <button
                aria-pressed={sideNote}
                disabled={noteAppendBusy}
                onClick={() => void run("并排笔记", toggleSideNote)}
              >
                PDF / 笔记并排
              </button>
              <button
                title="以这个附件的原文为范围向 Agent 提问"
                onClick={() =>
                  askAgent({
                    scope: {
                      kind: "attachment",
                      paperId: tab.paper!.id,
                      attachmentKey: tab.source?.attachmentKey || "local",
                    },
                    question: `解释《${paperTitle(tab.paper!)}》的研究方法，并引用原文证据。`,
                  })
                }
              >
                询问 Agent
              </button>
              <ReadingMenu title="更多阅读操作">
                <button onClick={() => { setChecked([paperId(tab.paper!)]); void selectSection("evidence"); }}>提取证据</button>
                <button onClick={() => seedGraph(tab.paper)}>相关论文</button>
              </ReadingMenu>
            </div>
          )}
          {section === "workspace" && tab?.kind === "pdf" && (
            <div className={sideNote ? "reading-panes" + (readerWidth < 740 ? " reading-panes-stacked" : "") : "reading-single"}>
              <Reader
                host={host}
                migrateLegacyPosition={migrateDefaultDrafts}
                settings={{
                  scrollMode: settings.pdfScrollMode || "continuous",
                  zoom: settings.pdfZoom || "page-width",
                }}
                workspaceNamespace={workspaceNamespace}
                paper={tab.paper!}
                source={tab.source!}
                page={page}
                onPage={setPage}
                quote={sourceQuote}
                onContext={useSelection}
                selectionAdded={agentCtx.scope.mode === "none" ? undefined : context}
                noteTargetLabel={noteTargetLabel}
                onSourceSnapshot={snapshot => setTabs(previous => previous.map(item => item.id === tab.id ? { ...item, source: { ...item.source, sourceSnapshot: snapshot } } : item))}
                onNote={(text) =>
                  void run("保存选文", () => appendNote(text, tab.paper))
                }
                onError={setError}
              />
              {sideNote && (
                managedNoteSessionId ? sessionNoteEditor(managedNoteSessionId) : researchNoteEditor(workspaceNamespace + ":" + (note.paperId || tab.id), migrateDefaultDrafts ? note.paperId || tab.id : undefined)
              )}
            </div>
          )}
          {section === "workspace" && tab?.kind === "note" && isNoteReadingTab(tab) && tab.noteTarget && (
            <NoteTab key={`${workspaceNamespace}:${tab.id}:${tab.reloadToken || 0}`} target={tab.noteTarget} workspaceId={workspaceInfo?.id || workspaceNamespace} call={call} onLink={href => void link(href)}
              onEdit={tab.noteTarget.source === "workbench" ? () => void link("rwb://note/" + encodeURIComponent(tab.noteTarget!.noteId!)) : undefined}
              onDelete={tab.noteTarget.source === "workbench" ? () => void run("核对工作站笔记", () => requestLocalDeletion("note", tab.noteTarget!.noteId!)) : undefined}
              onOpenWindow={() => void run("独立阅读笔记", () => openIndependentNote(tab.noteTarget!))} />
          )}
          {section === "workspace" && tab?.kind === "note" && !isNoteReadingTab(tab) && (
            managedNoteSessionId ? sessionNoteEditor(managedNoteSessionId) : researchNoteEditor(tab.noteTarget ? `${workspaceNamespace}:note:${note.id}` : workspaceNamespace + ":" + (note.paperId || tab.id), tab.noteTarget ? workspaceNamespace + ":" + (note.paperId || tab.id) : migrateDefaultDrafts ? note.paperId || tab.id : undefined)
          )}
          {section === "vault" && (
            <div className="section vault-object-workspace">
              <div className="vault-object-heading"><h2>{vaultSelectedNoteId === note.id ? note.title || "研究笔记" : "研究笔记"}</h2><ActionMenu label="笔记更多操作" iconOnly actions={[
                { id: "new", label: "新建 / 打开论文笔记", icon: "plus", run: () => void openNote() },
                ...(vaultSelectedNoteId === note.id ? [{ id: "window", label: "独立阅读", icon: "reading" as const, run: () => void run("独立阅读笔记", () => openIndependentNote({ source: "workbench", noteId: note.id, paperId: note.paperId })) }, { id: "tab", label: "在标签中编辑", icon: "file" as const, run: () => void link("rwb://note/" + encodeURIComponent(note.id)) }] : []),
                { id: "trash", label: "本地回收站", icon: "trash", run: () => void run("查看回收站", openLocalTrash) },
              ]} /></div>
              {sidebarCollapsed && <label className="vault-object-select">选择笔记<select aria-label="选择研究笔记" value={vaultSelectedNoteId} onChange={event => void run("选择研究笔记", () => selectVaultNote(event.target.value))}><option value="">选择笔记</option>{vaultNotes.map(item => <option key={item.id} value={item.id}>{item.title || "研究笔记"}</option>)}</select></label>}
              {vaultSelectedNoteId === note.id && vaultNotes.some(item => item.id === note.id) ? <>
                <Tabs label="笔记对象页面" active={vaultNoteView} onChange={value => { setVaultNoteView(value); if (value === "links") void run("查询双向链接", async () => { const owner = getWorkspaceIdentity(), id = note.id; const found = await call("notes.backlinks", { noteId: id }); if (owner === getWorkspaceIdentity() && noteState.current.id === id) setBacklinks(found); }); }} items={[{ id: "content", label: "正文" }, { id: "review", label: "建议审核与历史" }, { id: "links", label: "双向链接" }]} />
                {managedNoteSessionId ? <div hidden={vaultNoteView !== "content"}>{sessionNoteEditor(managedNoteSessionId)}</div> : researchNoteEditor(`${workspaceNamespace}:note:${note.id}`, undefined, true)}
                {managedNoteSessionId && vaultNoteView === "review" && <p>会话笔记保留原讨论记录。请从正文进入关联讨论，继续审核该会话的结果。</p>}
                <section hidden={vaultNoteView !== "links"} aria-label="笔记关联">{backlinks?.items?.length ? <ul className="vault-backlinks">{backlinks.items.map((item: Row) => <li key={item.id}><button onClick={() => void run("选择关联笔记", () => selectVaultNote(item.id))}>{item.title || "研究笔记"}</button><span className="muted">{(item.matchTypes || []).map((kind: string) => ({ "note-id": "引用该笔记", "note-title": "按标题引用", "ambiguous-note-title": "标题相同，需核对", "paper-link": "引用当前文献", "paper-association": "同篇文献的笔记" } as Record<string, string>)[kind] || "相关笔记").join(" · ")}</span></li>)}</ul> : <p>{backlinks ? "尚未找到与此记录关联的笔记。" : "正在读取此笔记的关联…"}</p>}</section>
              </> : <EmptyState title={vaultNotes.length ? "选择一条研究笔记" : "把阅读变成可追溯的笔记"} description={vaultNotes.length ? "在左栏选择笔记，查看正文、建议和双向链接。" : "从论文选文保存原文与页码，或新建研究笔记。"} action={<button onClick={() => void openNote()}>新建 / 打开论文笔记</button>} />}
            </div>
          )}
          {captureImportOpen && ready && workspaceInfo?.id && workspaceInfo.id === getWorkspaceIdentity() && (
            <Suspense fallback={<p>正在打开采集入口…</p>}>
              <CaptureImportDialog key={workspaceNamespace} workspaceId={workspaceInfo.id}
                selected={captureTarget ?? (localMode ? undefined : selected)}
                onClose={() => { setCaptureImportOpen(false); setCaptureTarget(undefined); }}
                onImported={paper => {
                  setCaptureTarget(paper);
                  setLocalEpoch(n => n + 1);
                  if (section === "library") setLocalMode(true);
                }} models={host.models} onSummary={(paperId,attachmentKey) => host.openSummary({papers:[attachmentKey?{paperId,attachmentKey}:paperId]})} />
            </Suspense>
          )}
          {section === "library" && localMode && ready && workspaceInfo?.id && workspaceInfo.id === getWorkspaceIdentity() && (
            <LocalLibraryPanel key={JSON.stringify([workspaceInfo.id, localEpoch])} workspaceId={workspaceInfo.id}
              onOpenPaper={id => { if (workspaceInfo.id === getWorkspaceIdentity()) void openPaperById(id); }}
              onPdf={paper => { setCaptureTarget(paper); setCaptureImportOpen(true); }} />
          )}
          {section === "library" && !localMode && tableLibrary && (
            <LibraryTable
              papers={papers} total={total} offset={offset} selectedId={selected?.id} checkedIds={checked}
              preferences={libraryPreferences} saving={libraryPreferencesSaving} loading={busy === "读取文献"}
              coverageWarning={libraryCoverageWarning}
              scopeName={triage ? readingStates[triage] : collections.find(row => row.key === collection)?.name || "全部文献"}
              onSelect={setSelected} onOpen={paper => void openPaper(paper)}
              onToggle={id => setChecked(current => current.includes(id) ? current.filter(value => value !== id) : [...current, id])}
              onPage={cursor => void loadLibrary(cursor)} onPreferences={saveLibraryPreferences}
              onSummary={() => host.openSummary({ papers: checked })} onRefresh={() => void loadLibrary(offset)}
            />
          )}
          {section === "library" && !localMode && !tableLibrary && (
            <div className="section library-home">
              <h2>开始阅读</h2>
              {settings.showGettingStarted !== false && (
                <p>
                  在左侧选择分类，再点击论文标题查看文献详情，在详情页选择要阅读的附件。PDF、笔记与
                  Agent 可在同一工作区协作。
                </p>
              )}
              <div className="toolbar">
                <button onClick={() => void choosePdf()}>打开本地 PDF</button>
                <button onClick={() => openHelp("start")}>入门帮助</button>
              </div>
              {Boolean(titledReadingHistory.length) && <div className="library-reading-sessions">
                <h3>继续上次阅读</h3>
                {titledReadingHistory.slice(0, 6).map(session => <button key={session.id} disabled={!ready || agentBusy || Boolean(agentState.turnId) || noteAppendBusy} onClick={() => void run("恢复阅读", () => restoreReadingSession(session.id))}>
                  <strong title={session.title}>{session.title || "阅读会话"}</strong>
                  <span title={session.paperTitle}>{session.paperTitle} · {typeof session.turnCount === "number" ? `${session.turnCount} 轮` : "轮次数待核对"} · {Number.isInteger(session.lastPage) && session.lastPage > 0 ? `上次第 ${session.lastPage} 页` : "上次页码未知"}</span>
                  {session.humanPreview && <small>人工补充：{session.humanPreview}</small>}
                </button>)}
              </div>}
              {closedTabs.length > 0 && (
                <div className="library-recent">
                  <h3>最近关闭的文档</h3>
                  {closedTabs.slice(0, 6).map((recent) => (
                    <button
                      key={recent.id}
                      onClick={() => {
                        activate(recent);
                        setClosedTabs((old) =>
                          old.filter((item) => item.id !== recent.id),
                        );
                      }}
                    >
                      {recent.title}
                    </button>
                  ))}
                </div>
              )}
              <details className="library-management">
                <summary>
                  批量管理与证据工作流（{checked.length} 篇已选）
                </summary>
                <div className="section">
                  <div className="workspace-heading">
                    <div>

                      <h2>
                        {triage
                          ? readingStates[triage]
                          : collections.find((c) => c.key === collection)
                              ?.name || "文献库"}
                      </h2>

                    </div>
                    <button onClick={() => void loadLibrary()}>
                      <Icon name="refresh" size={16} />
                      刷新
                    </button>
                  </div>
                  <div className="toolbar">
                    <input
                      placeholder="标题、作者、DOI"
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                      onKeyDown={(e) => e.key === "Enter" && void loadLibrary()}
                    />
                    <button onClick={() => void loadLibrary()}>搜索</button>
                    <button onClick={() => void compare()}>
                      比较勾选论文 ({checked.length})
                    </button>
                    <button
                      disabled={!checked.length && !collection}
                      title={
                        checked.length || collection
                          ? "为勾选的文献或当前分类生成 AI 总结"
                          : "先勾选文献或选择一个分类"
                      }
                      onClick={() =>
                        host.openSummary(
                          checked.length
                            ? { papers: checked }
                            : {
                                collectionKey: collection,
                                includeSubcollections,
                              },
                        )
                      }
                    >
                      AI 总结
                      {checked.length
                        ? ` (${checked.length})`
                        : collection
                          ? "（当前分类）"
                          : ""}
                    </button>
                  </div>
                  <div className="toolbar selection-toolbar">
                    <label>
                      <input
                        type="checkbox"
                        checked={includeSubcollections}
                        onChange={(e) =>
                          setIncludeSubcollections(e.target.checked)
                        }
                      />
                      包含子分类
                    </label>
                    <button onClick={() => void selectScope()}>
                      选择当前范围
                    </button>
                    <button
                      disabled={!checked.length}
                      onClick={() => setChecked([])}
                    >
                      清除选择
                    </button>
                    <span>
                      {checked.length
                        ? `${checked.length} 篇已选`
                        : "双击论文查看详情"}
                    </span>
                  </div>
                  <div className="source-line">
                    {sourceLabel} · {total} 条
                    <span className="source-sync-controls" aria-label="文献自动更新">
                      <span role="status" title={sourceSyncState.lastError || sourceSyncState.applyError || ""}>{sourceSyncState.syncing ? "正在核对变化" : sourceSyncState.paused ? "自动更新已暂停" : sourceSyncState.status === "failed" ? "更新失败 · 显示缓存" : sourceSyncState.status === "waiting-retry" ? "等待重试" : sourceSyncState.status === "synced" ? "文献已更新" : sourceSyncState.status === "version-unavailable" ? "已核对 · 来源无版本号" : "自动核对文献变化"}</span>
                      <button disabled={!ready || sourceSyncState.syncing} onClick={() => void run("核对文献变化", async () => { await sourceSync.current?.refresh(true, true); })}>立即核对</button>
                      <button disabled={!ready} onClick={() => void run(sourceSyncState.paused ? "恢复文献更新" : "暂停文献更新", async () => { if (sourceSyncState.paused) await sourceSync.current?.resume(); else await sourceSync.current?.pause(); })}>{sourceSyncState.paused ? "恢复自动更新" : "暂停自动更新"}</button>
                    </span>
                  </div>
                  <div className="paper-list">
                    {papers.map((p) => (
                      <div
                        key={p.id}
                        className={
                          "paper-row " +
                          (selected?.id === p.id ? "selected" : "")
                        }
                        onClick={() => setSelected(p)}
                        onDoubleClick={() => void openPaper(p)}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          setSelected(p);
                          setPaperMenu({
                            paper: p,
                            x: e.clientX,
                            y: e.clientY,
                          });
                        }}
                      >
                        <input
                          aria-label={"选择 " + paperTitle(p)}
                          type="checkbox"
                          checked={checked.includes(p.id)}
                          onChange={(e) =>
                            setChecked((prev) =>
                              e.target.checked
                                ? [...new Set([...prev, p.id])]
                                : prev.filter((id) => id !== p.id),
                            )
                          }
                        />
                        <div>
                          <strong>{paperTitle(p)}</strong>
                          <p>
                            {Array.isArray(p.authors)
                              ? p.authors
                                  .map((a: Row | string) =>
                                    typeof a === "string" ? a : a.name,
                                  )
                                  .join(", ")
                              : ""}{" "}
                            · {p.year || "年份未知"} ·{" "}
                            {readingStates[p.status] || "收件箱"}
                          </p>
                          <small>{p.doi}</small>
                        </div>
                        <button
                          onClick={(e) => {
                            e.stopPropagation();
                            void openPaper(p);
                          }}
                        >
                          阅读
                        </button>
                      </div>
                    ))}
                    {!papers.length && (
                      <EmptyState
                        title={query ? "没有匹配的论文" : "文献库准备就绪"}
                        description={
                          query
                            ? "调整搜索词，或换一个文献分类。"
                            : "连接正在运行的 Zotero，或打开本地 PDF 开始阅读。"
                        }
                        action={
                          <button onClick={() => void choosePdf()}>
                            打开本地 PDF
                          </button>
                        }
                      />
                    )}
                  </div>
                  <div className="toolbar">
                    <button
                      disabled={offset === 0}
                      onClick={() => void loadLibrary(Math.max(0, offset - 50))}
                    >
                      上一页
                    </button>
                    <span>
                      {papers.length ? offset + 1 : 0}–{offset + papers.length}{" "}
                      / {total}
                    </span>
                    <button
                      disabled={offset + papers.length >= total}
                      onClick={() => void loadLibrary(offset + 50)}
                    >
                      下一页
                    </button>
                  </div>
                  {selected && (
                    <div className="paper-detail">
                      <h3>{paperTitle(selected)}</h3>
                      <p>{selected.abstract || "摘要未提供"}</p>
                      <div className="toolbar">
                        <button onClick={() => void openNote()}>笔记</button>
                        <button
                          onClick={() => {
                            setAgentVisible(true);
                            setChecked([selected.id]);
                            void compare([selected.id]);
                          }}
                        >
                          询问论文
                        </button>
                        <button
                          onClick={() =>
                            void run("索引 MinerU", async () => {
                              setMineru(
                                await call("mineru.index", {
                                  paperId: selected.id,
                                }),
                              );
                              flash("索引结果已保存");
                            })
                          }
                        >
                          索引 MinerU
                        </button>
                        <select
                          aria-label="阅读状态"
                          value={selected.status || "Inbox"}
                          onChange={(e) =>
                            void run("保存阅读状态", async () => {
                              await call("triage.set", {
                                paperId: selected.id,
                                status: e.target.value,
                              });
                              setSelected({
                                ...selected,
                                status: e.target.value,
                              });
                              await loadLibrary();
                            })
                          }
                        >
                          {states.map((s) => (
                            <option key={s} value={s}>
                              {readingStates[s]}
                            </option>
                          ))}
                        </select>
                        <button onClick={() => void journalClub()}>
                          组会提纲
                        </button>
                        <button onClick={() => void exportPpt()}>
                          导出 PPTX
                        </button>
                      </div>
                      {mineru && (
                        <details>
                          <summary>解析 / 索引结果</summary>
                          <div className="mineru-readable-result" role="status">
                            <strong>{["indexed", "reindexed"].includes(mineru.status) ? "文献索引已更新" : mineru.status === "failed" ? "解析核对未完成" : "解析记录已取得"}</strong>
                            {mineru.message && <p>{mineru.message}</p>}
                            {Number.isInteger(mineru.chunks) && <p>可检索片段：{mineru.chunks}</p>}
                            {Array.isArray(mineru.sections) && <p>论文小节：{mineru.sections.length}</p>}
                            <p>可在阅读器、总结和原文定位中使用已核对的内容。</p>
                            <button onClick={() => void navigator.clipboard.writeText(scrubSecrets(JSON.stringify(mineru, null, 2))).then(() => flash("已复制解析排查记录"))}>复制排查记录</button>
                          </div>
                        </details>
                      )}
                    </div>
                  )}
                </div>
              </details>
            </div>
          )}
          {section === "discovery" && (
            <DiscoveryWorkspace
              externalNavigation={contextVisible} selectedRoleId={discoveryRoleId} onRoleChange={id => { setDiscoveryRoleId(id); setDiscoveryHistoryTarget(undefined); }} onRolesChange={setDiscoveryRoles} onRoleLockedChange={setDiscoveryRoleLocked}
              initialRoleRunId={discoveryHistoryTarget?.id}
              roleRunRequestId={discoveryHistoryTarget?.request}
              query={researchQuestion}
              onQuery={setResearchQuestion}
              host={host}
              onSelectPaper={(p) => {
                setSelected(p);
                setPaperPreview(p);
              }}
              onReadingList={async (p) => {
                await call("triage.set", { paperId: p.id, status: "To Read" });
                flash("已加入工作站阅读清单");
              }}
              onGraph={(p) => {
                setSelected(p);
                seedGraph(p);
              }}
            />
          )}
          {researchOpened.includes("review") && (
            <div style={{ display: section === "review" ? "contents" : "none" }}>
              <ResearchQA
                host={host}
                mode="review"
                initialQuestion={reviewQuestion}
                checkedPaperIds={checked}
                selectedPaper={researchPaper}
                activeAttachment={agentOptions.activeAttachment}
                collection={agentOptions.collection}
                includeSubcollections={includeSubcollections}
              />
            </div>
          )}
          {researchOpened.includes("evidence") && (
            <div
              style={{ display: section === "evidence" ? "contents" : "none" }}
            >
              <EvidenceMatrix
                host={host}
                checkedPaperIds={checked}
                papers={papers as Array<Row & { id: string }>}
                exportFile={exportBytes}
              />
            </div>
          )}
          {researchOpened.includes("graph") && (
            <div style={{ display: section === "graph" ? "contents" : "none" }}>
              <ResearchGraph
                host={host}
                externalNavigation={!sidebarCollapsed}
                theme={theme}
                seed={graphSeed}
                openGraph={graphOpen}
                onSavedGraphsChange={() =>
                  void call("graph.list")
                    .then((list) => setSavedGraphs(entries(list)))
                    .catch(() => undefined)
                }
                papers={papers as Array<Row & { id: string }>}
                checkedPaperIds={checked}
              />
            </div>
          )}
          {section === "projects" && (
            <ProjectsView key={workspaceNamespace} externalNavigation={!sidebarCollapsed} host={host} projects={projects} currentProject={currentProject} checkedPaperIds={checked} notes={vaultNotes} sessions={readingHistory} onProjects={setProjects}
              onKnowledgeSavingChange={saving => { projectKnowledgeSaving.current = saving; }}
              onSelect={project => selectProjectContext(project?.id || "")}
              onOpenPaper={id => void run("打开项目文献", () => openPaperById(id))}
              onOpenNote={id => link("rwb://note/" + id)} onOpenSession={id => void run("打开项目讨论", () => restoreReadingSession(id))}
              onAsk={project => void run("打开项目 Agent", () => openProjectAgent(project))}
              onReview={project => { selectProjectContext(project.id); setChecked(project.paperIds || []); setReviewQuestion(project.question || ""); void selectSection("review"); }}
              onTask={project => { selectProjectContext(project.id); setTaskName(project.name + " · 文献调研"); setResearchQuestion(project.question || ""); void selectSection("tasks"); }}
              onNotice={message => flash(message)} onError={setError} />
          )}
          {ready && (
            <div
              style={
                section === "tasks"
                  ? {
                      display: "flex",
                      flex: 1,
                      minHeight: 0,
                      overflow: "hidden",
                    }
                  : { display: "none" }
              }
            >
              <TaskCenter
                host={host}
                externalNavigation={!sidebarCollapsed}
                onSelectTask={setSelectedTaskId}
                workspaceId={workspaceInfo?.id}
                onOpenSummary={openSummaryFromTask}
                onOpenResearchRun={openResearchFromTask}
                onOpenJournalClubRun={openJournalClubFromTask}
                onSummaryActivityChange={setTaskActivity}
                onTasksChange={setTaskRows}
                selectedTaskId={selectedTaskId}
                initialName={taskName}
                query={researchQuestion}
                onQuery={setResearchQuestion}
                onError={() => {}}
                onNotice={flash}
              />
            </div>
          )}
          {section === "skills" && skillModuleView === "discovery" && workspaceInfo?.id && <SkillDiscoveryWorkspace host={host} workspaceId={workspaceInfo.id}
            onViewSource={openExternal} onImportCandidate={async (candidate, runId) => { const source = skillCandidateImportSource(candidate); setSkillImport({ kind: "github", source, runId, candidateId: candidate.id }); return { state: "review", message: "完整包导入审核已打开。核对后确认导入。" }; }} />}
          {section === "skills" && skillModuleView === "installed" && (
            <SkillsWorkspace
              workflow={workspaceInfo?.id && selectedSkillId === "zotero-journal-club" && skills.find(skill => skill.id === selectedSkillId) ? (
                <JournalClubWorkspace
                  key={workspaceInfo.id}
                  host={host}
                  workspaceId={workspaceInfo.id}
                  openTarget={journalTaskOpenTarget}
                  skill={skills.find(skill => skill.id === selectedSkillId)!}
                  allPapers={papers}
                  selectedPaperIds={checked.length ? checked : selected?.id ? [selected.id] : []}
                  activeProject={projects.find(project => project.id === currentProject)}
                  projects={projects}
                  disabled={Boolean(!ready || workspaceChanging.current || settings.skillDisabled?.[selectedSkillId])}
                  onSavingChange={saving => { markSkillSaving("journalClub", saving); }}
                  onExport={async payload => {
                    if (payload.workspaceId !== getWorkspaceIdentity()) throw Error("汇报所属工作区已切换，请重新打开导出预览。");
                    const checkCurrent = async () => {
                      const saved = await callInWorkspace(payload.workspaceId, "journal-club.run.get", { workspaceId: payload.workspaceId, id: payload.runId });
                      assertJournalClubExportPayloadCurrent(payload, saved.run || saved, getWorkspaceIdentity() || "");
                    };
                    const bytes = await journalClubDeckFromPlan(payload.plan, payload.images || {}, payload.metadata);
                    if (payload.workspaceId !== getWorkspaceIdentity()) throw Error("导出期间工作区已切换，本次文件未保存。");
                    await checkCurrent();
                    await exportBytes("journal-club.pptx", bytes, checkCurrent);
                  }}
                />
              ) : undefined}
              management={skillManagement}
              actionRequest={skillObjectAction}
              useRequest={skillUseRequest}
              onUseRequestHandled={request => setSkillUseRequest(current =>
                current?.workspaceId === request.workspaceId && current.skillId === request.skillId && current.serial === request.serial ? undefined : current)}
              onShowList={() => setSidebarCollapsed(false)}
              externalNavigation={contextVisible}
              activePaper={selected}
              skills={skills}
              selectedId={selectedSkillId}
              disabled={settings.skillDisabled || {}}
              logs={skillLogs}
              runningId={runningSkillId}
              agentReady={Boolean(agentState.inferenceReady)}
              agentOption={agentRouteOption(agentState, connectionMode)}
              agentBusy={agentBusy || Boolean(agentState.turnId)}
              papers={
                checked.length
                  ? checked.map(
                      (id) =>
                        papers.find((p) => p.id === id) ||
                        tabs.find((t) => t.paper?.id === id)?.paper || {
                          id,
                          title: id,
                        },
                    )
                  : selected
                    ? [selected]
                    : []
              }
              question={researchQuestion}
              onRun={(s, input) => void runSkill(s, input)}
              onToggle={toggleSkill}
              onOpenResult={(entry) => {
                if (entry.result?.content) {
                  setExportPreview({
                    content: entry.result.content,
                    title:
                      skills.find((s) => s.id === entry.skillId)?.name ||
                      "Skill 结果",
                    doi: "",
                  });
                } else if (entry.skillId === "literature-discovery") {
                  setDiscovery(entry.result);
                  void selectSection("discovery");
                } else if (entry.skillId === "evidence-synthesis")
                  void selectSection("evidence");
                else if (entry.skillId === "scheduled-literature-monitoring")
                  void selectSection("tasks");
                else
                  setExportPreview({
                    content: skillResultMarkdown(entry),
                    title: "Skill 结果",
                    doi: "",
                  });
              }}
              onSaveResult={(entry) =>
                void run("导出 Skill 结果", () =>
                  exportBytes(
                    entry.skillId + (entry.result?.content ? ".md" : ".json"),
                    new TextEncoder().encode(
                      entry.result?.content ||
                        JSON.stringify(entry.result, null, 2),
                    ),
                  ),
                )
              }
              onConnect={() => {
                setSettingsCategory("diagnostics");
                void selectSection("diagnostics");
              }}
              onHelp={() => openHelp("skills")}
              onLink={link}
            />
          )}
          {(section === "settings" || section === "diagnostics") && (
            <SettingsCenter
              externalNavigation={contextVisible}
              settings={settings}
              workspace={workspaceInfo}
              initialCategory={settingsCategory}
              theme={theme}
              onTheme={setTheme}
              appearanceLayout={<section className="workspace-appearance-layout" aria-label="当前工作区布局">
                <h3>当前工作区布局</h3><p className="muted">这些布局调整即时保存到当前工作区，阅读、科研和 Agent 模式分别保留栏宽与折叠状态。</p>
                <div className="layout-controls">
                  <label>布局模式<select aria-label="工作区布局模式" value={layout} onChange={event => void chooseLayout(event.target.value)}><option value="reading">阅读</option><option value="research">科研</option><option value="agent">Agent</option></select></label>
                  <label>导航宽度 · {leftWidth}px<input aria-label="导航宽度" type="range" min={170} max={360} value={leftWidth} onChange={event => setLeftWidth(Number(event.target.value))} /></label>
                  <label>Agent 宽度 · {agentWidth}px<input aria-label="Agent 面板宽度" type="range" min={260} max={layout === "agent" ? 720 : 620} value={agentWidth} onChange={event => setAgentWidth(Number(event.target.value))} /></label>
                  <label className="layout-checkbox"><input type="checkbox" checked={sidebarCollapsed} onChange={event => setSidebarCollapsed(event.target.checked)} />折叠导航</label>
                  <label className="layout-checkbox"><input type="checkbox" checked={sidebarPinned} onChange={event => setSidebarPinned(event.target.checked)} />固定导航（关闭后按既有悬浮规则展示）</label>
                  <label className="layout-checkbox"><input type="checkbox" checked={agentVisible} onChange={event => setAgentVisible(event.target.checked)} />显示 Agent 面板</label>
                </div><button onClick={() => void resetLayout()}>恢复当前布局默认</button>
              </section>}
              onSaved={(next) => {
                const connectionChanged = JSON.stringify(connectionPreferences(next)) !== JSON.stringify(connectionPreferences(settings));
                if (connectionChanged || selectedAgentKind(next) !== selectedAgentKind(settings)) invalidateAgentRouteScope();
                latestGenerationSettings.current = next;
                const changedKeys = new Set([...Object.keys(settings), ...Object.keys(next)]);
                const routeSettingsChanged = [...changedKeys].some(key => !["appearance", "agentCommands", "agentQuickPrompts", "agentCommandUsage", "uiFontSize"].includes(key) && JSON.stringify(settings[key]) !== JSON.stringify(next[key]));
                setSettings(next);
                const chosen = connectionPreferences(next);
                setAdapter(chosen.adapter);
                setConnectionMode(chosen.mode);
                setProviderCostsAccepted(chosen.acceptProviderCosts === true);
                setModel(resolveGeneration(next, "agent", {}, "agent", undefined, selectedAgentKind(next)).config.model || "");
                if (routeSettingsChanged) window.dispatchEvent(new CustomEvent("rwb-model-routes-changed"));
                if (connectionChanged) void connectionService.ensure("settings");
              }}
              onSwitch={switchWorkspace}
              onError={setError}
              onNotice={flash}
              onAgent={() => setAgentVisible(true)}
              onHelp={openHelp}
              onLink={link}
              host={host}
              agentConnectionPanel={agentConnectionPanel}
              onRefreshAgentModels={kind => modelDirectoryService.refresh(kind)}
              agentModelDirectoryKey={modelDirectoryRevision}
              panels={{
                discovery: workspaceInfo?.id ? <SearchServicesPanel workspaceId={workspaceInfo.id} /> : undefined,
                translate: <TranslateSettings host={host} />,
                summaryTemplates: <SummaryTemplatesPanel host={host} />,
                diagnostics: <details className="agent-development-log"><summary>运行排查资料</summary><p>已记录最近的 Agent 活动。连接状态、实际模型和失败原因可在本页 Agent 连接模块中查看。</p><button onClick={() => void navigator.clipboard.writeText(scrubSecrets(JSON.stringify(events.slice(-10), null, 2))).then(() => flash("已复制运行排查记录"))}>复制排查记录</button></details>,
              }}
            />
          )}
          {section === "help" && (
            <HelpCenter
              applicationVersion={APPLICATION_VERSION}
              externalNavigation={contextVisible}
              initialTopic={helpTopic}
              onAction={(id) => void selectSection(id)}
              onLink={link}
            />
          )}
        </Suspense>
      </main>
      <div
        className="splitter agent-splitter"
        style={showAgent ? undefined : { display: "none" }}
        role="separator" aria-orientation="vertical" aria-label="Agent 栏宽度" tabIndex={showAgent ? 0 : -1}
        aria-valuenow={Math.round(agentWidth)} aria-valuemin={260} aria-valuemax={720}
        onDoubleClick={() => setAgentWidth(defaultLayoutView(layoutMode(layout), windowWidth).agentWidth)}
        onKeyDown={event => { if (!["ArrowLeft", "ArrowRight"].includes(event.key)) return; event.preventDefault(); setAgentWidth(value => Math.max(260, Math.min(720, value + (event.key === "ArrowLeft" ? 12 : -12)))); }}
        onMouseDown={(e) => resize("agent", e)}
      />
      <aside
        className="agent-panel"
        style={showAgent ? undefined : { display: "none" }}
      >
        <div className="agent-session-head">
        <div className="panel-heading agent-heading">
          <div className="agent-ready-row">
          <IconButton label="收起 Agent" icon="panelRight" onClick={() => setAgentVisible(false)} />
          </div>
        </div>
        <ReadingSessionBar compact state={readingSave} history={titledReadingHistory} messages={messages} showLatest={showLatest} onLatest={showLatestAnswer} busy={!ready || agentBusy || Boolean(agentState.turnId) || draftResolving || answerSaveBusy || noteAppendBusy || localDeletionBusy} onOpen={id => void run("打开会话", () => restoreReadingSession(id))} onNew={() => void run("新会话", freshReadingSession)} onNote={() => void run("打开会话笔记", openSessionNote)}
          onContinuation={() => setReadingContinuationOpen(value => !value)}
          onNoteReader={() => { if (readingSave.session?.noteId) void run("独立阅读会话笔记", () => openIndependentNote({ source: "workbench", noteId: readingSave.session!.noteId, paperId: readingSave.session!.paperId })); }}
          onDelete={id => void run("核对本地会话", () => requestLocalDeletion("session", id))}
          onSync={() => void run("查看 Zotero 协同", openNoteSync)} onSave={() => void run("重试本地保存", persistChat)} onConflict={() => void run("查看文件副本", reviewNoteFiles)} onJump={index => {
          const viewport = messagesViewport.current;
          const target = viewport?.querySelector<HTMLElement>(`[data-message-index="${index}"]`);
          if (!viewport || !target) return;
          stayAtLatest.current = false;
          setShowLatest(true);
          viewport.scrollTo({ top: Math.max(0, viewport.scrollTop + target.getBoundingClientRect().top - viewport.getBoundingClientRect().top - 5), behavior: "instant" });
        }} />
        {readingContinuationOpen && readingSave.session?.id && <ReadingContinuationPanel key={readingSave.session.id} session={readingSave.session} call={call} models={host.models}
          generation={resolveGeneration(settings, "agent", agentRequestGeneration, "agent", undefined, executionAgent).config} cwd={readingWorkingDirectory()}
          disabled={!ready || agentBusy || Boolean(agentState.turnId) || readingSave.saving || !readingSave.saved || answerSaveBusy || noteAppendBusy}
          onSaved={async result => { readingStore.noteSaved(readingStore.sessionId, result); }}
          onActivate={async result => { await readingStore.load(result.session.id); providerResetRequired.current = true; historyReplay.current = true; setThreadId(""); }} />}
        </div>
        {objectTask && <div className="agent-object-context" aria-label="当前 Agent 对象任务">
          <AgentComposerMenu label={objectTask.title} title="查看当前任务名称" closeKey={`${workspaceInfo?.id || ""}:${objectTask.title}`}><p>{objectTask.title}</p></AgentComposerMenu><small>{objectTask.intent === "update" ? "辅助修改" : objectTask.intent === "create" ? "辅助创建" : "讨论"}</small>
          {objectTask.target && <button onClick={() => { const module = objectTask.origin.module; if (objectTask.parser === "research-graph") { setGraphOpen({ id: objectTask.target!.id, token: Date.now() }); void selectSection("graph"); } else if (module === "templates") host.openSettings("summaryTemplates"); else if (module === "notes" && objectTask.origin.objectId) host.openNote(objectTask.origin.objectId); else { if (module === "skills" && objectTask.origin.objectId) setSelectedSkillId(objectTask.origin.objectId); if (module === "projects" && objectTask.origin.objectId) { setCurrentProject(objectTask.origin.objectId); currentProjectRef.current = objectTask.origin.objectId; } void selectSection(module === "automation" ? "tasks" : module === "research" || module === "discovery" ? "discovery" : module === "projects" ? "projects" : "skills"); } }}>到对象页面审核</button>}
        </div>}
        {queuedObjectTask && <div className="agent-object-context" role="status"><span>待切换：{queuedObjectTask.title}</span><button disabled={agentBusy || Boolean(agentState.turnId) || questionPreparationBusy} onClick={() => void openAgentTask(queuedObjectTask).catch(problem => setError(errorText(problem)))}>切换任务</button><button onClick={() => setQueuedObjectTask(undefined)}>取消切换</button></div>}
        {sessionMismatch && <div className="reading-session-mismatch" role="status">
          <p title={`当前会话关联 ${associatedPaperTitle}；当前文献 ${paperTitle(tab!.paper!)}`}>当前会话关联《{associatedPaperTitle}》；正在阅读《{paperTitle(tab!.paper!)}》。</p>
          <div>
            {activePaperSession && <button disabled={!ready || agentBusy || Boolean(agentState.turnId) || noteAppendBusy || answerSaveBusy} onClick={() => void run("切换本篇会话", () => restoreReadingSession(activePaperSession.id))}>切换到本篇上次会话</button>}
            <button disabled={!ready || agentBusy || Boolean(agentState.turnId) || noteAppendBusy || answerSaveBusy} onClick={() => void run("新建本篇会话", () => freshReadingSession(tab?.paper))}>为本篇新建会话</button>
          </div>
        </div>}
        {readingSourceIssue && <div className="reading-source-issue" role="status"><p>{readingSourceIssue.message}</p><button disabled={!ready || agentBusy} onClick={() => void run("重新核对阅读附件", recheckReadingSource)}>核对并打开当前附件</button><button onClick={() => void openPaperById(readingSourceIssue.paperId)}>查看文献详情</button></div>}
        {answerReturn && answerReturn.view.owner === answerReturnOwner() && <button onClick={returnToAnswer}>返回原回答</button>}
        <div className="messages" aria-live="polite" aria-relevant="additions" ref={messagesViewport} onPointerDownCapture={event => {
          if (!(event.target instanceof Element) || !event.target.closest("a,button")) return;
          beforeSourceClick.current = captureAnswerReturn(event.currentTarget, answerReturnOwner(), event.target.closest<HTMLElement>("[data-message-id]")?.dataset.messageId);
        }} onClickCapture={event => {
          if (!(event.target instanceof Element) || !event.target.closest("a,button")) return;
          const messageId = event.target.closest<HTMLElement>("[data-message-id]")?.dataset.messageId;
          if (event.detail === 0 || beforeSourceClick.current?.messageId !== messageId)
            beforeSourceClick.current = captureAnswerReturn(event.currentTarget, answerReturnOwner(), messageId);
        }} onScroll={event => {
          const viewport = event.currentTarget;
          stayAtLatest.current = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 70;
          if (!stayAtLatest.current) latestAnswerPending.current = false;
          const latest = Array.from(viewport.querySelectorAll<HTMLElement>(".message.assistant")).at(-1);
          const distance = latest ? latest.getBoundingClientRect().top - viewport.getBoundingClientRect().top : 0;
          setShowLatest(Boolean(latest && (distance < -160 || distance > viewport.clientHeight)));
        }}>
        {businessModelActivity && !archivedAgentRun && <ModelRunActivity key={businessModelActivity.key} models={host.models} requestId={businessModelActivity.requestId} saved={heldBusinessModelActivity?.activity} text={heldBusinessModelActivity?.text ?? businessModelActivity.text} title="业务任务执行过程" />}
        {!archivedAgentRun && heldBusinessModelActivity?.error && businessModelActivity && !host.models.getActivity?.(businessModelActivity.requestId) && <p className="muted" role="status">原任务执行过程暂不可读取：{heldBusinessModelActivity.error}</p>}
        {!archivedAgentRun && objectTask && !businessModelActivity && messages.some(message => message.role === "assistant") && <p className="muted">此会话未记录可读取的模型任务标识，原回答与已有执行记录仍可查看。</p>}
        {archivedAgentRun && (() => {
          const display = agentProposalDisplay({ request: archivedAgentRun.request, status: archivedAgentRun.state, text: archivedAgentRun.result?.text || "", truncated: archivedAgentRun.result?.truncated, proposalError: archivedAgentRun.result?.proposalError, error: archivedAgentRun.error });
          const record = runContextRecord(archivedAgentRun);
          return <section aria-label="历史 Agent 完整回答">
            <div className="toolbar"><strong>{archivedAgentRun.purpose || "历史任务"}</strong><button onClick={() => setArchivedAgentRun(undefined)}>返回当前对话</button></div>
            <p>原任务记录 · {archivedAgentRun.state === "completed" ? "已完成" : archivedAgentRun.state === "cancelled" ? "已取消" : "未完成"}</p>
            <ModelRunActivity models={host.models} saved={archivedAgentRun.observedActivity} />
            {record?.question && <div className="message user"><Markdown text={record.question} onLink={host.openLink} /></div>}
            <GenerationRecord audit={archivedAgentRun.result?.generation} />
            <BusinessTaskResult host={host} runId={archivedAgentRun.id} workspaceId={getWorkspaceIdentity() || ""} result={archivedAgentRun.result} enabled={Boolean(record?.agentTask?.businessTools)} onLink={host.openLink}><Markdown answerPhase="final" text={display?.markdown || annotateAnswer(archivedAgentRun.result?.text || archivedAgentRun.error?.message || "此记录没有保存回答正文。", record, [])} raw={Boolean(display)} onLink={href => {
              const followed = followCitation(href, record, [], { openAttachment: (ref, target) => void openHistoricalAttachment(record, [], ref, target), openLink: host.openLink, notice: flash });
              if (followed.reveal) setReveal({ owner: answerEvidenceOwner(undefined, archivedAgentRun.id), index: -1, mark: { reference: followed.reveal, at: Date.now() } });
            }} /></BusinessTaskResult>
            {display && <details className="agent-original-reply"><summary>原始回复</summary><pre>{display.originalText}</pre></details>}
            <div className="answer-actions">
            <button onClick={() => void run("复制历史回答", async () => { await navigator.clipboard.writeText(archivedAgentRun.result?.text || ""); flash("回答已复制"); })}>复制</button>
            {record && archivedAgentRun.result?.text && <button disabled={!ready || agentBusy || Boolean(agentState.turnId) || answerSaveBusy || noteAppendBusy || localDeletionBusy} onClick={() => void run("保存历史回答笔记", () => saveWorkbenchAnswer(runAnswerMessage(archivedAgentRun), record, [], true))}>保存为研究笔记</button>}
            {record && <AgentContextUsed key={archivedAgentRun.id} record={record} answer={archivedAgentRun.result?.text || ""} generation={archivedAgentRun.result?.generation} host={{ ...host, openAttachment: (ref, target) => void openHistoricalAttachment(record, [], ref, target) }} disabled={true} reveal={reveal?.index === -1 && reveal.owner === answerEvidenceOwner(undefined, archivedAgentRun.id) ? reveal.mark : undefined} onAction={() => {}} />}
            </div>
            <details><summary>原任务说明</summary><pre>{archivedAgentRun.request?.prompt || "未保存任务说明"}</pre></details>
            <p>此记录保留完整回答和原资料快照。未核验原会话；继续研究可新建对话并重新选择资料。</p>
          </section>;
        })()}
        <div hidden={Boolean(archivedAgentRun)}>
        {!messages.length && <div className="agent-welcome"><Icon name="agent" size={26} /><h3>开始研究对话</h3><p>选择资料，或直接描述要完成的研究任务。</p><div>{parseQuickPrompts(settings.agentQuickPrompts).items.filter(item => item.pinned).map(item => <button key={item.id} onClick={() => { setPrompt(item.prompt); setQuestionFocusRequest(value => value + 1); }}>{item.name}</button>)}</div></div>}
        {resumeClue && resumeClue.sessionId === readingSave.session?.id && !sessionMismatch && <div className="reading-resume-clue" role="status">
          <span title={resumeClue.humanPreview}>上次阅读线索：{resumeClue.page ? `第 ${resumeClue.page} 页` : "页码未知"}{resumeClue.humanPreview ? ` · 人工补充：${resumeClue.humanPreview}` : ""}</span>
          {resumeClue.page && resumeClue.attachment?.attachmentKey && <button onClick={() => void run("返回上次页码", returnToResumePage)}>回原文</button>}
          <button aria-label="收起上次阅读线索" onClick={() => setResumeClue(undefined)}>×</button>
        </div>}
        {sessionHistory.length > 0 && <details className="legacy-reading-history">
          <summary>旧版会话快照 ({sessionHistory.length})</summary>
          {sessionHistory.map((s, i) => (
            <button
              key={i}
              disabled={agentBusy || Boolean(agentState.turnId)}
              onClick={() => {
                void run("恢复会话", () =>
                  withAgentControl(async () => {
                    await readingStore.fresh({ title: "旧版会话", providerThreadId: s.threadId || "", legacyMessages: s.messages || [], legacyContext: s.context });
                    await readingStore.load(readingStore.sessionId);
                    setContext(s.context);
                    await refreshReadingHistory();
                  }),
                );
              }}
            >
              {s.time}
            </button>
          ))}
        </details>}
          {(() => {
            const records = messages.map((m) =>
              m.role === "user" ? recordOf(m) : undefined,
            );
            const parents = messages.map(m => m.role === "assistant" ? readingQuestionIndex(messages, m) : -1);
            const recovered = resolvedFailures(messages, retryOf.current, parents, projectToolReply);
            return messages.map((m, i) => {
              const asked = parents[i];
              const record = recordOf(m) || (asked >= 0 ? records[asked] : undefined);
              if ((record?.progressiveProject === true || record?.progressivePaper === true) &&
                (m.role === "user" && ((record.projectToolRound || 0) > 0 || (record.paperToolRound || 0) > 0) ||
                  m.role === "assistant" && ["generating", "completed"].includes(m.status) && !m.error &&
                    !["failed", "interrupted", "partial", "cancelled"].includes(m.streamActivity?.execution?.status || m.streamActivity?.status) &&
                    !m.streamActivity?.error && projectToolReply(m.text || ""))) return null;
              const proposalDisplay = agentMessageProposalDisplay(m);
              const earlier =
                m.role === "assistant"
                  ? records
                      .slice(0, Math.max(asked, 0))
                      .filter((entry): entry is ContextRecord => Boolean(entry))
                  : [];
              const resolved = recovered.has(m);
              const retry = m.role === "assistant" && m.id && ["failed", "cancelled", "interrupted"].includes(m.status) && <button type="button" disabled={agentBusy || Boolean(agentState.turnId)} onClick={() => {
                      const question = asked >= 0 ? messages[asked]?.text : undefined;
                      if (!question || !record) { setError("此旧记录没有完整资料快照，请核对资料后新建问题。"); return; }
                      if (objectTaskRef.current) {
                        const frozen = savedAgentTask(record.agentTask, getWorkspaceIdentity() || "");
                        if (!frozen || agentTaskKey(frozen) !== agentTaskKey(objectTaskRef.current)) { setError("失败任务与当前对象不同，请从任务历史打开原对象。"); return; }
                        void sendObjectTask(question, record);
                      } else void send(question, agentCtx, context, false, m.id, record);
                    }}>重试</button>;
              const attempts = m.role === "assistant" && m.id ? (readingStore.detail.attempts || []).filter((attempt: Row) => attempt.messageId === m.id) : [];
              const history = attempts.length > 1 && <details className="attempt-history"><summary>查看生成尝试 ({attempts.length})</summary><div>{attempts.map((attempt: Row) => <section key={attempt.id}><small>{answerStatus(attempt.status)}</small><Markdown answerPhase={attempt.status === "generating" ? "generating" : "final"} text={attempt.text || "未生成内容"} /><GenerationRecord audit={attempt.generation} /></section>)}</div></details>;
              const sources = m.role === "assistant" && record && (
                    <AgentContextUsed
                      key={m.currentAttemptId || m.attemptId || m.id}
                      record={record}
                      generation={m.generation}
                      answer={m.text}
                      earlier={earlier}
                      host={{ ...host, openAttachment: (ref, target) => void openHistoricalAttachment(record, earlier, ref, target) }}
                      onAction={(action) => void contextAction(action)}
                      onReadSections={(request) => void readSections(request)}
                      reveal={reveal?.index === i && reveal.owner === answerEvidenceOwner(m, record?.modelRunId) ? reveal.mark : undefined}
                      disabled={agentBusy || Boolean(agentState.turnId)}
                    />
                  );
              const activity = sanitizeAgentStreamActivity(m.streamActivity);
              const compact = m.role === "assistant" && (m.status === "failed" || (m.status === "completed" && m.text?.trim()))
                && !["running", "generating", "partial", "interrupted", "cancelled"].includes(activity?.execution?.status || activity?.status || "")
                && !(m.status === "completed" && (activity?.error || activity?.execution?.status === "failed" || activity?.status === "failed"));
              const save = activity?.execution?.save;
              const count = activity?.eventCount || activity?.events?.length || attempts.length || 1;
              const log = compact && <>
                {save && !["saved", "not-started"].includes(save.status) && <span role="status">{executionSaveLabels[save.status]}</span>}
                {activity?.observability && <span role="status">{activity.observability}</span>}
                {(activity || history || resolved || (!record && m.generation)) && <AnswerDisclosure key={m.currentAttemptId || m.attemptId || m.status} label={`执行记录（${count}）${resolved ? " · 重试已成功" : ""}`}>
                  <AgentStreamActivity status={m.status} text={m.text} activity={m.streamActivity} agentName={agentName(latestAgentState.current)} disclosed />
                  {resolved && retry}
                  {!record && <GenerationRecord audit={m.generation} />}
                  {history}
                </AnswerDisclosure>}
              </>;
              return (
                <div key={m.id || i} className={"message " + m.role} data-status={m.status} data-recovered={resolved || undefined} data-message-id={m.id} data-attempt-id={m.currentAttemptId || m.attemptId} data-model-run-id={record?.modelRunId} data-parent-message-id={m.parentMessageId} data-message-index={i}>
                  <div className="message-heading">
                    {(!resolved || !compact) && <small>{m.role === "user" ? "问题" : m.status === "failed" && !m.text?.trim() ? "未获得回答 · 调用失败" : "回答"}</small>}
                    {!m.text?.trim() && compact && log}
                    {m.role === "assistant" && m.text?.trim() && !["completed", "generating"].includes(m.status) && <span className="answer-state">{answerStatus(m.status)}</span>}
                    {(!resolved || !compact) && retry}
                  </div>
                  {m.role === "assistant" && retryVisible(retryOwner, agentOperations.current.owner, feedbackScope, m.uiOperationId, agentBusy) &&
                     <div role="status">Agent 正在重试当前任务…</div>}
                  {m.role === "assistant" && !compact && <AgentStreamActivity status={m.status} text={m.text} activity={m.streamActivity} agentName={agentName(latestAgentState.current)} />}
                  <div className="message-body"><BusinessTaskResult host={host} runId={record?.modelRunId} workspaceId={getWorkspaceIdentity() || ""} enabled={Boolean(m.role === "assistant" && m.status !== "generating" && record?.agentTask?.businessTools)} onLink={host.openLink}><Markdown
                    text={
                      m.role === "assistant"
                        ? proposalDisplay?.markdown ?? annotateAnswer(m.text, record, earlier)
                        : m.text
                    }
                    answerPhase={m.role === "assistant" ? (m.status === "generating" ? "generating" : "final") : undefined}
                    bodyOwner={m.role === "assistant" && !proposalDisplay ? { messageId: m.id, attemptId: m.currentAttemptId || m.attemptId || "", runId: record?.modelRunId || "" } : undefined}
                    raw={Boolean(proposalDisplay)}
                    onLink={
                      m.role === "assistant"
                        ? (href) => {
                            const followed = followCitation(
                              href,
                              record,
                              earlier,
                              {
                                openAttachment: (ref, target) => void openHistoricalAttachment(record, earlier, ref, target),
                                openLink: host.openLink,
                                notice: flash,
                              },
                            );
                            if (followed.reveal)
                              setReveal({
                                owner: answerEvidenceOwner(m, record?.modelRunId),
                                index: i,
                                mark: {
                                  reference: followed.reveal,
                                  at: Date.now(),
                                },
                              });
                          }
                        : link
                    }
                  /></BusinessTaskResult>
                  </div>
                  {proposalDisplay && <details className="agent-original-reply"><summary>原始回复</summary><pre>{proposalDisplay.originalText}</pre></details>}
                  {m.role === "assistant" && m.text?.trim() && m.status !== "generating" && <div className="answer-actions">
                    <button title="继续当前会话，保留已有输入与资料范围" onClick={() => {
                      const input = document.querySelector<HTMLTextAreaElement>('.agent-panel textarea[aria-label="向 Agent 提问"]');
                      input?.focus();
                      if (input) input.setSelectionRange(input.value.length, input.value.length);
                    }}>继续追问</button>
                    <button onClick={() => void run("复制回答", async () => { await navigator.clipboard.writeText(m.text); flash("回答已复制"); })}>复制</button>
                    {sources}
                    {record && <button className="answer-workbench-save" disabled={!ready || agentBusy || Boolean(agentState.turnId) || answerSaveBusy || noteAppendBusy || localDeletionBusy} onClick={() => void run("保存回答笔记", () => saveWorkbenchAnswer(m, record, earlier))}>保存为研究笔记</button>}
                    {record?.context?.bundleKind === "project" && <button disabled={!ready || agentBusy || noteAppendBusy} onPointerDown={event => event.preventDefault()} onClick={() => {
                      const selected = window.getSelection();
                      const text = selected?.toString().trim();
                      const reject = () => flash("请只在这条回答的同一段 Markdown 正文中选中片段及引用。");
                      if (!selected || selected.rangeCount !== 1 || selected.isCollapsed || !text) { reject(); return; }
                      const range = selected.getRangeAt(0);
                      const element = (node: Node) => node.nodeType === 1 ? node as Element : node.parentElement;
                      const start = element(range.startContainer)?.closest<HTMLElement>("[data-answer-markdown]");
                      const end = element(range.endContainer)?.closest<HTMLElement>("[data-answer-markdown]");
                      const message = start?.closest<HTMLElement>("[data-message-id]");
                      const attemptId = m.currentAttemptId || m.attemptId || "", runId = record.modelRunId || "";
                      if (range.collapsed || !start || !message || !m.id || start !== end || start.dataset.answerMessageId !== m.id ||
                        start.dataset.answerAttemptId !== attemptId || start.dataset.answerRunId !== runId ||
                        message.dataset.messageId !== m.id || (message.dataset.attemptId || "") !== attemptId ||
                        (message.dataset.modelRunId || "") !== runId) { reject(); return; }
                      const fragment = range.cloneContents();
                      if (fragment.querySelectorAll("button,input,select,textarea,summary,details,[role='button']").length) { reject(); return; }
                      const references = Array.from(fragment.querySelectorAll<HTMLAnchorElement>('a[href^="rwb://cite/"]')).map(anchor => anchor.getAttribute("href")!.slice("rwb://cite/".length)).filter(mark => /^P\d{1,4}$/.test(mark));
                      const retained = [...new Set(references)].filter(mark => !text.includes(`[${mark}]`));
                      void run("保存项目回答片段", () => saveWorkbenchAnswer(m, record, earlier, false, text + (retained.length ? `\n\n${retained.map(mark => `[${mark}]`).join(" ")}` : "")));
                    }}>保存选中片段</button>}
                    {m.id && readingSave.session?.noteId && <button aria-expanded={openThought === thoughtKey(m.id)} disabled={!ready || noteAppendBusy || answerSaveBusy} onClick={() => openReadingThought(m.id)}>记录想法</button>}
                    {m.id && (m.currentAttemptId || m.attemptId) && <button className="answer-zotero-save" disabled={!ready || agentBusy || Boolean(agentState.turnId) || answerSaveBusy || noteAppendBusy} onClick={() => void run("预览 Zotero 子笔记", () => openAnswerSave(m))}>{answerExports.some(record => record.messageId === m.id && record.attemptId === (m.currentAttemptId || m.attemptId)) ? "查看 Zotero 保存" : "保存到 Zotero"}</button>}
                    {log}
                  </div>}
                  {m.role === "assistant" && m.id && openThought === thoughtKey(m.id) && <InlineReadingThought value={thoughtDrafts[thoughtKey(m.id)] || ""} onChange={text => editThought(thoughtKey(m.id), text)} onSave={() => void saveReadingThought(m)} onCancel={() => setOpenThought("")} saving={noteAppendBusy} error={thoughtError} />}
                  {m.role === "assistant" && (() => {
                    const records = answerExports.filter(record => record.messageId === m.id && record.attemptId === (m.currentAttemptId || m.attemptId));
                    const last = records.sort((a, b) => String(a.updatedAt).localeCompare(String(b.updatedAt))).at(-1);
                    return last ? <p className="answer-save-result" title={`目标 ${last.parentKey || last.targetPaperId} · 笔记 ${last.noteKey || "尚未取得标识"}`}>{last.needsVerification ? "Zotero 保存结果待核对" : last.lastVerified ? "上次已确认保存到 Zotero" : last.state === "written" ? "上次已收到 Zotero 保存回执" : "上次 Zotero 保存未完成"}</p> : null;
                  })()}
                  {m.role === "assistant" && !compact && <>{!record && <GenerationRecord audit={m.generation} />}{history}</>}
                  {m.role === "assistant" && m.status === "generating" && record && m.text?.trim() && <div className="answer-actions">
                    {sources}
                  </div>}
                </div>
              );
            });
          })()}
        </div>
        </div>
        <div className="agent-composer">
        <AgentAnswerHistory workspaceId={workspaceInfo?.id || ""} openRequest={answerHistoryRequest} disabled={!ready || agentBusy || Boolean(agentState.turnId) || answerSaveBusy || noteAppendBusy || localDeletionBusy} call={(op, args) => callInWorkspace(workspaceInfo?.id || "", op, args)} onOpen={openAgentTaskRun} />
        {approvals.map((a, i) => (
          <ApprovalCard
            key={a.requestId || i}
            request={a}
            onRespond={(args) =>
              void run("提交审批", async () => {
                if (!agentOperations.current.owns(a.uiOperationId))
                  throw Error("此审批已不属于当前 Agent 操作，请刷新状态。");
                await call("agent.approve", args);
                setApprovals((prev) => prev.filter((x) => x !== a));
              })
            }
          />
        ))}
        {materialStatus.notice && <p className="agent-send-issue" role="status">{materialStatus.notice}<button onClick={() => openHelp("mineru")}>资料范围帮助</button></p>}
        {!nativeTarget && agentState.connected && !agentState.inferenceReady && <p className="agent-send-issue" role="status">Agent 暂不能提问。请打开诊断页的 Agent 连接查看原因。</p>}
        {pendingModelSaves.length > 0 && <p className="agent-send-issue" role="status">{pendingModelSaves.length} 个模型结果等待本地保存。<button onClick={() => {
          const workspaceId = getWorkspaceIdentity();
          void retryModelResultSave("retry-button").catch(error => { if (workspaceId === getWorkspaceIdentity()) setError("模型结果仍待保存 · " + errorText(error)); });
        }}>只重试结果保存</button></p>}
        {modelSaveIssue && <p className="agent-send-issue" role="status">{modelSaveIssue}<button onClick={() => {
          const workspaceId = getWorkspaceIdentity();
          void retryModelResultSave("recheck-button").catch(error => { if (workspaceId === getWorkspaceIdentity()) setModelSaveIssue("模型结果仍待保存 · " + errorText(error)); });
        }}>重新核对保存</button></p>}
        {commandDraft && <div className="agent-command-draft" role="status"><AgentComposerMenu label={`/${commandDraft.name} · 已准备，发送后执行`} title="查看已准备命令名称" closeKey={`${workspaceInfo?.id || ""}:${commandDraft.name}`}><p>/{commandDraft.name}</p></AgentComposerMenu><button disabled={agentBusy || Boolean(agentState.turnId)} onClick={() => changeCommandDraft(undefined)}>移除命令关联</button></div>}
        <UnifiedAgentComposer input={<AgentCommandComposer inputRef={questionInput} value={prompt} onChange={setPrompt} commands={commandRegistry.commands}
          prepareRequest={commandPrepareRequest}
          context={commandContext} usage={settings.agentCommandUsage} canSend={canSubmitComposer} onSend={() => void send()}
          disabled={!ready || !inputOwnerReady || agentControl.current || workspaceChanging.current || draftResolving || contextAnalysisBusy || commandPrepareBusy}
          placeholder="描述研究任务，输入 / 查看命令…" rows={compactWindow ? 2 : 3} onPrepare={prepareAppCommand}
          onEscape={() => { questionInput.current?.blur(); document.querySelector<HTMLElement>("main .pdf-scroll")?.focus(); }} />} toolbar={<>
          <AgentComposerMenu label="＋" title="资料与业务上下文" closeKey={`${readingSave.session?.id || ""}:${contextCloseKey}`}>
            {agentTask ? <div className="context agent-task">
              <h4>{agentTask.record.purpose}</h4><ContextSources record={agentTask.record} host={host} mode="answer" />
              <button disabled={agentBusy} onClick={() => { setAgentTask(undefined); setPrompt(current => current === agentTask.prompt ? "" : current); }}>取消任务资料</button>
            </div> : <>
              <AgentContextBar value={agentCtx} onChange={changeAgentContext} options={agentOptions} question={prompt} call={call} host={host}
                disabled={Boolean(objectTask) || agentBusy || Boolean(agentState.turnId) || noteAppendBusy || contextAnalysisBusy}
                onPrepared={prepared => { agentPreview.current = prepared; }} onClearSelection={context ? () => setContext(undefined) : undefined} />
              <AgentSelectionShortcut value={agentCtx} options={agentOptions} onChange={changeAgentContext} disabled={Boolean(objectTask) || agentBusy || Boolean(agentState.turnId) || contextAnalysisBusy}
                onLocate={context?.sourceSnapshot?.contentSha256 && Number.isInteger(context.page) && context.page > 0 ? () => void link(paperLink(context.paperId, context.page, context.attachmentKey, context.sourceSnapshot)) : undefined}
                onClear={context ? () => { changeAgentContext(withoutSelection(agentCtx)); setContext(undefined); } : undefined} />
            </>}
          </AgentComposerMenu>
          <button className="agent-model-trigger" aria-label="模型与思考程度" aria-describedby="active-agent-model" title={nativeTarget ? `原生 · ${nativeTarget.model} · 固定目标只读问答` : `${agentName(executionAgent)} · ${agentDisplayedGeneration.model || "模型未报告"} · ${agentDisplayedGeneration.reasoningEffort || "思考程度未报告"} · ${generationRequestLabel(agentRequestGeneration)} · ${connectionStatus.title}`} disabled={!inputOwnerReady || agentBusy || Boolean(agentState.turnId)} onClick={() => setCommandConfiguration("model")}><span>{nativeTarget ? "原生" : agentName(executionAgent)}</span><span className="agent-model-name">{nativeTarget?.model || agentDisplayedGeneration.model || "选择模型"}</span><span>{nativeTarget ? "" : agentDisplayedGeneration.reasoningEffort || ""}</span></button>
          <span id="active-agent-model" className="agent-model-description">{nativeTarget ? `原生 · ${nativeTarget.model} · 固定目标只读问答` : `${agentName(executionAgent)} · ${agentDisplayedGeneration.model || "模型未报告"} · ${agentDisplayedGeneration.reasoningEffort || "思考程度未报告"} · ${connectionStatus.title}`}</span>
          <ActionMenu label="Agent 更多操作" iconOnly actions={[
            { id: "analysis", label: "分阶段阅读与分析", icon: "research", run: () => setCommandConfiguration("analysis") },
            { id: "directory", label: "工作目录", icon: "folder", disabled: agentBusy || Boolean(agentState.turnId), run: () => setCommandConfiguration("directory") },
            { id: "connection", label: "连接诊断", icon: "diagnostics", run: () => { setSettingsCategory("diagnostics"); void selectSection("diagnostics"); } },
            { id: "save", label: "保存会话", icon: "save", run: () => void run("保存会话", persistChat) },
            { id: "session-help", label: "会话与资料帮助", icon: "reading", run: () => openHelp("agentSessions") },
            { id: "commands", label: "命令帮助", icon: "command", run: () => setCommandHelp(true) },
          ]} />
          {!(agentOperations.current.owner || objectTaskPreparing.current) ? <button
            className="btn-primary"
            title={!nativeTarget && !agentState.inferenceReady ? "请先完成 Agent 连接" : readingSave.error || readingSave.draftConflict ? "请先处理会话保存问题" : agentBusy || agentState.turnId ? "正在准备或回答" : "Enter 发送，Shift + Enter 换行"}
            disabled={!canSubmitComposer}
            onClick={() => parsedComposerCommand ? setCommandPrepareRequest(value => value + 1) : void send()}
          >
            {parsedComposerCommand ? "准备命令" : "发送"}
          </button> : <button className="btn-primary"
            onClick={() => void run("取消 Agent", () => cancelAgentOperation())}
          >
            停止
          </button>}
        </>} />
        </div>
      </aside>
      {skillImport && skillManagement && <SkillImportDialog key={JSON.stringify([skillManagement.workspaceId, skillImport.kind, skillImport.source])} management={skillManagement} kind={skillImport.kind} initialSource={skillImport.source}
        onClose={() => setSkillImport(undefined)} onSaved={completeSkillImport} />}
      {skillTrash && skillManagement && <SkillTrashDialog management={skillManagement} skill={skillTrash.skill} onClose={() => setSkillTrash(undefined)} />}
      {projectFileEvidence && <Dialog title={`代码来源：${projectFileEvidence.target.relativePath}`} onClose={() => { setProjectFileEvidence(undefined); returnToAnswer(); }}><ProjectFileEvidence value={projectFileEvidence} /><button onClick={() => { setProjectFileEvidence(undefined); returnToAnswer(); }}>返回原回答</button></Dialog>}
      {commandConfiguration && <Dialog restoreFocusRef={questionInput} title={({ model: "模型与思考程度", agent: "执行 Agent", context: "资料范围", directory: "本次工作目录", analysis: "分阶段阅读与分析" })[commandConfiguration]} onClose={() => { if (commandConfiguration !== "analysis" || !contextAnalysisBusy) setCommandConfiguration(undefined); }}>
        {commandConfiguration === "analysis" && <AgentContextAnalysis compact host={host} workspaceId={getWorkspaceIdentity() || ""} value={agentCtx} options={agentOptions} question={prompt} cwd={readingWorkingDirectory()} generation={agentGeneration} disabled={!ready || workspaceChanging.current || agentControl.current || ((agentBusy || Boolean(agentState.turnId)) && !contextAnalysisBusy) || noteAppendBusy || localDeletionBusy} onSavingChange={saving => { contextAnalysisSaving.current = saving; }} onBusyChange={setContextAnalysisBusy} />}
        {(commandConfiguration === "model" || commandConfiguration === "agent") && <div className="agent-command-configuration">
            {!nativeTarget && <label>执行 Agent
              <select aria-label="执行 Agent" value={executionAgent} disabled={agentBusy || Boolean(agentState.turnId) || Boolean(taskActivity.active)} onChange={event => void run("切换执行 Agent", () => chooseExecutionAgent(event.target.value))}>
                <option value="codex">Codex</option><option value="claude-code">Claude Code</option>
              </select>
            </label>}
          <NativeAgentChoice call={call} value={nativeTarget} onChange={setNativeTarget} disabled={agentBusy || Boolean(agentState.turnId) || contextAnalysisBusy} />
          {!nativeTarget && <AgentModelChoice option={agentChoiceOption} value={agentRequestGeneration} defaults={agentGeneration} onChange={changeAgentRequestGeneration}
            disabled={agentBusy || Boolean(agentState.turnId) || contextAnalysisBusy} receipt={messages.filter(message => message.role === "assistant").at(-1)?.generation}
            onRefresh={async () => { await run("刷新可用模型", () => modelDirectoryService.refresh()); }} refreshing={modelDirectoryStatus.loading} refreshProblem={modelDirectoryStatus.problem} />}
          {!nativeTarget && <button disabled={agentBusy || Boolean(agentState.turnId) || contextAnalysisBusy || !agentDisplayedGeneration.model} onClick={() => void run("保存问答默认设置", saveAgentRequestDefaults)}>保存为问答默认</button>}
          <button onClick={() => { setSettingsCategory("diagnostics"); void selectSection("diagnostics"); }}>打开 Agent 连接诊断</button>
        </div>}
        {commandConfiguration === "context" && <AgentContextBar value={agentCtx} onChange={changeAgentContext} options={agentOptions} question={prompt}
          call={call} host={host} disabled={Boolean(objectTask) || agentBusy || Boolean(agentState.turnId)} onPrepared={prepared => { agentPreview.current = prepared; }} />}
        {commandConfiguration === "directory" && <div className="agent-command-configuration">
          <label>本次任务目录<input aria-label="Agent 单次任务工作目录" value={taskWorkingDirectory} disabled={Boolean(objectTask) || agentBusy || Boolean(agentState.turnId)} onChange={event => setTaskWorkingDirectory(event.target.value)} placeholder={readingWorkingDirectory() || "选择目录"} /></label>
          <button disabled={Boolean(objectTask) || agentBusy || Boolean(agentState.turnId)} onClick={() => void open({ directory: true, multiple: false }).then(path => { if (typeof path === "string") setTaskWorkingDirectory(path); }).catch(error => setError(errorText(error)))}>选择目录</button>
          <p>生效目录：{readingWorkingDirectory() || "CLI 未报告工作目录"}</p>
          {readingProviderIdentity(readingStore.session)?.cwd && <p>此历史会话使用保存的目录。要在其他目录执行，请新建对话。</p>}
        </div>}
      </Dialog>}
      {commandHelp && <Dialog title="Agent 命令帮助" restoreFocusRef={questionInput} onClose={() => setCommandHelp(false)}>
        <p>输入 / 筛选命令，↑ ↓ 选择，Enter 准备，Esc 关闭。科研任务准备完成后，确认资料与正文再发送。</p>
        <div className="agent-command-help">{filterCommands(commandRegistry.commands, "", commandContext, settings.agentCommandUsage).map(hit => <div key={hit.command.id}>
          <strong>/{hit.command.name} · {hit.label}</strong><p>{hit.description}</p>{!hit.availability.available && <small>{hit.availability.reason}</small>}
        </div>)}</div>
      </Dialog>}
      {answerSaveTarget && <Suspense fallback={<Dialog title="准备 Zotero 子笔记预览" onClose={closeAnswerSave}><p role="status">正在读取本轮问答…</p></Dialog>}>
        <AgentZoteroWriteDialog key={`${answerSaveTarget.workspaceId}:${answerSaveTarget.sessionId}:${answerSaveTarget.messageId}:${answerSaveTarget.attemptId}`}
          sessionId={answerSaveTarget.sessionId} messageId={answerSaveTarget.messageId} attemptId={answerSaveTarget.attemptId}
          call={answerSaveTarget.call} host={answerSaveTarget.host} onClose={closeAnswerSave}
          onBusyChange={value => {
            if (answerSaveTargetRef.current !== answerSaveTarget) return;
            const completed = answerSaveBusyRef.current && !value;
            answerSaveBusyRef.current = value; setAnswerSaveBusy(value);
            if (completed) void refreshAnswerExports(answerSaveTarget);
          }} />
      </Suspense>}
      {localDeletion && <Dialog title={localDeletion.kind === "note" ? "将工作站笔记移入回收站" : "删除本地阅读会话"} onClose={() => { if (!localDeletionBusy) setLocalDeletion(undefined); }}>
        <p>《{localDeletion.record.title || "本地记录"}》</p>
        <p>{localDeletion.kind === "note" ? "这条工作站笔记会进入本地回收站，可以恢复。Zotero 来源笔记保持原样。" : "这条阅读会话会进入本地回收站，可以恢复。对应的研究笔记默认保留；外部 Agent 会话保持原样。"}</p>
        {localDeletion.kind === "session" && localDeletion.record.noteId && <label><input type="checkbox" checked={localDeletion.deleteNote} disabled={localDeletionBusy} onChange={event => setLocalDeletion({ ...localDeletion, deleteNote: event.target.checked })} />同时将对应工作站笔记移入回收站</label>}
        {localDeletionError && <p className="error" role="alert">{localDeletionError}</p>}
        <div className="toolbar">
          <button disabled={localDeletionBusy} onClick={() => void run("移入本地回收站", confirmLocalDeletion)}>{localDeletionBusy ? "正在处理…" : "确认移入回收站"}</button>
          <button disabled={localDeletionBusy} onClick={() => setLocalDeletion(undefined)}>取消</button>
          <button disabled={localDeletionBusy} onClick={() => void run("重新核对记录", () => requestLocalDeletion(localDeletion.kind, localDeletion.record.id))}>重新核对记录</button>
        </div>
      </Dialog>}
      {localTrashOpen && <LocalTrashDialog key={workspaceInfo?.id || ""} records={localTrash} workspaceId={workspaceInfo?.id || ""}
        disabled={!ready || localDeletionBusy || agentBusy || Boolean(agentState.turnId) || noteAppendBusy || answerSaveBusy}
        call={(op, args) => callInWorkspace(workspaceInfo?.id || "", op, args)} sourceLabel={localTrashSource}
        onRestore={restoreLocalRecord} withPurge={performLocalPurge} onPurged={refreshAfterLocalPurge}
        onClose={() => { if (!localDeletionBusyRef.current) setLocalTrashOpen(false); }} />}
      {noteSyncTarget && <Dialog title="Zotero 笔记协同" onClose={() => void closeNoteSync().catch(error => setError("协同草稿 · " + errorText(error)))}>
        <Suspense fallback={<p role="status">正在读取协同计划…</p>}>
          <NoteSyncPanel
            key={`${noteSyncTarget.workspaceId}:${noteSyncTarget.sessionId}`}
            sessionId={noteSyncTarget.sessionId}
            workspaceId={noteSyncTarget.workspaceId}
            call={noteSyncTarget.call}
            onChanged={() => void refreshSyncNote(noteSyncTarget).catch(error => setError("协同记录刷新 · " + errorText(error)))}
            onClose={() => void closeNoteSync().catch(error => setError("协同草稿 · " + errorText(error)))}
            onLink={href => void closeNoteSync().then(() => {
              if (!noteSyncTargetRef.current && getWorkspaceIdentity() === noteSyncTarget.workspaceId) return link(href);
            }).catch(error => setError("打开协同来源 · " + errorText(error)))}
            registerFlush={flush => {
              if (flush) noteSyncFlush.current = { sessionId: noteSyncTarget.sessionId, workspaceId: noteSyncTarget.workspaceId, flush };
              else if (noteSyncFlush.current?.sessionId === noteSyncTarget.sessionId && noteSyncFlush.current.workspaceId === noteSyncTarget.workspaceId) noteSyncFlush.current = undefined;
            }}
          />
        </Suspense>
      </Dialog>}
      {draftReview && <Dialog title="聊天草稿与恢复副本" onClose={() => { if (!draftResolving) setDraftReview(false); }}>
        {readingSave.draftConflict ? <>
          <p>当前窗口与数据库有不同版本。双方和共同基线已保存在会话中。</p>
          <div className="draft-versions">
            <label>当前窗口<textarea aria-label="当前窗口草稿" value={readingSave.draftConflict.local.draft ?? ""} readOnly /></label>
            <label>已保存版本<textarea aria-label="已保存草稿" value={readingSave.draftConflict.remote.draft ?? ""} readOnly /></label>
          </div>
          {readingSave.draftConflict.fields.some(field => field !== "draft") && <p>资料范围或阅读位置也有差异。保留当前窗口和合并输入会采用当前窗口的资料范围；采用已保存版本会恢复它的范围。</p>}
          <label>合并后的输入<textarea aria-label="合并聊天草稿" value={draftMerge} onChange={event => setDraftMerge(event.target.value)} disabled={draftResolving} rows={5} /></label>
          <div className="toolbar">
            <button disabled={draftResolving} onClick={() => void run("保留当前窗口草稿", () => resolveChatDraft("local"))}>保留当前窗口</button>
            <button disabled={draftResolving} onClick={() => void run("采用已保存草稿", () => resolveChatDraft("incoming"))}>采用已保存版本</button>
            <button disabled={draftResolving} onClick={() => void run("保存合并草稿", () => resolveChatDraft("merge"))}>保存合并输入</button>
            <button disabled={draftResolving} onClick={() => void run("刷新草稿冲突", reviewChatDraft)}>重新核对</button>
          </div>
        </> : <p>本地数据库中的当前输入已保存。不同窗口留下的待保存副本可以分别恢复。</p>}
        {readingSave.draftBackups?.map(value => <div key={`${value.packetId}:${value.version}`}>
          <p>{new Date(value.savedAt).toLocaleString("zh-CN", { timeZone: "Asia/Shanghai", hour12: false })} · {String(value.fields.draft || "阅读位置副本").slice(0, 200)}</p>
          <button disabled={draftResolving} onClick={() => void run("恢复输入副本", () => restoreChatDraftBackup(value))}>恢复这份副本</button>
        </div>)}
        {readingSave.backupWarning && <p role="status">{readingSave.backupWarning}</p>}
      </Dialog>}
      {noteReview && <Dialog title="笔记文件与本地保存" onClose={() => { if (!projectionResolving) setNoteReview(undefined); }}>
        <p>{noteReview.message || noteReview.current?.readError || noteReview.detail?.message || (noteReview.status === "saved" ? "数据库与文件中的当前版本已对齐。" : "数据库内容已经保存，Markdown 文件副本需要处理。")}</p>
        {noteReview.request && <p role="status">前一次处理结果仍待确认。重试会使用同一选择；刷新状态后可以核对新版本。</p>}
        {noteReview.status === "conflict" && <>
          <div className="draft-versions">
            <label>文件中的修改<textarea aria-label="Markdown文件修改" value={noteReview.current?.fileContent ?? "文件内容暂时无法读取"} readOnly /></label>
            <label>数据库中的内容<textarea aria-label="数据库笔记内容" value={noteReview.current?.databaseContent ?? noteReview.note?.content ?? ""} readOnly /></label>
          </div>
          <p>处理前会分别保留文件原文和数据库版本。新的文件修改或数据库修订会要求重新核对。</p>
          <label>人工合并<textarea aria-label="合并笔记文件内容" value={projectionMerge} onChange={event => setProjectionMerge(event.target.value)} disabled={projectionResolving || Boolean(noteReview.request)} rows={6} /></label>
          <div className="toolbar">
            <button disabled={projectionResolving || Boolean(noteReview.request) || typeof noteReview.current?.fileContent !== "string"} onClick={() => void run("保留文件修改", () => repairNoteFile("file"))}>保留文件修改</button>
            <button disabled={projectionResolving || Boolean(noteReview.request)} onClick={() => void run("采用数据库笔记", () => repairNoteFile("database"))}>采用数据库版本</button>
            <button disabled={projectionResolving || Boolean(noteReview.request)} onClick={() => void run("保存人工合并", () => repairNoteFile("merge"))}>保存合并内容</button>
          </div>
        </>}
        {Boolean(noteReview.detail?.resolutionHistory?.length) && <details><summary>处理记录 ({noteReview.detail.resolutionHistory.length})</summary>{noteReview.detail.resolutionHistory.map((operation: Row) => <p key={operation.operationId}>{new Date(operation.completedAt || operation.createdAt || operation.lastAttemptAt).toLocaleString("zh-CN", { timeZone: "Asia/Shanghai", hour12: false })} · {({ file: "保留文件", database: "采用数据库", merge: "人工合并" } as Record<string, string>)[operation.choice] || "处理记录"} · {operation.status === "completed" ? "文件保存完成" : operation.status === "superseded" ? "已有后续版本" : "文件待修复"}</p>)}</details>}
        <div className="toolbar"><button disabled={projectionResolving} onClick={() => void run("重试笔记文件保存", () => repairNoteFile())}>{noteReview.request ? "重试同一处理" : "重新核对或重试"}</button><button disabled={projectionResolving} onClick={() => void run("刷新文件状态", reviewNoteFiles)}>刷新状态</button></div>
      </Dialog>}
      {pickerRequest && (
        <AttachmentPicker
          key={pickerRequest.id}
          request={pickerRequest}
          paperTitle={(() => {
            const paper = [...papers, ...tabs.map((t) => t.paper)].find(
              (row) => row?.id === pickerRequest.paperId,
            );
            return paper ? paperTitle(paper) : undefined;
          })()}
        />
      )}
      {paperPreview && (
        <Dialog title="论文详情" onClose={() => setPaperPreview(undefined)}>
          <h3>{paperTitle(paperPreview)}</h3>
          <p className="source-line">
            {paperPreview.year} · {paperPreview.doi}
          </p>
          <p>{paperPreview.abstract || "此来源尚未提供摘要。"}</p>
          <div className="toolbar">
            <button
              onClick={() => {
                setPaperPreview(undefined);
                void openPaper(paperPreview);
              }}
            >
              查看文献详情
            </button>
            <button
              onClick={() =>
                void run("加入阅读清单", async () => {
                  await call("triage.set", {
                    paperId: paperPreview.id,
                    status: "To Read",
                  });
                  flash("已加入工作站阅读清单");
                })
              }
            >
              加入阅读清单
            </button>
            {paperPreview.doi && (
              <button
                onClick={() =>
                  void openUrl(
                    "https://doi.org/" +
                      paperPreview.doi.replace(/^https?:\/\/doi.org\//, ""),
                  )
                }
              >
                打开来源页面
              </button>
            )}
            <button
              onClick={() => {
                seedGraph(paperPreview);
                setPaperPreview(undefined);
              }}
            >
              查看引用
            </button>
          </div>
        </Dialog>
      )}
      {exportPreview && (
        <Dialog
          title="汇报预览与导出"
          onClose={() => setExportPreview(undefined)}
        >
          <p className="source-line">
            {exportPreview.title}
            {exportPreview.doi ? " · DOI " + exportPreview.doi : ""}
          </p>
          <div className="report-preview">
            <Markdown text={exportPreview.content} onLink={link} />
          </div>
          <p className="muted">
            导出保留文字、公式原文和来源备注。请在预览中核对事实与引用。
          </p>
          <div className="toolbar">
            <button
              disabled={Boolean(busy)}
              onClick={() =>
                void run("生成可编辑 PPTX", async () =>
                  exportBytes(
                    "journal-club.pptx",
                    await journalClubDeck(
                      exportPreview.content,
                      exportPreview.title,
                      exportPreview.doi,
                    ),
                  ),
                )
              }
            >
              导出可编辑 PPTX
            </button>
            <button
              disabled={Boolean(busy)}
              onClick={() =>
                void exportBytes(
                  "research-report.md",
                  new TextEncoder().encode(exportPreview.content),
                )
              }
            >
              导出 Markdown
            </button>
          </div>
        </Dialog>
      )}
      {bottomPanelVisible && (
        <footer>
          <StatusIndicator
            status={busy || runningSkillId ? "loading" : "idle"}
            label={busy || (runningSkillId ? "Skill 执行中" : "没有后台操作")}
          />
          <span>{noteDirty ? "笔记待保存" : ""}</span>
          <button
            onClick={() => {
              setSettingsCategory("diagnostics");
              void selectSection("diagnostics");
            }}
          >
            查看诊断
          </button>
          <button onClick={() => setBottomPanelVisible(false)}>收起</button>
        </footer>
      )}
      {palette && <CommandPalette query={commandQuery} onQuery={setCommandQuery} items={commandResults} onClose={() => setPalette(false)}
        headerActions={[{ id: "app.open-pdf", label: "打开 PDF · Ctrl O", action: () => choosePdf() },
          ...(closedTabs.length ? [{ id: "app.reopen-tab", label: "重新打开关闭的标签 · Ctrl Shift T", action: () => { activate(closedTabs[0]); setClosedTabs(previous => previous.slice(1)); } }] : [])]} />}
      {paperMenu && (
        <ContextMenu
          x={paperMenu.x}
          y={paperMenu.y}
          onClose={() => setPaperMenu(undefined)}
          actions={[
            {
              id: "read",
              label: "打开 PDF",
              icon: "reading",
              run: () => void openPaper(paperMenu.paper),
            },
            {
              id: "ask",
              label: "询问论文",
              icon: "agent",
              run: () => {
                setSelected(paperMenu.paper);
                void compare([paperMenu.paper.id]);
              },
            },
            {
              id: "note",
              label: "论文笔记",
              icon: "notes",
              run: () => void openNote(paperMenu.paper),
            },
            {
              id: "reading-list",
              label: "加入阅读清单",
              icon: "plus",
              run: () =>
                void run("加入阅读清单", async () => {
                  await call("triage.set", {
                    paperId: paperMenu.paper.id,
                    status: "To Read",
                  });
                  flash("已加入工作站阅读清单");
                }),
            },
            {
              id: "evidence",
              label: "提取证据",
              icon: "matrix",
              run: () => {
                setChecked([paperMenu.paper.id]);
                void selectSection("evidence");
              },
            },
            {
              id: "graph",
              label: "查看引用",
              icon: "graph",
              run: () => {
                setSelected(paperMenu.paper);
                seedGraph(paperMenu.paper);
              },
            },
          ]}
        />
      )}
    </div>
  );
}
