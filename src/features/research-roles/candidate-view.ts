import type { Row } from "../../shared/api.ts";

export const inventoryProofLifetime = 5 * 60 * 1000;
export function normalizedCandidateDoi(value: unknown): string {
  let doi = String(value || "").trim().replace(/^<|>$/g, "").toLowerCase().replace(/^doi:\s*/, "").replace(/^(?:https?:\/\/)?(?:dx\.)?doi\.org\//, "").trim().replace(/[.,;]+$/, "");
  while (doi.endsWith(")") && (doi.match(/\)/g)?.length || 0) > (doi.match(/\(/g)?.length || 0)) doi = doi.slice(0, -1);
  return doi;
}
export function inventoryProof(run: Row, clock = Date.now()) {
  const snapshot = run.librarySnapshot || {}, final = run.libraryAudit?.finalVersionCheck;
  const scanned = Date.parse(snapshot.checkedAt || ""), checked = Date.parse(final?.checkedAt || "");
  const latest = Number.isFinite(checked) && (!Number.isFinite(scanned) || checked >= scanned) ? final : undefined;
  const at = latest?.checkedAt || snapshot.checkedAt || run.libraryAudit?.checkedAt;
  const age = clock - Date.parse(at || "");
  const fresh = Number.isFinite(age) && age >= 0 && age <= inventoryProofLifetime;
  return { verified: fresh && snapshot.complete === true && snapshot.inventoryVerified === true && Number.isSafeInteger(snapshot.libraryVersion) && latest?.verified !== false,
    fresh, checkedAt: at, error: latest?.verified === false ? latest.error : snapshot.error || run.libraryAudit?.error };
}
export function candidateFacts(paper: Row, verified = true): string[] {
  const states = paper.literatureStates || [], facts: string[] = [];
  if (paper.inLibrary || states.includes("already-in-library")) facts.push("已收录");
  if (paper.previouslyRead || paper.fullTextRead || states.includes("already-read") || states.includes("previously-read")) facts.push("已读");
  if (paper.previouslyRecommended || states.includes("previously-recommended")) facts.push("曾推荐");
  if (paper.userDecision?.action === "exclude" || states.includes("user-excluded")) facts.push("长期排除");
  if (paper.possibleDuplicate || states.includes("suspected-duplicate")) facts.push("疑似重复");
  if (!verified || paper.libraryStatus === "unverified" || paper.noveltyVerified === false && paper.screeningStatus === "identity-pending") facts.push("库存未核实");
  if (!facts.length) facts.push("库外候选");
  return facts;
}
export function filterRoleCandidates(items: Row[], filter: string, text: string, verified: boolean): Row[] {
  const query = text.trim().toLocaleLowerCase();
  return items.filter(p => (!query || [p.title, p.venue, p.year, p.screeningReason].join(" ").toLocaleLowerCase().includes(query))
    && (filter === "all" || filter === "new" && verified && p.selected === true && !p.inLibrary && p.userDecision?.action !== "exclude"
      || filter === "keep" && p.userDecision?.action === "keep" || filter === "library" && p.inLibrary
      || filter === "pending" && (p.possibleDuplicate || p.noveltyVerified !== true || p.userDecision?.action === "pending")
      || filter === "excluded" && (p.screeningStatus === "excluded" || ["ignore", "exclude"].includes(p.userDecision?.action))));
}
