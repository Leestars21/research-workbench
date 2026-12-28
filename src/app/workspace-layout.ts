import type { Row } from "../shared/api.ts";

export type LayoutMode = "reading" | "research" | "agent";
export type LayoutView = {
  sidebarCollapsed: boolean;
  sidebarPinned: boolean;
  agentVisible: boolean;
  sideNote: boolean;
  leftWidth: number;
  agentWidth: number;
};
export type LayoutViews = Partial<Record<LayoutMode, LayoutView>>;

export function layoutMode(value: unknown, fallback: unknown = "research"): LayoutMode {
  const modes = ["reading", "research", "agent"];
  if (typeof value === "string" && modes.includes(value)) return value as LayoutMode;
  return typeof fallback === "string" && modes.includes(fallback) ? fallback as LayoutMode : "research";
}

export function defaultLayoutView(mode: LayoutMode, windowWidth = 1280): LayoutView {
  return {
    sidebarCollapsed: true,
    sidebarPinned: false,
    agentVisible: mode !== "reading",
    sideNote: false,
    leftWidth: 290,
    agentWidth: mode === "agent" ? Math.max(340, Math.min(windowWidth * 0.55, 720)) : 340,
  };
}

function restoredView(value: unknown, fallback: LayoutView): LayoutView {
  const row = value && typeof value === "object" && !Array.isArray(value) ? value as Row : {};
  const boolean = (key: keyof LayoutView) => typeof row[key] === "boolean" ? row[key] as boolean : fallback[key] as boolean;
  const width = (key: "leftWidth" | "agentWidth", min: number, max: number) =>
    typeof row[key] === "number" && Number.isFinite(row[key]) ? Math.max(min, Math.min(max, row[key])) : fallback[key];
  return {
    sidebarCollapsed: boolean("sidebarCollapsed"),
    sidebarPinned: boolean("sidebarPinned"),
    agentVisible: boolean("agentVisible"),
    sideNote: boolean("sideNote"),
    leftWidth: width("leftWidth", 170, 360),
    agentWidth: width("agentWidth", 260, 720),
  };
}

export function restoreLayoutViews(value: unknown, windowWidth = 1280): LayoutViews {
  const rows = value && typeof value === "object" && !Array.isArray(value) ? value as Row : {};
  const views: LayoutViews = {};
  for (const mode of ["reading", "research", "agent"] as const) {
    if (rows[mode] && typeof rows[mode] === "object" && !Array.isArray(rows[mode]))
      views[mode] = restoredView(rows[mode], defaultLayoutView(mode, windowWidth));
  }
  return views;
}

/** Legacy workspace fields are the latest view, including explicitly hidden panels. */
export function restoreCurrentLayoutView(workspace: Row, mode: LayoutMode, views: LayoutViews, windowWidth = 1280): LayoutView {
  const current: Row = { ...workspace };
  if (typeof workspace.contextSidebarVisible === "boolean") current.sidebarCollapsed = !workspace.contextSidebarVisible;
  if (typeof workspace.contextSidebarPinned === "boolean") current.sidebarPinned = workspace.contextSidebarPinned;
  if (typeof workspace.contextSidebarWidth === "number") current.leftWidth = workspace.contextSidebarWidth;
  return restoredView(current, views[mode] || defaultLayoutView(mode, windowWidth));
}

/** Clamp rendered columns without changing the user's stored widths or panel visibility. */
export function resolvePaneWidths({ width, left, agent, showLeft, showAgent, pdf }: {
  width: number; left: number; agent: number; showLeft: boolean; showAgent: boolean; pdf: boolean;
}) {
  const available = Math.max(0, width - 72);
  const mainMinimum = Math.min(pdf ? 520 : 420, available * (showLeft || showAgent ? 0.55 : 1));
  let leftWidth = showLeft ? Math.max(0, left) : 0;
  let agentWidth = showAgent ? Math.max(0, agent) : 0;
  const sideBudget = Math.max(0, available - mainMinimum);
  const desired = leftWidth + agentWidth;
  if (desired > sideBudget && desired > 0) {
    leftWidth *= sideBudget / desired;
    agentWidth *= sideBudget / desired;
  }
  return { left: leftWidth, agent: agentWidth, main: Math.max(0, available - leftWidth - agentWidth) };
}
