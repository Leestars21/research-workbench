import type { Row } from "./api.ts";

export const functionWorkingDirectoriesKey = "functionWorkingDirectories";
export type ExecutionDirectoryFeature = "research" | "automation";
export type WorkingDirectorySource = "history" | "task" | "project" | "feature" | "global" | "workspace" | "unknown";

/** An origin selects the business default; purposes support older unclassified requests. */
export function executionDirectoryFeature(origin?: { module?: string }, purpose = ""): ExecutionDirectoryFeature | undefined {
  if (origin?.module === "automation" || origin?.module === "tasks") return "automation";
  if (origin?.module === "research") return "research";
  if (/自动化|定时任务|automation|scheduled task/i.test(purpose)) return "automation";
  if (/文献调研|文献发现|literature discovery|research role/i.test(purpose)) return "research";
  return undefined;
}

/** Historical tasks retain their directory; these layers only choose directories for new tasks. */
export function resolveWorkingDirectory({ historicalDirectory, taskDirectory, projectDirectory, feature, settings = {}, workspaceDirectory }: {
  historicalDirectory?: string;
  taskDirectory?: string;
  projectDirectory?: string;
  feature?: string;
  settings?: Row;
  workspaceDirectory?: string;
}): { path?: string; source: WorkingDirectorySource } {
  const layers: [WorkingDirectorySource, unknown][] = [
    ["history", historicalDirectory], ["task", taskDirectory], ["project", projectDirectory],
    ["feature", feature === "research" || feature === "automation" ? settings[functionWorkingDirectoriesKey]?.[feature] : undefined],
    ["global", settings.agentWorkingDirectory], ["workspace", workspaceDirectory],
  ];
  for (const [source, value] of layers) {
    if (typeof value === "string" && value.trim()) return { path: value.trim(), source };
  }
  return { source: "unknown" };
}
