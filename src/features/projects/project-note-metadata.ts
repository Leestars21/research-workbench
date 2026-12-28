import type { ProjectContextBundle } from "../../shared/contracts";

export type NoteMetadataStatus = "metadata-matches" | "changed" | "unavailable" | "unknown";
export type NoteMetadataRequest = {
  workspaceId: string; projectId: string; sourceKey: string; noteId: string;
  expectedUpdatedAt: string; expectedLifecycle: string;
};
const record = (value: unknown): value is Record<string, unknown> => value !== null && typeof value === "object" && !Array.isArray(value);
const validId = (value: unknown): value is string => typeof value === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(value);
const validTime = (value: unknown): value is string => typeof value === "string" && value.length <= 128 &&
  /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.test(value) && Number.isFinite(Date.parse(value));
const validLifecycle = (value: unknown): value is string => typeof value === "string" &&
  (value === "" || /^[A-Za-z0-9_-]{1,128}:(restored|deleted|purged)$/.test(value));

/** Only a unique saved source in the current project's frozen snapshot can be checked. */
export function historicalNoteMetadataRequest(bundle: ProjectContextBundle, source: ProjectContextBundle["sources"][number],
  workspaceId: unknown, projectId: unknown): NoteMetadataRequest | undefined {
  if (!validId(workspaceId) || !validId(projectId) || !record(bundle) || !record(source) ||
    bundle.bundleKind !== "project" || bundle.version !== 1 || bundle.projectId !== projectId ||
    !record(bundle.snapshot) || bundle.snapshot.version !== 1 || bundle.snapshot.workspaceId !== workspaceId ||
    bundle.snapshot.projectId !== projectId || source.sourceKind !== "note" || source.projectId !== projectId || !validId(source.sourceId)) return;
  const noteId = source.sourceId, sourceKey = `project:${projectId}:note:${noteId}`;
  if (source.sourceKey !== sourceKey || !Array.isArray(bundle.sources) || !Array.isArray(bundle.snapshot.sources) ||
    bundle.sources.filter(item => record(item) && item.sourceKey === sourceKey).length !== 1) return;
  const saved = bundle.snapshot.sources.filter(item => record(item) && item.sourceKey === sourceKey);
  if (saved.length !== 1 || !record(saved[0])) return;
  const original = saved[0], version = source.version, savedVersion = original.version;
  if (original.sourceKind !== "note" || original.sourceId !== noteId || original.projectId !== projectId ||
    !record(version) || !record(savedVersion) || !validTime(version.updatedAt) || !validLifecycle(version.lifecycle) ||
    savedVersion.updatedAt !== version.updatedAt || savedVersion.lifecycle !== version.lifecycle) return;
  return { workspaceId, projectId, sourceKey, noteId, expectedUpdatedAt: version.updatedAt, expectedLifecycle: version.lifecycle };
}

export function noteMetadataStatus(response: unknown): NoteMetadataStatus {
  if (!record(response) || Object.keys(response).length !== 1 || typeof response.status !== "string") return "unknown";
  return ["metadata-matches", "changed", "unavailable", "unknown"].includes(response.status)
    ? response.status as NoteMetadataStatus : "unknown";
}

/** A transient per-source check; no saved evidence is mutated or cached. */
export function createNoteMetadataVerifier(currentWorkspace: () => string | undefined,
  call: (workspaceId: string, op: string, args: NoteMetadataRequest) => Promise<unknown>, changed: () => void) {
  let alive = true, generation = 0, bundleOwner: unknown, sourceOwner: unknown, scopeKey = "";
  let request: NoteMetadataRequest | undefined, status: NoteMetadataStatus = "unknown", pending = false;
  function invalidate() { generation++; status = "unknown"; pending = false; }
  return {
    scope(bundle: unknown, source: unknown, next: NoteMetadataRequest | undefined) {
      const key = next ? JSON.stringify(next) : "";
      if (bundle !== bundleOwner || source !== sourceOwner || key !== scopeKey) invalidate();
      bundleOwner = bundle; sourceOwner = source; scopeKey = key; request = next;
    },
    view: () => ({ status, pending, eligible: Boolean(request) }),
    activate() { alive = true; },
    invalidate() { invalidate(); if (alive) changed(); },
    dispose() { alive = false; invalidate(); },
    async verify() {
      if (!alive || pending || !request || currentWorkspace() !== request.workspaceId) return;
      const args = { ...request }, ticket = ++generation;
      pending = true; status = "unknown"; changed();
      let result: NoteMetadataStatus = "unknown";
      try { result = noteMetadataStatus(await call(args.workspaceId, "projects.knowledge.note.metadata.verify", args)); }
      catch { /* Transport and Core failures have the same bounded unknown result. */ }
      if (!alive || ticket !== generation || currentWorkspace() !== args.workspaceId) return;
      status = result; pending = false; changed();
    },
  };
}
