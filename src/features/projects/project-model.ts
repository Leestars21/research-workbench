export type ProjectRecord = { id: string; name: string; description?: string; question?: string; paperIds?: string[]; noteIds?: string[]; sessionIds?: string[]; updatedAt?: string };

export function projectLinks(project: ProjectRecord | undefined, key: "paperIds" | "noteIds" | "sessionIds"): string[] {
  return Array.isArray(project?.[key]) ? [...new Set(project[key]!.filter(value => typeof value === "string" && value.trim()))] : [];
}

export function projectPaperScope(project: ProjectRecord | undefined): { kind: "papers"; items: string[] } {
  return { kind: "papers", items: projectLinks(project, "paperIds") };
}

export function associateProjectRecords(current: string[] | undefined, incoming: string[]): string[] {
  return [...new Set([...(Array.isArray(current) ? current : []), ...incoming].filter(value => typeof value === "string" && value.trim()))];
}
