import type { Row } from "./api.ts";

export type BusinessOrigin = { module: string; objectId?: string; projectId?: string; cwd?: string };
export type ReadingMessageScope = {
  sessionId: string;
  summaryId: string;
  summaryVersion: number;
  inputFingerprint: string;
  messageRefs: Row[];
};
/** A task grant. Core compares this with the persisted run before any tool executes. */
export type BusinessToolScope = {
  formatVersion: 1;
  workspaceId: string;
  origin: BusinessOrigin;
  toolIds: string[];
  /** New research data contracts are versioned so older retained artifacts still reopen. */
  artifactDataVersion?: 1;
  paperIds?: string[];
  projectId?: string;
  /** Exact selected project sources; subsequent retrieval cannot switch to auto/all. */
  projectScope?: Row;
  /** Ordinary reading binds the exact Core catalogue and selected attachments. */
  readingSelection?: Row;
  readingFingerprint?: string;
  /** Frozen saved-summary references authorize local navigation, never paper evidence. */
  readingSession?: ReadingMessageScope;
  object?: { kind: string; id: string; expectedUpdatedAt?: string | null; expectedVersion?: number; expectedFingerprint?: string };
  allowNetwork: boolean;
  maxCalls: number;
};
export type BusinessToolDefinition = {
  id: string; name: string; description: string; inputSchema: Row; outputSchema: Row;
  effect: "read" | "proposal" | "staging"; requiresReview: boolean; network: boolean;
};
export type BusinessToolReceipt = {
  formatVersion: 1; runId: string; workspaceId: string; callId: string; toolId: string;
  state: "completed" | "failed"; startedAt: string; completedAt: string;
  arguments: Row; result?: Row; error?: { code: string; message: string };
  fingerprint?: string;
};
export type BusinessArtifactKind = "skill-discovery" | "deep-research" | "report" | "literature-qa" | "literature-review" | "evidence-matrix" | "research-graph" | "journal-club" | "project-report";
export type BusinessSource = { id: string; url?: string; title?: string; accessedAt?: string; verification: "retrieved" | "unverified"; detail?: string };
/** Identity is assigned by the runtime/Core, never accepted from model output. */
export type BusinessArtifact = {
  fingerprint?: string;
  formatVersion: 1; kind: BusinessArtifactKind; workspaceId: string; runId: string;
  origin: BusinessOrigin; data: Row; sources: BusinessSource[];
};
export type BusinessRequestFields = { businessTools?: BusinessToolScope; artifactType?: BusinessArtifactKind };
/** Trusted runtime argument; never part of a persisted request or model tool output. */
export type BusinessToolTurn = { runId: string; round: number };
export type BusinessResultFields = { toolTrace?: BusinessToolReceipt[]; artifacts?: BusinessArtifact[]; artifactError?: string; toolMode?: "controlled-text" | "native" };
export type BusinessArtifactReview = {
  workspaceId: string; runId: string; artifactFingerprint: string; candidateId?: string | null;
  decision: "rejected" | "continue-requested" | "import-reviewed" | "imported" | "accepted";
  target?: { kind: "skill"; id: string; expectedRevision: number; expectedTreeHash: string } | { kind: "note"; id: string; expectedUpdatedAt: string; projectId?: string }
    | { kind: "evidence-matrix"; fields: boolean; cells: Array<{ id: string; expectedUpdatedAt: string }> }
    | { kind: "research-graph"; id: string; expectedUpdatedAt: string; expectedFingerprint: string; mode?: "create" | "update" }
    | { kind: "journal-club"; id: string; expectedRevision: number; expectedUpdatedAt: string } | null;
  receipt: Row | null; reviewedAt: string; fingerprint: string;
};

export const businessArtifactKinds: BusinessArtifactKind[] = ["skill-discovery", "deep-research", "report", "literature-qa", "literature-review", "evidence-matrix", "research-graph", "journal-club", "project-report"];
