import { useEffect, useMemo, useRef, useState } from "react";
import type { Core as CytoscapeCore, ElementDefinition, EventObject, LayoutOptions } from "cytoscape";
import { call as coreCall, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { appearanceScheme } from "../../shared/appearance";
import { Button, Dialog, EmptyState, ErrorState, Tabs } from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import HelpTip from "../../shared/ui/HelpTip";
import AgentObjectReview from "../agents/AgentObjectReview";
import { graphDraftMatches, researchAgentTask, researchArtifactTask } from "../agents/research-agent-tasks";
import CitationContexts from "../citations/CitationContexts";
import { classificationLabel } from "../citations/citation-analysis.ts";
import {
  assignTopicSlots,
  axisLabels,
  batches,
  computeRelations,
  defaultView,
  emptyGraph,
  forceIterations,
  fromExpand,
  fromSimilar,
  GRAPH_LIMIT,
  LABEL_FONT,
  LABEL_MIN,
  arcDistance,
  inLibrary,
  labelState,
  layoutBox,
  layoutPlan,
  mergeGraph,
  nodeStatus,
  normalizeView,
  relatedTo,
  relationLabels,
  savePayload,
  selectShown,
  timelineColumns,
  timelinePositions,
  topicColor,
  topicLegend,
  topicPalette,
  type DrawnEdge,
  type EdgeKind,
  type GraphData,
  type GraphNode,
  type GraphView,
  type LayoutPlan,
  type RelationInfo,
  type RelationKind,
} from "./graph-model.ts";
import type { CoreCall, PaperBrief } from "./types.ts";
import "./research.css";

type Props = {
  host: WorkbenchHost;
  /** Appearance selects only the fixed light/dark scientific palette. */
  theme?: string;
  /** A paper to start from or to add. A new `token` applies the seed again. */
  seed?: { paperId?: string; doi?: string; openalexId?: string; token?: string | number };
  /** A saved view to open. A new `token` opens it again. */
  openGraph?: { id: string; token?: string | number };
  /** Called after a view was saved or deleted, so the shell can refresh its own list. */
  onSavedGraphsChange?: () => void;
  /** Papers the shell lists, for titles and for choosing a citing paper. */
  papers?: PaperBrief[];
  /** Papers ticked in the library list; they can be added to the graph. */
  checkedPaperIds?: string[];
  /** Core access; defaults to the desktop bridge. */
  call?: CoreCall;
  externalNavigation?: boolean;
};

type Hover = { x: number; y: number; title: string; lines: string[] };

/** Fits the graph into the canvas without blowing a handful of papers up to fill it. */
function fitView(cy: CytoscapeCore, padding: number) {
  cy.fit(undefined, padding);
  if (cy.zoom() > 1.2) {
    cy.zoom(1.2);
    cy.center();
  }
}
/** "可用 · 12", "数据不足 · 已知 1", "数据不足": an unknown count is never shown as zero. */
function statusText(entry: RelationInfo): string {
  if (entry.status === "available") return `${STATUS_TEXT.available} · ${entry.count}`;
  if (entry.status === "insufficient-data" && entry.count > 0) return `${STATUS_TEXT[entry.status]} · 已知 ${entry.count}`;
  return STATUS_TEXT[entry.status];
}

const EDGE_LABELS: Record<EdgeKind, string> = {
  citation: "引用",
  "co-citation": "共被引",
  coupling: "文献耦合",
  similar: "相似论文",
  authors: "共同作者",
};
/** Relations drawn as lines between two papers, in the order of their switches. */
const DERIVED: Array<[RelationKind, EdgeKind, string]> = [
  ["co-citation", "co-citation", "共被引"],
  ["coupling", "coupling", "文献耦合"],
  ["similar", "similar", "相似论文"],
  ["authors", "authors", "关联作者"],
];
const STATUS_TEXT: Record<RelationInfo["status"], string> = {
  available: "可用",
  empty: "未发现",
  "insufficient-data": "数据不足",
};
const LAYOUTS: Array<[GraphView["layout"], string]> = [
  ["auto", "自动"],
  ["timeline", "时间线"],
  ["force", "力导向"],
  ["concentric", "同心圆"],
  ["grid", "网格"],
];

function shortLabel(node: Row): string {
  const title = String(node.title || node.id);
  // The complete title remains available in the hover card and paper details.
  return (title.length > 24 ? title.slice(0, 24).trimEnd() + "…" : title) + (node.year ? "\n" + node.year : "");
}
function layoutOptions(plan: LayoutPlan, nodeCount: number, canvas: { width: number; height: number }): LayoutOptions {
  // Force and concentric layouts are spread over the shape of the canvas.
  const boundingBox = layoutBox(nodeCount, canvas.width, canvas.height);
  switch (plan.name) {
    case "grid":
      return {
        name: "grid",
        cols: Math.ceil(Math.sqrt(nodeCount)),
        avoidOverlap: true,
        nodeDimensionsIncludeLabels: true,
        spacingFactor: 1,
        condense: true,
        padding: 32,
      } as LayoutOptions;
    case "concentric":
      return {
        name: "concentric",
        animate: false,
        boundingBox,
        padding: 40,
        minNodeSpacing: 34,
        concentric: (node: { degree: () => number }) => node.degree(),
        levelWidth: () => 2,
      } as unknown as LayoutOptions;
    case "cose":
      return {
        name: "cose",
        animate: false,
        boundingBox,
        padding: 48,
        nodeDimensionsIncludeLabels: true,
        nodeRepulsion: () => 18000,
        idealEdgeLength: () => 150,
        componentSpacing: 100,
        numIter: forceIterations(nodeCount),
      } as unknown as LayoutOptions;
    default:
      return { name: "preset" };
  }
}
type Tokens = { surface: string; ink: string; line: string; node: string; hover: string };
/** The canvas cannot use CSS variables, so the design tokens are read once per build. */
function tokensOf(element: HTMLElement, dark: boolean): Tokens {
  const css = getComputedStyle(element);
  const token = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
  return {
    surface: token("--panel-subtle", dark ? "#20232a" : "#fafbfc"),
    ink: token("--text", dark ? "#e3e6ec" : "#24272e"),
    // Lines and unclassed nodes are marks: they keep 3:1 against the surface.
    line: token("--subtle", dark ? "#8c97a8" : "#66707e"),
    node: token("--muted", dark ? "#a0a9b8" : "#606976"),
    hover: token("--focus", dark ? "#93b8f4" : "#587ab4"),
  };
}
function styles({ surface, ink, line, hover }: Tokens) {
  return [
    {
      selector: "node",
      style: {
        label: "data(shortLabel)",
        "font-size": LABEL_FONT,
        "min-zoomed-font-size": LABEL_MIN,
        "text-wrap": "wrap",
        "text-max-width": "104px",
        "text-overflow-wrap": "anywhere",
        "text-valign": "bottom",
        "text-margin-y": 4,
        "text-background-color": surface,
        "text-background-opacity": 0.85,
        "text-background-padding": "3px",
        "background-color": "data(color)",
        // A ring in the surface colour keeps overlapping nodes apart.
        "border-width": 2,
        "border-color": surface,
        color: ink,
        width: 22,
        height: 22,
      },
    },
    // Candidates that are not in Zotero differ by shape, not by colour.
    { selector: "node.candidate", style: { shape: "diamond", width: 24, height: 24 } },
    { selector: "node.focus", style: { width: 30, height: 30, "border-width": 3, "border-color": ink } },
    { selector: "node.hovered", style: { "border-width": 3, "border-color": hover } },
    {
      selector: "edge",
      style: { width: "data(width)", "line-color": line, "line-opacity": 0.85, "curve-style": "bezier", "target-arrow-shape": "none" },
    },
    { selector: "edge.citation", style: { "target-arrow-shape": "triangle", "target-arrow-color": line } },
    // Derived relations recede behind the citations they were computed from.
    { selector: "edge.co-citation", style: { "line-style": "dashed", "line-dash-pattern": [7, 4], "line-opacity": 0.6 } },
    { selector: "edge.coupling", style: { "line-style": "dotted", "line-opacity": 0.6 } },
    { selector: "edge.similar", style: { "line-style": "dashed", "line-dash-pattern": [12, 3, 2, 3], "line-opacity": 0.6 } },
    { selector: "edge.authors", style: { "curve-style": "haystack", "line-opacity": 0.6 } },
    // The timeline is an arc diagram: every edge bows away from the row of papers.
    { selector: "edge.arc", style: { "curve-style": "unbundled-bezier", "control-point-distances": "data(arc)", "control-point-weights": 0.5 } },
    {
      // A person's verdict on a citation is written on the edge; nothing else is labelled.
      selector: "edge.classified",
      style: {
        label: "data(label)",
        "font-size": 11,
        color: ink,
        "text-background-color": surface,
        "text-background-opacity": 0.9,
        "text-background-padding": "2px",
        "line-color": ink,
        "line-opacity": 1,
        "target-arrow-color": ink,
      },
    },
    { selector: "edge.hovered", style: { "line-color": hover, "target-arrow-color": hover, "line-opacity": 1, "z-index": 9 } },
  ];
}

/**
 * The research graph. Citations, co-citation, coupling, similar works, shared authors,
 * topic groups and a timeline are all derived from data that was actually fetched; a
 * relation without data is listed as "数据不足" and cannot be switched on.
 */
export default function ResearchGraph({
  host,
  theme,
  seed,
  openGraph,
  onSavedGraphsChange,
  papers = [],
  checkedPaperIds = [],
  call = coreCall,
  externalNavigation = false,
}: Props) {
  const [data, setData] = useState<GraphData>(emptyGraph);
  const [view, setView] = useState<GraphView>(defaultView);
  const [focus, setFocus] = useState("");
  const [input, setInput] = useState("");
  const [direction, setDirection] = useState<"both" | "references" | "citing">("both");
  const [limit, setLimit] = useState(12);
  const [saved, setSaved] = useState<Row[]>([]);
  const [savedId, setSavedId] = useState("");
  const [agentGraph, setAgentGraph] = useState<Row>();
  const [agentSaving, setAgentSaving] = useState(false);
  const [, setGraphPositionRevision] = useState(0);
  const [name, setName] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [page, setPage] = useState("graph"), [settingsOpen, setSettingsOpen] = useState(false);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notes, setNotes] = useState<string[]>([]);
  const [layoutNote, setLayoutNote] = useState("");
  const [layoutToken, setLayoutToken] = useState(0);
  const [hover, setHover] = useState<Hover>();
  const mount = useRef<HTMLDivElement>(null);
  const cyRef = useRef<CytoscapeCore | null>(null);
  const positions = useRef<Record<string, { x: number; y: number }>>({});
  const dataRef = useRef(data);
  dataRef.current = data;
  /** The layout choice and set of papers whose computed result `positions` holds. */
  const applied = useRef("");
  /**
   * The user arranged the papers (dragged one, or opened a saved view). Their arrangement
   * is then kept: new papers are put beside it instead of rearranging everything.
   */
  const pinned = useRef(false);
  /** Axis labels and the tag of the focused paper, drawn over the canvas. */
  const overlay = useRef<HTMLDivElement>(null);
  const syncOverlay = useRef<() => void>(() => {});
  const focusRef = useRef(focus);
  focusRef.current = focus;
  const alive = useRef(true);
  const [scheme, setScheme] = useState(() => appearanceScheme(theme));
  const dark = scheme === "dark";
  useEffect(() => {
    const root = document.documentElement;
    const update = () => setScheme(root.dataset.scheme === "light" || root.dataset.scheme === "dark" ? root.dataset.scheme : appearanceScheme(theme));
    update();
    const observer = new MutationObserver(update);
    observer.observe(root, { attributes: true, attributeFilter: ["data-scheme"] });
    return () => observer.disconnect();
  }, [theme]);

  const relations = useMemo(
    () => computeRelations(data, { focus: focus || undefined, minShared: view.minShared }),
    [data, focus, view.minShared],
  );
  const slots = useMemo(
    () => assignTopicSlots(relations.topics, view.topicSlots),
    [relations.topics, view.topicSlots],
  );
  useEffect(() => {
    // Remember the assignment so a topic keeps its colour as the graph changes.
    if (JSON.stringify(slots) !== JSON.stringify(view.topicSlots))
      setView((current) => ({ ...current, topicSlots: slots }));
  }, [slots, view.topicSlots]);
  const shown = useMemo(
    () => selectShown(data, relations, view, focus || undefined),
    [data, relations, view, focus],
  );
  const shownIds = useMemo(() => new Set(shown.nodes.map((node) => node.id)), [shown.nodes]);
  const focusNode = data.nodes.find((node) => node.id === focus);
  const legend = view.colorBy === "topic" ? topicLegend(relations.topics, slots, dark ? "dark" : "light", shownIds) : [];

  /* ---------------------------------------------------------------------- loading */

  async function run(label: string, action: () => Promise<void>) {
    if (agentSaving) return;
    setBusy(label);
    setError("");
    try {
      await action();
    } catch (failure) {
      if (alive.current) setError(`${label}：${errorText(failure)}`);
    } finally {
      if (alive.current) setBusy("");
    }
  }
  /** Adds fetched data, then asks Core for every stored fact and edge among the nodes. */
  async function absorb(added: Partial<GraphData>, messages: string[] = []) {
    let merged = mergeGraph(dataRef.current, added);
    const lines = [...messages];
    if (merged.dropped.nodes || merged.dropped.edges)
      lines.push(
        `图谱最多容纳 ${GRAPH_LIMIT.nodes} 个节点和 ${GRAPH_LIMIT.edges} 条引用关系；本次有 ${merged.dropped.nodes} 个节点、${merged.dropped.edges} 条关系没有加入。`,
      );
    if (merged.data.nodes.length) {
      const facts = await call("graph.facts", { paperIds: merged.data.nodes.map((node) => node.id) });
      merged = mergeGraph(merged.data, { works: facts.works || {}, edges: facts.edges || [] });
    }
    if (!alive.current) return;
    dataRef.current = merged.data;
    setData(merged.data);
    setNotes(lines);
  }
  async function expand(target: { paperId?: string; doi?: string; openalexId?: string }) {
    await run("取得引用关系", async () => {
      const result = await call("graph.expand", { ...target, limit, direction });
      const messages: string[] = [];
      for (const failure of (result.failures || []) as Row[])
        messages.push(
          `${failure.direction === "citing" ? "施引文献" : failure.direction === "references" ? "参考文献" : "一篇相关论文"}没有取得：${failure.error}。这不代表没有引用关系。`,
        );
      if (result.truncated?.references)
        messages.push(`参考文献共 ${result.totalReferences} 篇，已取回被引最多的 ${result.referencesShown} 篇。`);
      if (result.truncated?.citing)
        messages.push(`施引文献共 ${result.totalCiting} 篇，已取回 ${result.citingShown} 篇。`);
      await absorb(fromExpand(result), messages);
      // OpenAlex may know the paper under an id that merges into another stored paper.
      if (alive.current && result.center)
        setFocus((current) => (current && dataRef.current.nodes.some((node) => node.id === current) ? current : String(result.center)));
    });
  }
  async function similar(node: GraphNode) {
    await run("查找相似论文", async () => {
      const result = await call("graph.similar", { paperId: node.id, limit: 10 });
      await absorb(
        fromSimilar(result),
        result.status === "insufficient-data"
          ? [String(result.reason || "OpenAlex 没有为这篇论文提供相关作品列表。")]
          : [String(result.notice || "")],
      );
    });
  }
  async function byAuthor(author: Row) {
    await run("取得作者的其他作品", async () => {
      const result = await call("graph.author", { authorId: author.id, limit: 10 });
      await absorb({ nodes: result.nodes || [], edges: result.edges || [], works: result.works || {} }, [
        `${result.author?.name || author.name}：OpenAlex 记录了 ${result.total ?? "未知数量的"} 篇作品，已取回最近的 ${result.shown} 篇。`,
      ]);
    });
  }
  async function addChecked() {
    await run("加入已勾选的文献", async () => {
      const known = new Set(dataRef.current.nodes.map((node) => node.id));
      const nodes: GraphNode[] = [];
      for (const id of [...new Set(checkedPaperIds)].filter((id) => id && !known.has(id))) {
        const listed = papers.find((paper) => paper.id === id);
        nodes.push((listed || (await call("paper.get", { paperId: id }))) as GraphNode);
      }
      const before = Object.keys(dataRef.current.works).length;
      await absorb({ nodes });
      const without = dataRef.current.nodes.filter((node) => !dataRef.current.works[node.id]).length;
      if (alive.current && without)
        setNotes((current) => [
          ...current,
          `${without} 篇文献还没有取得 OpenAlex 的引用数据（已有 ${before} 篇）。在节点详情中“展开引用”后，才能计算它们的共被引、耦合、相似与主题关系。`,
        ]);
    });
  }
  async function loadSaved() {
    const list = await call("graph.list");
    if (alive.current) setSaved((list?.items || []) as Row[]);
  }
  async function openSaved(id: string) {
    await run("打开已保存的视图", async () => {
      const graph = await call("graph.get", { id });
      setAgentGraph(graph);
      positions.current = {};
      applied.current = "";
      pinned.current = ((graph.nodes || []) as Row[]).some((node) => node.position);
      dataRef.current = emptyGraph();
      const restored = normalizeView(graph.view);
      // Views saved before filters were stored only carried the lower year bound.
      if (!graph.view && Number.isInteger(graph.yearFrom)) restored.yearFrom = graph.yearFrom;
      setView(restored);
      setSavedId(String(graph.id));
      setName(String(graph.name || ""));
      setFocus(String(graph.nodes?.[0]?.id || ""));
      await absorb({ nodes: graph.nodes || [], edges: graph.edges || [] });
    });
  }
  async function save(asNew: boolean) {
    await run("保存视图", async () => {
      const current = dataRef.current;
      if (!current.nodes.length) throw new Error("图中还没有论文。");
      const live: Record<string, { x: number; y: number }> = { ...positions.current };
      if (view.layout !== "timeline")
        cyRef.current?.nodes().forEach((node) => {
          live[node.id()] = { ...node.position() };
        });
      const title = name.trim() || String(focusNode?.title || "研究关系图").slice(0, 80);
      const result = await call("graph.save", savePayload(title, current, live, view, asNew ? undefined : savedId || undefined));
      setAgentGraph(result);
      setSavedId(String(result.id));
      setName(String(result.name));
      await loadSaved();
      onSavedGraphsChange?.();
      host.notice("图谱、节点位置与当前的筛选设置已保存。");
    });
  }
  async function discussGraph(update: boolean) {
    await run("打开图谱 Agent", async () => {
      const current = dataRef.current;
      if (!current.nodes.length) throw Error("请先将文献加入图谱。");
      if (!update) {
        await host.openAgentTask(researchArtifactTask(getWorkspaceIdentity() || "", { module: "research", objectId: savedId || "research-graph" }, "研究关系图 · 分析与解释", { data: current, view, focus, name }, "讨论当前图谱的引用、共被引、文献耦合、相关作品、共同作者和研究主题。关系依据来自实际已获取数据，未知数据保持未知。建议新增节点时说明身份依据，引用关系只能来自已核验来源；图谱修改另经审核。", { scope: { kind: "papers", items: current.nodes.map(node => node.id) } }));
        return;
      }
      if (!savedId) throw Error("请先保存当前图谱，再生成可审核的节点与关系建议。");
      const graph = await call("graph.get", { id: savedId });
      const live: Record<string, { x: number; y: number }> = { ...positions.current };
      if (view.layout !== "timeline") cyRef.current?.nodes().forEach(node => { live[node.id()] = { ...node.position() }; });
      const draft = savePayload(name.trim() || graph.name, current, live, view, savedId);
      if (!graphDraftMatches(draft, { ...graph, view: normalizeView(graph.view) })) throw Error("当前图谱含未保存的修改。请先保存节点、位置和视图，再使用 Agent 生成修改建议。");
      setAgentGraph(graph);
      await host.openAgentTask(researchAgentTask({
        workspaceId: getWorkspaceIdentity() || "", origin: { module: "research", objectId: savedId }, title: `修改研究关系图 · ${graph.name}`, intent: "update", sourceVersion: JSON.stringify([graph.updatedAt, graph.configFingerprint]),
        parser: "research-graph", target: { kind: "research-graph", mode: "update", id: savedId, expectedUpdatedAt: graph.updatedAt, expectedFingerprint: graph.configFingerprint },
        instructions: "与用户讨论需要保留或调整的节点与引用关系。准备审核时只返回 JSON：{\"kind\":\"research-graph\",\"mode\":\"update\",\"after\":{\"nodes\":[{\"id\":\"已有文献ID\",\"position\":{\"x\":0,\"y\":0}}],\"edges\":[{\"source\":\"已有文献ID\",\"target\":\"已有文献ID\"}]},\"explanation\":\"中文说明\"}。after 为完整节点及引用边列表；position 可省略。只使用当前图或工作站已缓存的真实文献ID；引用边必须有已核验引用来源。禁止写标题、DOI、年份、kind、basis、classification、名称或视图设置，禁止自环及虚构关系。保存必须经过用户差异审核。",
        contextRecord: { graph, knownPapers: current.nodes, knownCitationEdges: current.edges },
      }));
    });
  }
  async function removeSaved() {
    await run("删除已保存的视图", async () => {
      await call("graph.delete", { id: savedId, confirmed: true });
      setSavedId("");
      setConfirmDelete(false);
      await loadSaved();
      onSavedGraphsChange?.();
      host.notice("已删除保存的视图；论文与引用关系保留。");
    });
  }
  async function toRead(node: GraphNode) {
    await run("加入待阅读", async () => {
      await call("triage.set", { paperId: node.id, status: "To Read" });
      const next = { ...dataRef.current, nodes: dataRef.current.nodes.map((entry) => (entry.id === node.id ? { ...entry, status: "To Read" } : entry)) };
      dataRef.current = next;
      setData(next);
      host.notice("已加入工作站的待阅读清单（没有改动 Zotero）。");
    });
  }
  function startFromInput() {
    const text = input.trim();
    if (!text) return;
    const openalex = /^(https?:\/\/openalex\.org\/)?W\d+$/i.test(text);
    void expand(openalex ? { openalexId: text } : { doi: text });
  }

  useEffect(() => {
    alive.current = true;
    void loadSaved().catch(() => undefined);
    const owner = getWorkspaceIdentity();
    const changed = (event: Event) => { const detail = (event as CustomEvent).detail; if (detail?.workspaceId === owner && owner === getWorkspaceIdentity() && detail.kind === "research-graph") void loadSaved().then(() => onSavedGraphsChange?.()).catch(failure => { if (alive.current) setError(errorText(failure)); }); };
    window.addEventListener("rwb-business-artifact-saved", changed);
    return () => {
      alive.current = false;
      window.removeEventListener("rwb-business-artifact-saved", changed);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  /**
   * Starts from a paper the workbench already has. The paper is put on the canvas first,
   * so its details and the citation analysis are available even when it has no DOI or
   * OpenAlex cannot be reached; its citations are then fetched.
   */
  async function startFromPaper(paperId: string) {
    let known = dataRef.current.nodes.some((node) => node.id === paperId);
    if (!known)
      await run("读取论文", async () => {
        const listed = papers.find((paper) => paper.id === paperId);
        const paper = (listed || (await call("paper.get", { paperId }))) as GraphNode;
        await absorb({ nodes: [paper] });
        known = true;
      });
    if (!alive.current || !known) return;
    setFocus(paperId);
    // By its id alone: Core then asks OpenAlex for the record this paper is known by.
    await expand({ paperId });
  }
  useEffect(() => {
    if (!seed || (!seed.paperId && !seed.doi && !seed.openalexId)) return;
    setInput(seed.doi || seed.openalexId || "");
    if (seed.paperId) void startFromPaper(seed.paperId);
    else void expand({ doi: seed.doi, openalexId: seed.openalexId });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [seed?.paperId, seed?.doi, seed?.openalexId, seed?.token]);
  useEffect(() => {
    if (openGraph?.id) void openSaved(openGraph.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openGraph?.id, openGraph?.token]);

  /* ----------------------------------------------------------------------- canvas */

  const elementsKey = useMemo(
    () =>
      JSON.stringify([
        shown.nodes.map((node) => node.id),
        shown.edges.map((edge) => edge.id + (edge.data?.classification || "")),
        view.layout,
        view.colorBy,
        slots,
        // Which paper belongs to which topic only matters while topics are coloured.
        view.colorBy === "topic" ? relations.topics.map((topic) => [topic.id, topic.nodes]) : [],
        dark,
        layoutToken,
      ]),
    [shown, view.layout, view.colorBy, slots, relations.topics, dark, layoutToken],
  );
  const shownRef = useRef(shown);
  shownRef.current = shown;
  const relationsRef = useRef(relations);
  relationsRef.current = relations;

  useEffect(() => {
    const current = shownRef.current;
    if (!mount.current || !current.nodes.length) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let cleanup = () => {};
    void import("cytoscape")
      .then(({ default: cytoscape }) => {
        if (disposed || !mount.current) return;
        const timeline = view.layout === "timeline";
        const byYear = timeline ? timelinePositions(current.nodes) : {};
        // A layout computed for this choice and these papers is kept: switching relations on
        // and off must not rearrange them. New papers get a new layout, unless the user
        // arranged the graph by hand.
        const layoutKey = `${view.layout}:${layoutToken}:${current.nodes.map((node) => node.id).join("|")}`;
        const keep = pinned.current || applied.current === layoutKey;
        const place = (node: GraphNode) =>
          timeline
            ? byYear[node.id]
            : keep
              ? (positions.current[node.id] ?? (node.position as { x: number; y: number } | undefined))
              : undefined;
        const placed = current.nodes.map(place).filter(Boolean) as Array<{ x: number; y: number }>;
        const plan: LayoutPlan =
          !timeline && keep && placed.length
            ? { name: "preset" }
            : layoutPlan(current.nodes.length, current.edges.length, view, placed.length > 0);
        // New nodes of a graph that already has a layout go to the right of it.
        const right = placed.length ? Math.max(...placed.map((p) => p.x)) + 180 : 0;
        const top = placed.length ? Math.min(...placed.map((p) => p.y)) : 0;
        let extra = 0;
        const tokens = tokensOf(mount.current, dark);
        const fill = (node: GraphNode) =>
          view.colorBy === "topic" ? topicColor(node.id, relations.topics, slots, dark ? "dark" : "light") : tokens.node;
        const nodes: ElementDefinition[] = current.nodes.map((node) => {
          let position = place(node);
          if (!position && plan.name === "preset") {
            position = { x: right + (extra % 4) * 180, y: top + Math.floor(extra / 4) * 120 };
            extra += 1;
          }
          return {
            group: "nodes",
            data: { id: node.id, shortLabel: shortLabel(node), color: fill(node) },
            position: position ? { ...position } : undefined,
            classes: inLibrary(node) ? "library" : "candidate",
          };
        });
        const edges: ElementDefinition[] = current.edges.map((edge) => {
          const classification = edge.kind === "citation" ? edge.data?.classification : undefined;
          const from = byYear[edge.source];
          const to = byYear[edge.target];
          return {
            group: "edges",
            data: {
              id: edge.id,
              source: edge.source,
              target: edge.target,
              width: classification ? 2.5 : edge.kind === "citation" ? 1.5 : 1 + Math.min(edge.weight, 5) * 0.4,
              label: classification ? classificationLabel(classification) : "",
              arc: timeline && from && to ? arcDistance(from, to, edge.kind === "citation" ? "over" : "under") : 0,
            },
            classes: [edge.kind, classification ? "classified" : "", timeline ? "arc" : ""].filter(Boolean).join(" "),
          };
        });
        // On the timeline a paper's place is its year: papers cannot be dragged off it.
        const cy = cytoscape({ container: mount.current, elements: [], style: styles(tokens) as never, minZoom: 0.15, maxZoom: 4, autoungrabify: timeline });
        cyRef.current = cy;
        const padding = current.nodes.length <= 20 ? 24 : 48;
        const remember = () => {
          if (timeline) return;
          cy.nodes().forEach((node) => {
            positions.current[node.id()] = { ...node.position() };
          });
          applied.current = layoutKey;
        };
        // The year axis of the timeline and the title of the focused paper are drawn as
        // ordinary text over the canvas, so they stay readable however far the graph is
        // zoomed out. Titles are untrusted text: they are only ever set as textContent.
        const columns = timeline ? timelineColumns(current.nodes) : [];
        let frame = 0;
        const paint = () => {
          frame = 0;
          const layer = overlay.current;
          if (disposed || !layer) return;
          const zoom = cy.zoom();
          const add = (className: string, content: string, left?: number, top?: number) => {
            const element = document.createElement("span");
            element.className = className;
            element.textContent = content;
            if (left !== undefined) element.style.left = `${left}px`;
            if (top !== undefined) element.style.top = `${top}px`;
            layer.appendChild(element);
          };
          layer.replaceChildren();
          for (const label of axisLabels(columns, zoom, cy.pan().x)) add("graph-axis-label", label.label, label.left);
          const titles = labelState(zoom, window.devicePixelRatio || 1);
          const focused = focusRef.current ? cy.getElementById(focusRef.current) : undefined;
          if (titles !== "readable" && focused?.nonempty()) {
            const at = focused.renderedPosition();
            const paper = shownRef.current.nodes.find((entry) => entry.id === focusRef.current);
            add("graph-focus-tag", String(paper?.title || focusRef.current), at.x, at.y + 16);
          }
          if (titles === "hidden") add("graph-zoom-note", "当前缩放下标题已隐藏：放大、悬停节点，或查看下方的论文列表。");
        };
        const sync = () => {
          if (!frame && !disposed) frame = requestAnimationFrame(paint);
        };
        syncOverlay.current = sync;
        const finish = () => {
          if (plan.name === "preset") {
            fitView(cy, padding);
            remember();
          } else {
            const canvas = mount.current?.getBoundingClientRect();
            const layout = cy.layout(layoutOptions(plan, current.nodes.length, { width: canvas?.width || 900, height: canvas?.height || 520 }));
            layout.one("layoutstop", () => {
              if (disposed) return;
              remember();
              fitView(cy, padding);
              sync();
            });
            layout.run();
          }
          if (focus) cy.getElementById(focus).addClass("focus");
          setLayoutNote(plan.degraded || "");
          sync();
        };
        // Large graphs are added in chunks so the window stays responsive.
        const chunks = batches([...nodes, ...edges], 150);
        let index = 0;
        const addNext = () => {
          if (disposed) return;
          cy.batch(() => {
            cy.add(chunks[index]);
          });
          index += 1;
          if (index < chunks.length) timer = setTimeout(addNext, 0);
          else finish();
        };
        addNext();

        const relative = (event: EventObject) => ({ x: event.renderedPosition.x, y: event.renderedPosition.y });
        cy.on("tap", "node", (event) => setFocus(event.target.id()));
        cy.on("dbltap", "node", (event) => host.openPaper(event.target.id()));
        cy.on("dragfree", "node", (event) => {
          positions.current[event.target.id()] = { ...event.target.position() };
          setGraphPositionRevision(value => value + 1);
          pinned.current = true;
        });
        cy.on("mouseover", "node", (event) => {
          const node = shownRef.current.nodes.find((entry) => entry.id === event.target.id());
          if (!node) return;
          event.target.addClass("hovered");
          event.target.connectedEdges().addClass("hovered");
          const topic = relationsRef.current.topics.find((group) => group.nodes.includes(node.id));
          setHover({
            ...relative(event),
            title: String(node.title || node.id),
            lines: [`${node.year || "年份未知"} · ${nodeStatus(node)}`, topic ? `主题：${topic.name}` : "", "单击查看详情，双击打开文献"].filter(Boolean),
          });
        });
        cy.on("mouseover", "edge", (event) => {
          const edge = shownRef.current.edges.find((entry) => entry.id === event.target.id());
          if (!edge) return;
          event.target.addClass("hovered");
          const classification = edge.data?.classification;
          setHover({
            ...relative(event),
            title: EDGE_LABELS[edge.kind],
            lines: [edge.detail, edge.kind === "citation" ? (classification ? `人工分类：${classificationLabel(classification)}` : "没有经人工核验的引用语境，未分类") : ""].filter(Boolean),
          });
        });
        cy.on("mouseout", "node, edge", (event) => {
          event.target.removeClass("hovered");
          if (event.target.isNode()) event.target.connectedEdges().removeClass("hovered");
          setHover(undefined);
        });
        cy.on("viewport", () => {
          setHover(undefined);
          sync();
        });
        cy.on("drag", "node", sync);
        const observer = new ResizeObserver(() => {
          cy.resize();
          sync();
        });
        observer.observe(mount.current);
        cleanup = () => {
          observer.disconnect();
          if (frame) cancelAnimationFrame(frame);
          syncOverlay.current = () => {};
          overlay.current?.replaceChildren();
          cyRef.current = null;
          cy.destroy();
        };
      })
      .catch((failure) => setError("图谱加载：" + errorText(failure)));
    return () => {
      disposed = true;
      if (timer) clearTimeout(timer);
      setHover(undefined);
      cleanup();
    };
    // Rebuilt only when what is drawn changes; the key captures every input.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [elementsKey]);

  useEffect(() => {
    const cy = cyRef.current;
    if (!cy) return;
    cy.nodes().removeClass("focus");
    if (focus) cy.getElementById(focus).addClass("focus");
    syncOverlay.current();
  }, [focus]);

  function relayout() {
    positions.current = {};
    applied.current = "";
    pinned.current = false;
    const next = { ...dataRef.current, nodes: dataRef.current.nodes.map(({ position: _dropped, ...node }) => node as GraphNode) };
    dataRef.current = next;
    setData(next);
    setLayoutToken((token) => token + 1);
  }
  const setKind = (kind: EdgeKind, on: boolean) =>
    setView((current) => ({ ...current, kinds: on ? [...new Set([...current.kinds, kind])] : current.kinds.filter((entry) => entry !== kind) }));
  const yearValue = (value: string) => {
    const year = Number(value);
    return Number.isInteger(year) && year > 1000 && year < 3000 ? year : undefined;
  };

  const info = (kind: RelationKind) => relations.info.find((entry) => entry.kind === kind) as RelationInfo;
  const focusFacts = focus ? data.works[focus] : undefined;
  const focusAuthors = ((focusFacts?.authors || []) as Row[]).filter((author) => author.id).slice(0, 6);
  const drawnKinds = [...new Set(shown.edges.map((edge: DrawnEdge) => edge.kind))];
  const related = focus ? relatedTo(relations, focus) : [];
  const titleOf = (id: string) => String(data.nodes.find((node) => node.id === id)?.title || id);
  const locked = !!busy || agentSaving;

  return (
    <div className="section graph-section research-graph">
      <div className="workspace-heading">
        <div>
          <h2>研究关系图 <HelpTip label="研究关系图的数据来源">引用关系来自 OpenAlex；共被引、文献耦合、相似论文、关联作者与主题分组由已取得的数据计算。取不到数据的关系标为“数据不足”。</HelpTip></h2>
        </div>
      </div>

      <Tabs label="研究关系图页面" active={page} onChange={setPage} items={[{ id: "graph", label: "图谱与来源" }, { id: "review", label: "审核与历史" }]} />
      {error && <ErrorState message={error} />}
      <section hidden={page !== "review"}>
        <AgentObjectReview host={host} origin={{ module: "research", objectId: savedId || "research-graph" }} objectId={savedId || "research-graph"} kind="research-graph" object={agentGraph} disabled={locked || agentSaving || !agentGraph || !graphDraftMatches(savePayload(name.trim() || agentGraph.name, data, positions.current, view, savedId), { ...agentGraph, view: normalizeView(agentGraph.view) })} artifactDisabled={locked || agentSaving} onSavingChange={setAgentSaving} onSaved={async graph => { if (!alive.current) return; if (graph.id === savedId) await openSaved(graph.id); else await loadSaved(); onSavedGraphsChange?.(); }} />
      </section>
      {confirmDelete && savedId && <Dialog title="删除保存的图谱视图" onClose={() => setConfirmDelete(false)}>
        <p>确认删除“{name || "未命名视图"}”？文献与引用来源保留。</p>
        <div className="toolbar"><Button variant="danger" disabled={locked} onClick={() => void removeSaved()}>确认删除</Button><Button disabled={locked} onClick={() => setConfirmDelete(false)}>取消</Button></div>
      </Dialog>}
      <div hidden={page !== "graph"} className="graph-main-workspace">
      <div className="toolbar">
        <input
          aria-label="DOI 或 OpenAlex 标识"
          placeholder="DOI 或 OpenAlex ID（例如 10.1016/j.compstruct.2023.117000）"
          value={input}
          disabled={locked}
          onChange={(event) => setInput(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") startFromInput();
          }}
        />
        {settingsOpen && <Dialog title="图谱检索设置" onClose={() => setSettingsOpen(false)}><div className="graph-query-settings"><select aria-label="取得哪些引用关系" value={direction} disabled={locked} onChange={(event) => setDirection(event.target.value as typeof direction)}>
          <option value="both">参考文献与施引文献</option>
          <option value="references">仅参考文献（后向）</option>
          <option value="citing">仅施引文献（前向）</option>
        </select>
        <select aria-label="每个方向取回的数量" value={limit} disabled={locked} onChange={(event) => setLimit(Number(event.target.value))}>
          {[12, 25, 50].map((n) => (
            <option key={n} value={n}>
              每个方向 {n} 篇
            </option>
          ))}
        </select></div></Dialog>}
        <ActionMenu label="图谱检索更多操作" iconOnly disabled={locked} actions={[{ id: "settings", label: "检索设置", icon: "settings", run: () => setSettingsOpen(true) }]} />
        <Button variant="primary" icon="graph" disabled={locked || !input.trim()} onClick={startFromInput}>
          {busy === "取得引用关系" ? "正在取得…" : "展开论文"}
        </Button>
        {checkedPaperIds.length > 0 && (
          <Button icon="plus" disabled={locked} onClick={() => void addChecked()}>
            加入已勾选的 {new Set(checkedPaperIds).size} 篇
          </Button>
        )}
      </div>

      {notes.filter(Boolean).length > 0 && (
        <ul className="graph-notes" role="status">
          {notes.filter(Boolean).map((note) => (
            <li key={note}>{note}</li>
          ))}
        </ul>
      )}

      {!data.nodes.length ? (
        <EmptyState
          icon="graph"
          title="从一篇论文开始"
          description="输入 DOI，或从文献列表、发现结果进入。每次展开向 OpenAlex 发出最多 3 次请求：论文本身、一页参考文献、一页施引文献。"
        />
      ) : (
        <>
          <div className="graph-chips" role="group" aria-label="显示哪些关系">
            <button
              type="button"
              className="graph-chip"
              aria-pressed={view.kinds.includes("citation")}
              disabled={!relations.edges.citation.length}
              title="OpenAlex 记录的引用关系；箭头指向被引论文。"
              onClick={() => setKind("citation", !view.kinds.includes("citation"))}
            >
              引用<span>{relations.edges.citation.length}</span>
            </button>
            {DERIVED.map(([kind, edgeKind, label]) => {
              const entry = info(kind);
              const available = entry.status === "available";
              return (
                <button
                  key={kind}
                  type="button"
                  className="graph-chip"
                  data-status={entry.status}
                  aria-pressed={available && view.kinds.includes(edgeKind)}
                  disabled={!available}
                  title={entry.basis}
                  onClick={() => setKind(edgeKind, !view.kinds.includes(edgeKind))}
                >
                  {label}
                  <span>{available ? entry.count : STATUS_TEXT[entry.status]}</span>
                </button>
              );
            })}
            <button
              type="button"
              className="graph-chip"
              data-status={info("topics").status}
              aria-pressed={view.colorBy === "topic" && info("topics").status === "available"}
              disabled={info("topics").status !== "available"}
              title={info("topics").basis}
              onClick={() => setView((current) => ({ ...current, colorBy: current.colorBy === "topic" ? "none" : "topic" }))}
            >
              按主题着色<span>{info("topics").status === "available" ? `${info("topics").count} 个主题` : STATUS_TEXT[info("topics").status]}</span>
            </button>
            <button
              type="button"
              className="graph-chip"
              data-status={info("timeline").status}
              aria-pressed={view.layout === "timeline" && info("timeline").status === "available"}
              disabled={info("timeline").status !== "available"}
              title={info("timeline").basis}
              onClick={() => setView((current) => ({ ...current, layout: current.layout === "timeline" ? "auto" : "timeline" }))}
            >
              时间线<span>{info("timeline").status === "available" ? `${relations.years.min}–${relations.years.max}` : STATUS_TEXT[info("timeline").status]}</span>
            </button>
            <select
              aria-label="引用方向"
              value={view.direction}
              disabled={!focusNode || !view.kinds.includes("citation")}
              onChange={(event) => setView((current) => ({ ...current, direction: event.target.value as GraphView["direction"] }))}
            >
              <option value="all">全部引用</option>
              <option value="forward">只看引用中心论文的（前向）</option>
              <option value="backward">只看中心论文引用的（后向）</option>
            </select>
          </div>

          <div className="toolbar">
            <select
              aria-label="布局"
              value={view.layout}
              onChange={(event) => {
                // Choosing a layout asks for that layout, also over a hand-made arrangement.
                if (event.target.value !== "timeline") pinned.current = false;
                setView((current) => ({ ...current, layout: event.target.value as GraphView["layout"] }));
              }}
            >
              {LAYOUTS.map(([id, label]) => (
                <option key={id} value={id}>
                  布局：{label}
                </option>
              ))}
            </select>
            <ActionMenu label="图谱更多操作" iconOnly disabled={locked} actions={[
              { id: "relayout", label: "重新排列", icon: "graph", run: relayout },
              { id: "fit", label: "适合窗口", icon: "graph", run: () => { if (cyRef.current) fitView(cyRef.current, 32); } },
              { id: "discuss", label: "与 Agent 分析图谱", icon: "agent", disabled: !data.nodes.length, run: () => void discussGraph(false) },
              { id: "adjust", label: "使用 Agent 调整节点与引用", icon: "agent", disabled: !savedId, run: () => void discussGraph(true) },
              { id: "copy", label: "另存为新视图", icon: "save", disabled: !savedId, run: () => void save(true) },
              { id: "delete", label: "删除保存的视图", icon: "trash", disabled: !savedId, run: () => setConfirmDelete(true) },
            ]} />
            <input aria-label="视图名称" placeholder="视图名称" value={name} onChange={(event) => setName(event.target.value)} />
            <Button small icon="save" disabled={locked} onClick={() => void save(false)}>
              {savedId ? "保存" : "保存视图"}
            </Button>
            {!externalNavigation && <select
              aria-label="打开已保存的视图"
              value={savedId}
              disabled={locked}
              onChange={(event) => {
                if (event.target.value) void openSaved(event.target.value);
              }}
            >
              <option value="">已保存的视图（{saved.length}）</option>
              {saved.map((graph) => (
                <option key={String(graph.id)} value={String(graph.id)}>
                  {String(graph.name)} · {String(graph.nodeCount)} 篇
                </option>
              ))}
            </select>}
          </div>

          <div className="graph-body">
          <div className="graph-stage">
          <p className="source-line">
            <span>
              显示 {shown.nodes.length} / {data.nodes.length} 篇论文、{shown.edges.length} 条关系
            </span>
            {shown.omitted.filtered > 0 && <span>筛选隐藏了 {shown.omitted.filtered} 篇</span>}
            {shown.omitted.nodes > 0 && <span>节点上限之外还有 {shown.omitted.nodes} 篇</span>}
            {shown.omitted.edges > 0 && <span>连线上限之外还有 {shown.omitted.edges} 条关系</span>}
            {layoutNote && <span>{layoutNote}</span>}
          </p>

          <div className="graph-canvas">
            <div
              className="graph"
              ref={mount}
              role="img"
              aria-label={`研究关系图：${shown.nodes.length} 篇论文，${shown.edges.length} 条关系。下方的论文列表提供同样的内容。`}
            />
            <div className="graph-overlay" ref={overlay} aria-hidden="true" />
            {hover && (
              <div
                className="graph-tooltip"
                style={{
                  left: Math.max(4, Math.min(hover.x + 14, (mount.current?.clientWidth || 600) - 330)),
                  top: Math.max(4, Math.min(hover.y + 14, (mount.current?.clientHeight || 420) - 96)),
                }}
                role="tooltip"
              >
                <strong>{hover.title}</strong>
                {hover.lines.map((line) => (
                  <span key={line}>{line}</span>
                ))}
              </div>
            )}
          </div>

          <div className="graph-legend" aria-label="图例">
            <span className="legend-item">
              <i className="legend-node" /> Zotero 文献
            </span>
            <span className="legend-item">
              <i className="legend-node legend-candidate" /> 候选（未导入 Zotero）
            </span>
            {drawnKinds.map((kind) => (
              <span className="legend-item" key={kind}>
                <i className="legend-line" data-kind={kind} /> {EDGE_LABELS[kind]}
                {kind === "citation" ? "（箭头指向被引论文）" : ""}
              </span>
            ))}
            {legend.map((entry) => (
              <span className="legend-item" key={entry.id} title={entry.label}>
                <i className="legend-swatch" style={{ background: entry.color }} /> {entry.label}（{entry.count}）
              </span>
            ))}
            {view.colorBy === "topic" && relations.topics.length > topicPalette.light.length && (
              <span className="legend-item muted">颜色只区分最大的 {topicPalette.light.length} 个主题；其余见论文列表。</span>
            )}
          </div>
          </div>

          {focusNode && (
            <section className="graph-detail" aria-label="论文详情">
              <h3 title={String(focusNode.title || focusNode.id)}>{String(focusNode.title || focusNode.id)}</h3>
              <p className="muted">
                {[
                  ((focusNode.authors || []) as string[]).slice(0, 5).join("、"),
                  focusNode.year ? String(focusNode.year) : "年份未知",
                  focusNode.venue,
                  focusNode.doi,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
              <p>
                <span className="relation-status" data-status={inLibrary(focusNode) ? "available" : "empty"}>
                  {nodeStatus(focusNode)}
                </span>
                {focusNode.citationCount != null && <span className="muted"> 被引 {String(focusNode.citationCount)} 次（OpenAlex/Crossref 元数据）</span>}
                {focusFacts?.primaryTopic?.name && <span className="muted"> · 主题：{String(focusFacts.primaryTopic.name)}</span>}
              </p>
              <ul className="graph-detail-relations">
                {(["forward", "backward"] as const).map((kind) => (
                  <li key={kind}>
                    <strong>{relationLabels[kind]}</strong>
                    <span className="relation-status" data-status={info(kind).status}>
                      {statusText(info(kind))}
                    </span>
                    <span className="muted">{info(kind).basis}</span>
                  </li>
                ))}
              </ul>
              <div className="toolbar">
                <Button icon="reading" onClick={() => host.openPaper(focusNode.id)}>
                  打开文献详情
                </Button>
                <Button icon="graph" disabled={locked} onClick={() => void expand({ paperId: focusNode.id })}>
                  展开引用
                </Button>
                <Button disabled={locked} onClick={() => void similar(focusNode)}>
                  查找相似论文
                </Button>
                <Button icon="plus" disabled={locked} onClick={() => void toRead(focusNode)}>
                  加入待阅读
                </Button>
                {focusNode.doi && (
                  <Button variant="ghost" icon="link" onClick={() => host.openLink("https://doi.org/" + String(focusNode.doi).replace(/^https?:\/\/(dx\.)?doi\.org\//, ""))}>
                    来源页面
                  </Button>
                )}
              </div>
              {focusAuthors.length > 0 && (
                <div className="toolbar">
                  <span>作者的其他作品：</span>
                  {focusAuthors.map((author) => (
                    <Button small key={String(author.id)} disabled={locked} onClick={() => void byAuthor(author)}>
                      {String(author.name || author.id)}
                    </Button>
                  ))}
                </div>
              )}
              {related.map((group) => (
                <details key={group.kind} className="graph-related">
                  <summary>
                    {EDGE_LABELS[group.kind]}（{group.entries.length}）
                  </summary>
                  <ul>
                    {group.entries.slice(0, 30).map((entry) => (
                      <li key={entry.id}>
                        <button type="button" className="link-button" title={titleOf(entry.id)} onClick={() => setFocus(entry.id)}>
                          {titleOf(entry.id)}
                        </button>
                        <span className="muted">{entry.detail}</span>
                      </li>
                    ))}
                    {group.entries.length > 30 && <li className="muted">另有 {group.entries.length - 30} 篇，见图中连线。</li>}
                  </ul>
                </details>
              ))}
              <CitationContexts target={focusNode.id} papers={papers.length ? papers : data.nodes} host={host} call={call} />
            </section>
          )}
          </div>

          <details className="graph-relations">
            <summary>各种关系的数据依据与筛选</summary>
            <table>
              <thead>
                <tr>
                  <th scope="col">关系</th>
                  <th scope="col">状态</th>
                  <th scope="col">依据</th>
                </tr>
              </thead>
              <tbody>
                {relations.info.map((entry) => (
                  <tr key={entry.kind}>
                    <th scope="row">{entry.label}</th>
                    <td>
                      <span className="relation-status" data-status={entry.status}>
                        {statusText(entry)}
                      </span>
                    </td>
                    <td>{entry.basis}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            <div className="graph-controls">
              <label>
                文献来源
                <select value={view.library} onChange={(event) => setView((current) => ({ ...current, library: event.target.value as GraphView["library"] }))}>
                  <option value="all">全部</option>
                  <option value="library">Zotero 文献</option>
                  <option value="candidates">候选（未导入）</option>
                </select>
              </label>
              <label>
                起始年份
                <input type="number" value={view.yearFrom ?? ""} placeholder="不限" onChange={(event) => setView((current) => ({ ...current, yearFrom: yearValue(event.target.value) }))} />
              </label>
              <label>
                截止年份
                <input type="number" value={view.yearTo ?? ""} placeholder="不限" onChange={(event) => setView((current) => ({ ...current, yearTo: yearValue(event.target.value) }))} />
              </label>
              <label>
                节点上限
                <select value={view.nodeCap} onChange={(event) => setView((current) => ({ ...current, nodeCap: Number(event.target.value) }))}>
                  {[40, 80, 120, 200, 300].map((n) => (
                    <option key={n} value={n}>
                      {n}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                连线上限
                <select value={view.edgeCap} onChange={(event) => setView((current) => ({ ...current, edgeCap: Number(event.target.value) }))}>
                  {[100, 200, 400, 800, 1200].map((n) => (
                    <option key={n} value={n}>
                      {n}
                    </option>
                  ))}
                </select>
              </label>
              <label title="耦合：两篇论文至少有这么多篇共同的参考文献。共被引：至少被这么多篇图中论文同时引用。">
                共被引与耦合的阈值
                <select value={view.minShared} onChange={(event) => setView((current) => ({ ...current, minShared: Number(event.target.value) }))}>
                  {[1, 2, 3, 5, 10].map((n) => (
                    <option key={n} value={n}>
                      至少 {n} 篇
                    </option>
                  ))}
                </select>
              </label>
            </div>
          </details>

          {relations.authors.length > 0 && (
            <details className="graph-nodes">
              <summary>关联作者（{relations.authors.length} 位在图中有两篇以上论文）</summary>
              <ul>
                {relations.authors.slice(0, 40).map((author) => (
                  <li key={author.id}>
                    <strong>{author.name}</strong>
                    <span className="muted">{author.nodes.length} 篇</span>
                    {author.nodes.slice(0, 6).map((id) => (
                      <button type="button" className="link-button" key={id} onClick={() => setFocus(id)} title={titleOf(id)}>
                        {titleOf(id)}
                      </button>
                    ))}
                  </li>
                ))}
              </ul>
            </details>
          )}

          <details className="graph-nodes">
            <summary>图中的论文（{data.nodes.length}）</summary>
            <ul>
              {data.nodes.map((node) => {
                const topic = relations.topics.find((group) => group.nodes.includes(node.id));
                return (
                  <li key={node.id} data-selected={node.id === focus} data-hidden={!shownIds.has(node.id)}>
                    <button type="button" className="link-button" title={String(node.title || node.id)} onClick={() => setFocus(node.id)}>
                      {String(node.title || node.id)}
                    </button>
                    <span className="muted">{node.year ? String(node.year) : "年份未知"}</span>
                    <span className="muted">{nodeStatus(node)}</span>
                    {topic && <span className="muted">主题：{topic.name}</span>}
                    {!shownIds.has(node.id) && <span className="muted">未显示</span>}
                  </li>
                );
              })}
            </ul>
          </details>
        </>
      )}
      <p className="muted">
        引用线只表示“引用了”，不表示支持或质疑；只有经人工核验引用原文后确认的分类才会标在线上。
      </p>
      </div>
    </div>
  );
}
