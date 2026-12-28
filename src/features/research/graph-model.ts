/**
 * The research graph as data: which relations exist between the papers on screen, what
 * each one was computed from, and what cannot be shown because the data was not obtained.
 *
 * Citation edges come from OpenAlex (a work's reference list, or the list of works citing
 * it). Co-citation, bibliographic coupling, shared authors, similar works and topic groups
 * are derived from the per-work facts Core stored when those works were fetched. Nothing
 * is inferred from titles or citation counts; a relation without data says so.
 *
 * No React and no Tauri imports: tests import this file directly.
 */
import type { Row } from "../../shared/api.ts";

export type GraphNode = Row & { id: string };
/** `source` cites `target`. */
export type CitationEdge = Row & { source: string; target: string };
/** What Core knows about one work: reference list, related works, authors, topic. */
export type WorkFacts = Row;
/** What was asked of OpenAlex for one paper, and how much of it came back. */
export type Expansion = {
  references: "fetched" | "failed" | "not-requested";
  citing: "fetched" | "failed" | "not-requested";
  totalReferences?: number;
  referencesShown?: number;
  totalCiting?: number | null;
  citingShown?: number;
};
export type GraphData = {
  nodes: GraphNode[];
  edges: CitationEdge[];
  works: Record<string, WorkFacts>;
  /** Pairs OpenAlex lists as related works, from `graph.similar`. */
  similar: Array<{ source: string; target: string }>;
  expanded: Record<string, Expansion>;
};
export const emptyGraph = (): GraphData => ({
  nodes: [],
  edges: [],
  works: {},
  similar: [],
  expanded: {},
});

/** Core refuses to save more than this; the graph on screen never grows beyond it. */
export const GRAPH_LIMIT = { nodes: 300, edges: 600 };

/* ------------------------------------------------------------------------------- merge */

const pairKey = (a: string, b: string) => (a < b ? `${a}|${b}` : `${b}|${a}`);

/**
 * Adds fetched data to the graph. Existing nodes keep their position; new nodes are
 * added while there is room. Returns how many nodes and edges had to be left out.
 */
export function mergeGraph(
  current: GraphData,
  added: Partial<GraphData>,
): { data: GraphData; dropped: { nodes: number; edges: number } } {
  const nodes = new Map(current.nodes.map((node) => [node.id, node]));
  let droppedNodes = 0;
  for (const node of added.nodes || []) {
    if (!node?.id) continue;
    const known = nodes.get(node.id);
    if (known) nodes.set(node.id, { ...known, ...node, position: known.position ?? node.position });
    else if (nodes.size < GRAPH_LIMIT.nodes) nodes.set(node.id, node);
    else droppedNodes += 1;
  }
  const edges = new Map(current.edges.map((edge) => [`${edge.source}>${edge.target}`, edge]));
  let droppedEdges = 0;
  for (const edge of added.edges || []) {
    if (!edge?.source || !edge?.target || edge.source === edge.target) continue;
    if (!nodes.has(edge.source) || !nodes.has(edge.target)) continue;
    const key = `${edge.source}>${edge.target}`;
    if (edges.has(key)) edges.set(key, { ...edges.get(key), ...edge });
    else if (edges.size < GRAPH_LIMIT.edges) edges.set(key, edge);
    else droppedEdges += 1;
  }
  const similar = new Map(current.similar.map((pair) => [pairKey(pair.source, pair.target), pair]));
  for (const pair of added.similar || []) {
    const key = pairKey(pair.source, pair.target);
    if (nodes.has(pair.source) && nodes.has(pair.target) && pair.source !== pair.target && !similar.has(key))
      similar.set(key, { source: pair.source, target: pair.target });
  }
  const works = { ...current.works };
  for (const [id, facts] of Object.entries(added.works || {})) if (nodes.has(id)) works[id] = facts;
  return {
    data: {
      nodes: [...nodes.values()],
      edges: [...edges.values()],
      works,
      similar: [...similar.values()],
      expanded: { ...current.expanded, ...(added.expanded || {}) },
    },
    dropped: { nodes: droppedNodes, edges: droppedEdges },
  };
}

/** The part of a `graph.expand` result the graph keeps, including what failed. */
export function fromExpand(result: Row): Partial<GraphData> {
  const failures = (result.failures || []) as Row[];
  const failed = (direction: string) => failures.some((failure) => failure.direction === direction);
  const asked = (direction: string) => result.direction === "both" || result.direction === direction || !result.direction;
  const center = String(result.center || result.nodes?.[0]?.id || "");
  return {
    nodes: result.nodes || [],
    edges: result.edges || [],
    works: result.works || {},
    expanded: center
      ? {
          [center]: {
            references: !asked("references") ? "not-requested" : failed("references") ? "failed" : "fetched",
            citing: !asked("citing") ? "not-requested" : failed("citing") ? "failed" : "fetched",
            totalReferences: result.totalReferences,
            referencesShown: result.referencesShown,
            totalCiting: result.totalCiting,
            citingShown: result.citingShown,
          },
        }
      : {},
  };
}
export function fromSimilar(result: Row): Partial<GraphData> {
  return {
    nodes: result.nodes || [],
    edges: result.edges || [],
    works: result.works || {},
    similar: ((result.relations || []) as Row[]).map((relation) => ({
      source: String(relation.source),
      target: String(relation.target),
    })),
  };
}

/* --------------------------------------------------------------------------- relations */

export type RelationKind =
  | "forward"
  | "backward"
  | "co-citation"
  | "coupling"
  | "similar"
  | "authors"
  | "topics"
  | "timeline";

export const relationLabels: Record<RelationKind, string> = {
  forward: "前向引用（引用它的论文）",
  backward: "后向引用（它引用的论文）",
  "co-citation": "共被引",
  coupling: "文献耦合",
  similar: "相似论文",
  authors: "关联作者",
  topics: "主题分组",
  timeline: "时间线",
};

export type RelationInfo = {
  kind: RelationKind;
  label: string;
  /** `insufficient-data`: the data this relation needs was not obtained. */
  status: "available" | "empty" | "insufficient-data";
  count: number;
  /** What the relation was computed from, or what is missing. */
  basis: string;
};

/** Edge kinds that can be drawn. Citation edges are directed; the others are not. */
export type EdgeKind = "citation" | "co-citation" | "coupling" | "similar" | "authors";
export type DrawnEdge = {
  id: string;
  source: string;
  target: string;
  kind: EdgeKind;
  /** Citing works in common, shared references, shared authors; 1 otherwise. */
  weight: number;
  detail: string;
  /** The stored citation edge, for citation kinds. */
  data?: Row;
};
export type TopicGroup = { id: string; name: string; field: string; nodes: string[] };
export type AuthorGroup = { id: string; name: string; nodes: string[] };
export type Relations = {
  info: RelationInfo[];
  edges: Record<EdgeKind, DrawnEdge[]>;
  topics: TopicGroup[];
  /** Authors of at least two papers on screen. */
  authors: AuthorGroup[];
  years: { known: number; unknown: number; min?: number; max?: number };
};

/** Reference lists longer than this are cut for pair counting, to bound the work. */
const MAX_CITED_PER_WORK = 80;

function strings(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((entry): entry is string => typeof entry === "string") : [];
}

/**
 * Every relation between the given nodes, with its basis. `focus` is the paper that
 * "forward" and "backward" are relative to. `minShared` is the strength from which a
 * derived relation counts: two papers are coupled when they share that many references,
 * and co-cited when that many papers of the graph cite both. In the neighbourhood of one
 * paper every pair of its references is co-cited once, by that paper; a threshold of two
 * keeps the pairs that something else supports as well.
 */
export function computeRelations(
  data: GraphData,
  options: { focus?: string; minShared?: number } = {},
): Relations {
  const ids = new Set(data.nodes.map((node) => node.id));
  const minShared = Math.max(1, options.minShared ?? 2);
  const facts = (id: string): WorkFacts | undefined => data.works[id];
  // OpenAlex may hold several records of one paper; a reference can point at any of them.
  const byOpenAlex = new Map<string, string>();
  for (const node of data.nodes)
    for (const other of strings(facts(node.id)?.otherRecords))
      if (!byOpenAlex.has(other)) byOpenAlex.set(other, node.id);
  for (const node of data.nodes) {
    const openalex = facts(node.id)?.openalexId;
    if (typeof openalex === "string" && openalex) byOpenAlex.set(openalex, node.id);
  }

  // ---- direct citations: stored edges plus what the reference lists say
  const cites = new Map<string, Set<string>>();
  const citation: DrawnEdge[] = [];
  const addCitation = (source: string, target: string, edge?: Row) => {
    if (source === target || !ids.has(source) || !ids.has(target)) return;
    const targets = cites.get(source) || new Set<string>();
    if (targets.has(target)) return;
    targets.add(target);
    cites.set(source, targets);
    citation.push({
      id: `citation:${source}>${target}`,
      source,
      target,
      kind: "citation",
      weight: 1,
      detail: edge?.basis === "citing-list" ? "OpenAlex 施引文献列表" : "OpenAlex 参考文献列表",
      data: edge,
    });
  };
  for (const edge of data.edges) addCitation(edge.source, edge.target, edge);
  for (const node of data.nodes)
    for (const reference of strings(facts(node.id)?.referencedWorks)) {
      const target = byOpenAlex.get(reference);
      if (target) addCitation(node.id, target);
    }

  // ---- co-citation: two papers cited by the same paper
  const together = new Map<string, number>();
  for (const targets of cites.values()) {
    const list = [...targets].slice(0, MAX_CITED_PER_WORK);
    for (let i = 0; i < list.length; i += 1)
      for (let j = i + 1; j < list.length; j += 1) {
        const key = pairKey(list[i], list[j]);
        together.set(key, (together.get(key) || 0) + 1);
      }
  }
  const coCitation: DrawnEdge[] = [...together.entries()]
    .filter(([, count]) => count >= minShared)
    .map(([key, count]) => {
      const [source, target] = key.split("|");
      return { id: `co-citation:${key}`, source, target, kind: "co-citation", weight: count, detail: `被 ${count} 篇图中论文同时引用` };
    });
  const weakCoCitation = together.size - coCitation.length;

  // ---- bibliographic coupling: two papers that share references
  const referenced = data.nodes.filter((node) => facts(node.id)?.referencesKnown === true);
  const holders = new Map<string, string[]>();
  for (const node of referenced)
    for (const reference of new Set(strings(facts(node.id)?.referencedWorks))) {
      const list = holders.get(reference) || [];
      list.push(node.id);
      holders.set(reference, list);
    }
  const shared = new Map<string, number>();
  for (const list of holders.values()) {
    if (list.length < 2 || list.length > MAX_CITED_PER_WORK) continue;
    for (let i = 0; i < list.length; i += 1)
      for (let j = i + 1; j < list.length; j += 1) {
        const key = pairKey(list[i], list[j]);
        shared.set(key, (shared.get(key) || 0) + 1);
      }
  }
  const coupling: DrawnEdge[] = [...shared.entries()]
    .filter(([, count]) => count >= minShared)
    .map(([key, count]) => {
      const [source, target] = key.split("|");
      return { id: `coupling:${key}`, source, target, kind: "coupling", weight: count, detail: `有 ${count} 篇共同的参考文献` };
    });

  // ---- similar: OpenAlex related works
  const relatedKnown = data.nodes.filter((node) => facts(node.id)?.relatedKnown === true);
  const similarPairs = new Set<string>();
  for (const pair of data.similar)
    if (ids.has(pair.source) && ids.has(pair.target)) similarPairs.add(pairKey(pair.source, pair.target));
  for (const node of relatedKnown)
    for (const related of strings(facts(node.id)?.relatedWorks)) {
      const other = byOpenAlex.get(related);
      if (other && other !== node.id) similarPairs.add(pairKey(node.id, other));
    }
  const similar: DrawnEdge[] = [...similarPairs].map((key) => {
    const [source, target] = key.split("|");
    return { id: `similar:${key}`, source, target, kind: "similar", weight: 1, detail: "OpenAlex 相关作品列表" };
  });

  // ---- authors
  const authored = data.nodes.filter((node) => facts(node.id)?.authorsKnown === true);
  const byAuthor = new Map<string, AuthorGroup>();
  for (const node of authored)
    for (const author of (facts(node.id)?.authors || []) as Row[]) {
      const id = typeof author.id === "string" ? author.id : "";
      if (!id) continue;
      const group = byAuthor.get(id) || { id, name: String(author.name || id), nodes: [] };
      if (!group.nodes.includes(node.id)) group.nodes.push(node.id);
      byAuthor.set(id, group);
    }
  const authorGroups = [...byAuthor.values()]
    .filter((group) => group.nodes.length >= 2)
    .sort((a, b) => b.nodes.length - a.nodes.length || a.name.localeCompare(b.name));
  const sharedAuthors = new Map<string, string[]>();
  for (const group of authorGroups) {
    const list = group.nodes.slice(0, MAX_CITED_PER_WORK);
    for (let i = 0; i < list.length; i += 1)
      for (let j = i + 1; j < list.length; j += 1) {
        const key = pairKey(list[i], list[j]);
        sharedAuthors.set(key, [...(sharedAuthors.get(key) || []), group.name]);
      }
  }
  const authors: DrawnEdge[] = [...sharedAuthors.entries()].map(([key, names]) => {
    const [source, target] = key.split("|");
    return { id: `authors:${key}`, source, target, kind: "authors", weight: names.length, detail: `共同作者：${names.slice(0, 4).join("、")}${names.length > 4 ? " 等" : ""}` };
  });

  // ---- topics
  const byTopic = new Map<string, TopicGroup>();
  for (const node of data.nodes) {
    const topic = facts(node.id)?.primaryTopic as Row | undefined;
    const id = typeof topic?.id === "string" ? topic.id : "";
    if (!id) continue;
    const group = byTopic.get(id) || { id, name: String(topic?.name || id), field: String(topic?.field || ""), nodes: [] };
    group.nodes.push(node.id);
    byTopic.set(id, group);
  }
  const topics = [...byTopic.values()].sort((a, b) => b.nodes.length - a.nodes.length || a.id.localeCompare(b.id));
  const grouped = topics.reduce((sum, group) => sum + group.nodes.length, 0);

  // ---- years
  const yearsKnown = data.nodes.map((node) => Number(node.year)).filter((year) => Number.isInteger(year) && year > 1000);
  const years = {
    known: yearsKnown.length,
    unknown: data.nodes.length - yearsKnown.length,
    min: yearsKnown.length ? Math.min(...yearsKnown) : undefined,
    max: yearsKnown.length ? Math.max(...yearsKnown) : undefined,
  };

  // ---- what can be said about each relation
  const focus = options.focus && ids.has(options.focus) ? options.focus : undefined;
  const expansion = focus ? data.expanded[focus] : undefined;
  const incoming = focus ? citation.filter((edge) => edge.target === focus).length : 0;
  const outgoing = focus ? citation.filter((edge) => edge.source === focus).length : 0;
  const total = data.nodes.length;
  const info: RelationInfo[] = [];
  const add = (kind: RelationKind, status: RelationInfo["status"], count: number, basis: string) =>
    info.push({ kind, label: relationLabels[kind], status, count, basis });

  if (!focus) {
    add("forward", "insufficient-data", 0, "需要先选择一篇中心论文。");
    add("backward", "insufficient-data", 0, "需要先选择一篇中心论文。");
  } else {
    if (expansion?.citing === "fetched") {
      const all = typeof expansion.totalCiting === "number" ? expansion.totalCiting : undefined;
      add("forward", incoming ? "available" : "empty", incoming, all !== undefined && all > (expansion.citingShown || 0) ? `OpenAlex 记录了 ${all} 篇施引文献，已取回 ${expansion.citingShown || 0} 篇。` : "已向 OpenAlex 查询这篇论文的施引文献。");
    } else if (expansion?.citing === "failed") {
      add("forward", "insufficient-data", incoming, "施引文献请求失败，数量未知；不代表没有论文引用它。");
    } else if (incoming) {
      add("forward", "available", incoming, "来自图中其他论文的参考文献列表；尚未向 OpenAlex 查询它的施引文献，可能不完整。");
    } else {
      add("forward", "insufficient-data", 0, "尚未查询这篇论文的施引文献。展开该节点可以取得。");
    }
    const known = facts(focus)?.referencesKnown === true;
    if (expansion?.references === "failed") {
      add("backward", "insufficient-data", outgoing, "参考文献请求失败，数量未知。");
    } else if (known) {
      const all = strings(facts(focus)?.referencedWorks).length;
      add("backward", outgoing ? "available" : "empty", outgoing, all ? `OpenAlex 记录了 ${all} 篇参考文献，其中 ${outgoing} 篇在图中。` : "OpenAlex 没有这篇论文的参考文献列表。");
    } else if (outgoing) {
      add("backward", "available", outgoing, "来自已保存的引用关系；尚未取得完整的参考文献列表。");
    } else {
      add("backward", "insufficient-data", 0, "尚未取得这篇论文的参考文献列表。展开该节点可以取得。");
    }
  }
  const citers = [...cites.values()].filter((targets) => targets.size >= 2).length;
  if (!citation.length) add("co-citation", "insufficient-data", 0, "图中还没有任何引用关系，无法计算共被引。");
  else add("co-citation", coCitation.length ? "available" : "empty", coCitation.length, `根据图中 ${cites.size} 篇论文的引用关系计算（${citers} 篇同时引用了至少两篇图中论文）；被不少于 ${minShared} 篇同时引用记为共被引${weakCoCitation ? `，另有 ${weakCoCitation} 对低于这个阈值` : ""}。图外论文的共被引情况未知。`);
  if (referenced.length < 2) add("coupling", "insufficient-data", 0, `只有 ${referenced.length} 篇论文取得了参考文献列表，至少需要 2 篇。`);
  else add("coupling", coupling.length ? "available" : "empty", coupling.length, `比较了 ${referenced.length} / ${total} 篇论文的参考文献列表；共同参考文献不少于 ${minShared} 篇记为耦合。`);
  if (!relatedKnown.length && !data.similar.length) add("similar", "insufficient-data", 0, "尚未取得任何论文的相关作品列表。在节点详情中选择“查找相似论文”。");
  else add("similar", similar.length ? "available" : "empty", similar.length, `取自 OpenAlex 为 ${relatedKnown.length} 篇论文提供的相关作品列表；这是主题相近，不是引用关系。`);
  if (authored.length < 2) add("authors", "insufficient-data", 0, `只有 ${authored.length} 篇论文取得了作者标识，至少需要 2 篇。`);
  else add("authors", authorGroups.length ? "available" : "empty", authorGroups.length, `按 OpenAlex 作者标识比较了 ${authored.length} / ${total} 篇论文；同名不同人不会合并。`);
  if (!topics.length) add("topics", "insufficient-data", 0, "图中论文没有取得 OpenAlex 主题。");
  else add("topics", "available", topics.length, `按 OpenAlex 为论文标注的主题归类：${grouped} / ${total} 篇有主题。这不是本程序计算的语义聚类。`);
  if (!years.known) add("timeline", "insufficient-data", 0, "图中论文都没有出版年份。");
  else add("timeline", "available", years.known, `${years.known} 篇有出版年份（${years.min}–${years.max}）${years.unknown ? `，${years.unknown} 篇年份未知，单独排在最后` : ""}。`);

  return {
    info,
    edges: { citation, "co-citation": coCitation, coupling, similar, authors },
    topics,
    authors: authorGroups,
    years,
  };
}

export type RelatedGroup = {
  kind: Exclude<EdgeKind, "citation">;
  entries: Array<{ id: string; detail: string; weight: number }>;
};
/**
 * The papers a derived relation connects to one paper, strongest first. This is what the
 * lines on the canvas say, as a list that does not need a pointer to read.
 */
export function relatedTo(relations: Relations, paperId: string): RelatedGroup[] {
  const out: RelatedGroup[] = [];
  for (const kind of ["co-citation", "coupling", "similar", "authors"] as const) {
    const entries = relations.edges[kind]
      .filter((edge) => edge.source === paperId || edge.target === paperId)
      .map((edge) => ({ id: edge.source === paperId ? edge.target : edge.source, detail: edge.detail, weight: edge.weight }))
      .sort((a, b) => b.weight - a.weight || a.id.localeCompare(b.id));
    if (entries.length) out.push({ kind, entries });
  }
  return out;
}

/* --------------------------------------------------------------------------------- view */

export type GraphView = {
  /** Edge kinds drawn. */
  kinds: EdgeKind[];
  /** Citation edges relative to the focus: all, or only towards / away from it. */
  direction: "all" | "forward" | "backward";
  /** `auto` picks by size; `timeline` places papers by year. */
  layout: "auto" | "timeline" | "grid" | "concentric" | "force";
  colorBy: "none" | "topic";
  /** `all`, `library` (in Zotero) or `candidates` (not in Zotero). */
  library: "all" | "library" | "candidates";
  yearFrom?: number;
  yearTo?: number;
  nodeCap: number;
  edgeCap: number;
  minShared: number;
  /** Topic id → palette slot, so a topic keeps its colour while the graph changes. */
  topicSlots: Record<string, number>;
};
export const defaultView: GraphView = {
  kinds: ["citation"],
  direction: "all",
  layout: "auto",
  colorBy: "none",
  library: "all",
  nodeCap: 120,
  edgeCap: 400,
  minShared: 2,
  topicSlots: {},
};
const EDGE_KINDS: EdgeKind[] = ["citation", "co-citation", "coupling", "similar", "authors"];

/** A saved view, with anything unknown or out of range replaced by the default. */
export function normalizeView(raw: unknown): GraphView {
  const value = (raw && typeof raw === "object" ? raw : {}) as Row;
  const oneOf = <T extends string>(candidate: unknown, allowed: readonly T[], fallback: T): T =>
    allowed.includes(candidate as T) ? (candidate as T) : fallback;
  const bounded = (candidate: unknown, fallback: number, low: number, high: number) => {
    const number = Math.round(Number(candidate));
    return Number.isFinite(number) ? Math.min(high, Math.max(low, number)) : fallback;
  };
  const year = (candidate: unknown) => {
    const number = Number(candidate);
    return Number.isInteger(number) && number > 1000 && number < 3000 ? number : undefined;
  };
  const kinds = Array.isArray(value.kinds) ? EDGE_KINDS.filter((kind) => value.kinds.includes(kind)) : [];
  const slots: Record<string, number> = {};
  for (const [id, slot] of Object.entries((value.topicSlots || {}) as Row))
    if (Number.isInteger(slot) && slot >= 0 && slot < TOPIC_SLOTS) slots[id] = slot as number;
  const view: GraphView = {
    kinds: kinds.length ? kinds : defaultView.kinds,
    direction: oneOf(value.direction, ["all", "forward", "backward"] as const, "all"),
    layout: oneOf(value.layout, ["auto", "timeline", "grid", "concentric", "force"] as const, "auto"),
    colorBy: oneOf(value.colorBy, ["none", "topic"] as const, "none"),
    library: oneOf(value.library, ["all", "library", "candidates"] as const, "all"),
    nodeCap: bounded(value.nodeCap, defaultView.nodeCap, 20, GRAPH_LIMIT.nodes),
    edgeCap: bounded(value.edgeCap, defaultView.edgeCap, 50, 1200),
    minShared: bounded(value.minShared, defaultView.minShared, 1, 20),
    topicSlots: slots,
  };
  const from = year(value.yearFrom);
  const to = year(value.yearTo);
  if (from !== undefined) view.yearFrom = from;
  if (to !== undefined) view.yearTo = to;
  return view;
}

/** Whether a paper is in the user's Zotero library or only a candidate found online. */
export function inLibrary(node: Row): boolean {
  return typeof node.key === "string" && node.key !== "";
}
const TRIAGE: Record<string, string> = {
  Inbox: "未分类",
  "To Read": "待阅读",
  Reading: "阅读中",
  Important: "重要",
  Reviewed: "已读",
  Rubbish: "已排除",
};
/** "Zotero 文献 · 待阅读" or "候选（未导入 Zotero）". */
export function nodeStatus(node: Row): string {
  const triage = TRIAGE[String(node.status || "")];
  const base = inLibrary(node) ? "Zotero 文献" : "候选（未导入 Zotero）";
  return triage && triage !== "未分类" ? `${base} · ${triage}` : base;
}

export function filterNodes(nodes: GraphNode[], view: GraphView, keep?: string): GraphNode[] {
  return nodes.filter((node) => {
    if (node.id === keep) return true;
    if (view.library === "library" && !inLibrary(node)) return false;
    if (view.library === "candidates" && inLibrary(node)) return false;
    const year = Number(node.year);
    const known = Number.isInteger(year) && year > 1000;
    // A paper without a year cannot be said to fall outside the range; it is kept.
    if (known && view.yearFrom && year < view.yearFrom) return false;
    if (known && view.yearTo && year > view.yearTo) return false;
    return true;
  });
}

export type Shown = {
  nodes: GraphNode[];
  edges: DrawnEdge[];
  /** What the limits left out, so the view can say so. */
  omitted: { nodes: number; edges: number; filtered: number };
};

/**
 * What is drawn: the filtered nodes up to the node limit (the focus and its citation
 * neighbours first, then the most connected), and the selected relations between them up
 * to the edge limit (citations first, then the strongest derived relations).
 */
export function selectShown(data: GraphData, relations: Relations, view: GraphView, focus?: string): Shown {
  const filtered = filterNodes(data.nodes, view, focus);
  const allowed = new Set(filtered.map((node) => node.id));
  const degree = new Map<string, number>();
  const near = new Set<string>();
  for (const edge of relations.edges.citation) {
    degree.set(edge.source, (degree.get(edge.source) || 0) + 1);
    degree.set(edge.target, (degree.get(edge.target) || 0) + 1);
    if (edge.source === focus) near.add(edge.target);
    if (edge.target === focus) near.add(edge.source);
  }
  const order = new Map(data.nodes.map((node, index) => [node.id, index]));
  const priority = (node: GraphNode) => (node.id === focus ? 0 : near.has(node.id) ? 1 : 2);
  const ranked = [...filtered].sort(
    (a, b) =>
      priority(a) - priority(b) ||
      (degree.get(b.id) || 0) - (degree.get(a.id) || 0) ||
      (order.get(a.id) || 0) - (order.get(b.id) || 0),
  );
  const nodes = ranked.slice(0, view.nodeCap);
  const shown = new Set(nodes.map((node) => node.id));
  const candidates: DrawnEdge[] = [];
  for (const kind of EDGE_KINDS) {
    if (!view.kinds.includes(kind)) continue;
    let list = relations.edges[kind].filter((edge) => shown.has(edge.source) && shown.has(edge.target));
    if (kind === "citation" && focus && view.direction !== "all")
      list = list.filter((edge) => (view.direction === "forward" ? edge.target === focus : edge.source === focus));
    if (kind !== "citation") list = [...list].sort((a, b) => b.weight - a.weight || a.id.localeCompare(b.id));
    candidates.push(...list);
  }
  const edges = candidates.slice(0, view.edgeCap);
  return {
    nodes,
    edges,
    omitted: {
      nodes: filtered.length - nodes.length,
      edges: candidates.length - edges.length,
      filtered: data.nodes.length - allowed.size,
    },
  };
}

/* ------------------------------------------------------------------------------ layout */

export type LayoutPlan = {
  name: "preset" | "grid" | "cose" | "concentric";
  /** Set when a cheaper layout replaced the one that would suit a smaller graph. */
  degraded?: string;
};

/**
 * The layout for a graph of this size. Force-directed layout cost grows quickly with
 * size, so large graphs get fewer iterations and very large ones a concentric layout.
 */
export function layoutPlan(
  nodeCount: number,
  edgeCount: number,
  view: Pick<GraphView, "layout">,
  hasSavedPositions: boolean,
): LayoutPlan {
  if (view.layout === "timeline") return { name: "preset" };
  if (view.layout === "grid") return { name: "grid" };
  if (view.layout === "concentric") return { name: "concentric" };
  const heavy = nodeCount > 150 || edgeCount > 500;
  if (view.layout === "force")
    return heavy
      ? { name: "concentric", degraded: `图中有 ${nodeCount} 个节点、${edgeCount} 条关系，力导向布局会明显卡顿，已改用同心圆布局。可以降低节点上限后重试。` }
      : { name: "cose" };
  if (hasSavedPositions) return { name: "preset" };
  if (nodeCount <= 20) return { name: "grid" };
  if (heavy) return { name: "concentric", degraded: `节点较多（${nodeCount} 个），使用同心圆布局以保持响应。` };
  return { name: "cose" };
}
/** Iterations for the force-directed layout: fewer as the graph grows. */
export function forceIterations(nodeCount: number): number {
  return nodeCount <= 60 ? 1000 : nodeCount <= 100 ? 600 : 300;
}

/** Elements are added to the canvas in chunks so a large graph does not freeze the UI. */
export function batches<T>(items: T[], size = 80): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < items.length; i += Math.max(1, size)) out.push(items.slice(i, i + Math.max(1, size)));
  return out;
}

/** Titles are drawn at this size and dropped by the renderer below `LABEL_MIN`. */
export const LABEL_FONT = 12;
export const LABEL_MIN = 9;
/**
 * Whether the titles drawn on the canvas can be read at this zoom. The renderer decides
 * per texture level (zoom × pixel ratio rounded up to a power of two), so titles stay
 * drawn, but small, down to half size and disappear below it.
 */
export function labelState(zoom: number, pixelRatio = 1): "readable" | "small" | "hidden" {
  const level = Math.pow(2, Math.ceil(Math.log2(Math.max(zoom * pixelRatio, 1e-6))));
  if (LABEL_FONT * level < LABEL_MIN) return "hidden";
  return zoom * LABEL_FONT < 10 ? "small" : "readable";
}

const TIMELINE_COLUMN = 170;
const TIMELINE_ROW = 84;
const validYear = (node: GraphNode) => {
  const year = Number(node.year);
  return Number.isInteger(year) && year > 1000 ? year : undefined;
};
function timelineYears(nodes: GraphNode[]): number[] {
  return [...new Set(nodes.map(validYear).filter((year): year is number => year !== undefined))].sort((a, b) => a - b);
}
/** Unknown years get their own column, set apart after the last year. */
const unknownColumn = (years: number[]) => years.length + (years.length ? 0.5 : 0);

/** Papers by year from left to right; papers of one year stack, centred on the time axis. */
export function timelinePositions(nodes: GraphNode[]): Record<string, { x: number; y: number }> {
  const years = timelineYears(nodes);
  const column = new Map(years.map((year, index) => [year, index]));
  const columnOf = (node: GraphNode) => {
    const year = validYear(node);
    return (year !== undefined ? column.get(year) : undefined) ?? unknownColumn(years);
  };
  const size = new Map<number, number>();
  for (const node of nodes) size.set(columnOf(node), (size.get(columnOf(node)) || 0) + 1);
  const used = new Map<number, number>();
  const out: Record<string, { x: number; y: number }> = {};
  for (const node of nodes) {
    const index = columnOf(node);
    const row = used.get(index) || 0;
    used.set(index, row + 1);
    out[node.id] = { x: index * TIMELINE_COLUMN, y: (row - ((size.get(index) || 1) - 1) / 2) * TIMELINE_ROW };
  }
  return out;
}
/**
 * How far an edge of the timeline bows away from the straight line between its ends
 * (an arc diagram). Citations bow over the line and derived relations under it, so the two
 * kinds do not cover each other; longer spans bow further. The sign follows the renderer,
 * which offsets to the left of the direction from source to target.
 */
export function arcDistance(
  source: { x: number; y: number },
  target: { x: number; y: number },
  side: "over" | "under",
): number {
  const dx = target.x - source.x;
  const dy = target.y - source.y;
  const height = Math.min(420, Math.max(40, Math.hypot(dx, dy) * 0.3));
  const over = dx < 0 || (dx === 0 && dy > 0) ? 1 : -1;
  return Math.round((side === "over" ? over : -over) * height);
}
/**
 * The area a force or concentric layout is spread over: the shape of the canvas, grown
 * until every paper has room for two lines of title. A wide canvas gets a wide layout
 * instead of a small square in its middle.
 */
export function layoutBox(
  nodeCount: number,
  width: number,
  height: number,
): { x1: number; y1: number; w: number; h: number } {
  const usableWidth = Math.max(200, width - 96);
  const usableHeight = Math.max(160, height - 96);
  const aspect = usableWidth / usableHeight;
  const needed = Math.sqrt((Math.max(1, nodeCount) * 150 * 110) / aspect);
  const h = Math.max(usableHeight, needed);
  return { x1: 0, y1: 0, w: Math.round(h * aspect), h: Math.round(h) };
}
/** The columns of the timeline, for its axis: the label of each and its x in the layout. */
export function timelineColumns(nodes: GraphNode[]): Array<{ label: string; x: number }> {
  const years = timelineYears(nodes);
  const columns = years.map((year, index) => ({ label: String(year), x: index * TIMELINE_COLUMN }));
  if (nodes.some((node) => validYear(node) === undefined))
    columns.push({ label: "年份未知", x: unknownColumn(years) * TIMELINE_COLUMN });
  return columns;
}
/**
 * Where the axis labels go on screen for the current zoom and pan. Labels that would
 * crowd each other are thinned out evenly; the first one is always kept.
 */
export function axisLabels(
  columns: Array<{ label: string; x: number }>,
  zoom: number,
  panX: number,
  minGap = 44,
): Array<{ label: string; left: number }> {
  const placed = columns.map((column) => ({ label: column.label, left: Math.round(column.x * zoom + panX) }));
  if (placed.length < 2) return placed;
  let closest = Infinity;
  for (let i = 1; i < placed.length; i += 1) closest = Math.min(closest, placed[i].left - placed[i - 1].left);
  const step = closest > 0 ? Math.max(1, Math.ceil(minGap / closest)) : placed.length;
  return placed.filter((_, index) => index % step === 0);
}

/* ------------------------------------------------------------------------------ colour */

/**
 * Topic colours. A network is an all-pairs form (any two nodes can be neighbours), for
 * which three categorical hues stay distinguishable for colour-blind readers; the fourth
 * topic onwards shares the neutral. Checked on the graph surfaces in both themes with the
 * palette validator (CVD ΔE ≥ 9.2, normal vision ≥ 20.9). Identity never rests on colour
 * alone: every node carries its title, and the legend and node list name the topic.
 */
export const topicPalette = {
  light: ["#2a78d6", "#eb6834", "#1baf7a"],
  dark: ["#3987e5", "#d95926", "#199e70"],
  /** "Other topics" and papers without a topic. */
  neutral: "#898781",
};
const TOPIC_SLOTS = topicPalette.light.length;

/**
 * Gives the largest topics a colour slot. A topic that already has a slot keeps it, so
 * expanding or filtering the graph never repaints it; free slots go to the largest
 * topics that have none.
 */
export function assignTopicSlots(
  topics: TopicGroup[],
  previous: Record<string, number> = {},
): Record<string, number> {
  const present = new Set(topics.map((topic) => topic.id));
  const slots: Record<string, number> = {};
  const taken = new Set<number>();
  for (const [id, slot] of Object.entries(previous))
    if (present.has(id) && slot >= 0 && slot < TOPIC_SLOTS && !taken.has(slot)) {
      slots[id] = slot;
      taken.add(slot);
    }
  for (const topic of topics) {
    if (topic.id in slots) continue;
    const free = [...Array(TOPIC_SLOTS).keys()].find((slot) => !taken.has(slot));
    if (free === undefined) break;
    slots[topic.id] = free;
    taken.add(free);
  }
  return slots;
}

export type LegendEntry = { id: string; label: string; color: string; count: number };
/** The topic legend: one entry per coloured topic, then everything else. */
export function topicLegend(
  topics: TopicGroup[],
  slots: Record<string, number>,
  theme: "light" | "dark",
  shownIds: Set<string>,
): LegendEntry[] {
  const palette = topicPalette[theme];
  const count = (topic: TopicGroup) => topic.nodes.filter((id) => shownIds.has(id)).length;
  const coloured = topics
    .filter((topic) => topic.id in slots)
    .sort((a, b) => slots[a.id] - slots[b.id])
    .map((topic) => ({ id: topic.id, label: topic.name, color: palette[slots[topic.id]], count: count(topic) }));
  const grouped = new Set(topics.flatMap((topic) => topic.nodes));
  const others = topics.filter((topic) => !(topic.id in slots)).reduce((sum, topic) => sum + count(topic), 0);
  const none = [...shownIds].filter((id) => !grouped.has(id)).length;
  const out: LegendEntry[] = coloured;
  if (others) out.push({ id: "other", label: "其他主题", color: topicPalette.neutral, count: others });
  if (none) out.push({ id: "none", label: "未取得主题", color: topicPalette.neutral, count: none });
  return out;
}
/** Fill colour of a node under topic colouring. */
export function topicColor(
  nodeId: string,
  topics: TopicGroup[],
  slots: Record<string, number>,
  theme: "light" | "dark",
): string {
  const topic = topics.find((group) => group.nodes.includes(nodeId));
  return topic && topic.id in slots ? topicPalette[theme][slots[topic.id]] : topicPalette.neutral;
}

/* -------------------------------------------------------------------------------- save */

/** The arguments of `graph.save`: nodes with their positions, citation edges, the view. */
export function savePayload(
  name: string,
  data: GraphData,
  positions: Record<string, { x: number; y: number } | undefined>,
  view: GraphView,
  id?: string,
): Row {
  const ids = new Set(data.nodes.map((node) => node.id));
  return {
    id,
    name,
    nodes: data.nodes.map((node) => ({ id: node.id, position: positions[node.id] ?? node.position })),
    // Only stored citation edges are saved; derived relations are recomputed from facts.
    edges: data.edges
      .filter((edge) => ids.has(edge.source) && ids.has(edge.target))
      .map((edge) => ({ source: edge.source, target: edge.target })),
    yearFrom: view.yearFrom,
    yearTo: view.yearTo,
    view,
  };
}
