import type { Row } from "./api";

export type ResearchSearchChannel = "web" | "scholarly" | "metadata" | "doi" | "oa" | "local";
export type ResearchSearchService = {
  id: string;
  name: string;
  kind: "openalex" | "crossref" | "json-web";
  url: string;
  enabled: boolean;
  channels: ResearchSearchChannel[];
  hasKey?: boolean;
  secretBackend?: string;
  fullTextAccess?: false;
  cost: null;
};
export type ResearchSearchRequest = {
  query: string;
  channels?: ResearchSearchChannel[];
  providerIds?: string[];
  maxResults?: number;
  maxRequests?: number;
  timeoutMs?: number;
  maxRetries?: number;
  runId?: string;
};
export type ResearchSearchResult = {
  runId: string;
  query: string;
  channels: ResearchSearchChannel[];
  state: "completed" | "partial" | "failed" | "cancelled";
  items: Row[];
  failures: Row[];
  sources: Row[];
  usage: { actualRequests: number; retries: number; estimatedCost: null; currency: null };
  access: { fullTextRetrieved: false };
  stopReason: "cancelled" | "request-budget" | "sources-exhausted";
  papersAdopted: false;
};
