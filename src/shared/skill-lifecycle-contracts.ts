import type { Row } from "./api";

export type SkillSource = {
  kind: "directory" | "zip" | "github" | "codex";
  path?: string;
  repository?: string;
  subdirectory?: string;
  skillPath?: string;
  revision?: string;
  resolvedCommit?: string;
  archiveHash?: string;
  mode?: "managed" | "shared";
};
export type SkillLifecycleStatus = "ready" | "source-changed" | "source-missing" | "invalid";
export type SkillProvenance = {
  sourceKind: string | null;
  sourceUri: string | null;
  sourcePath: string | null;
  subdirectory: string | null;
  author: unknown;
  license: unknown;
  licenseStatus?: "declared" | "file-present" | "unknown";
  licenseFiles?: { path: string; sha256: string }[];
  upstreamRef: string | null;
  upstreamCommit: string | null;
  importedAt: string | null;
  contentHash: string;
  localModified: boolean | null;
  adaptedFrom?: string | null;
};
export type SkillImportPreview = {
  preview: Row;
  previewFingerprint: string;
  inventory: Row[];
  metadata: Row | null;
  validation: { ok: boolean; errors: string[]; warnings: string[] };
  duplicates: Row[];
  source: SkillSource;
  provenance: SkillProvenance;
  dependencies: Row;
  permissions: Row;
};
export type SkillUpstreamPreview = {
  updatePreview: Row;
  updateFingerprint: string;
  diff: Row[];
  conflicts: Row[];
  candidate: SkillImportPreview;
  changed: boolean;
  installed: false;
  currentVersionPreserved: true;
};
export type SkillFileEditPreview = {
  editPreview: Row;
  editFingerprint: string;
  changes: Row[];
  validation: Row;
  manifest: Row;
};
export type SkillReviewGuard = { id: string; expectedRevision: number; expectedTreeHash: string; workspaceId?: string };
