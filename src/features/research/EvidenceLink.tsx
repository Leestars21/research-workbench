import type { Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { evidenceLocation } from "./evidence-ref.ts";

/**
 * Opens the page a piece of evidence is on. Only a page Core confirmed for the current
 * PDF is a link; anything else is shown as text together with the reason.
 */
export async function openEvidence(host: WorkbenchHost, item: Row, quote?: string) {
  const location = evidenceLocation(item);
  if (!location.linkable || !location.page) return;
  const target = { page: location.page, quote: quote ?? (item.quote ? String(item.quote) : undefined) };
  if (location.ref) {
    host.openAttachment(location.ref, target);
    return;
  }
  // The paper is known but not which of its PDFs the page belongs to: the user decides.
  const picked = await host.pickAttachment(String(item.paperId), "用于打开这段原文所在的页");
  if (picked) host.openAttachment(picked, target);
}

export function EvidenceLink({
  host,
  item,
  quote,
}: {
  host?: WorkbenchHost;
  item: Row;
  quote?: string;
}) {
  const location = evidenceLocation(item);
  if (location.linkable && host)
    return (
      <button
        type="button"
        className="evidence-page"
        title={`${location.statusText}。点击在阅读器中打开该页。`}
        onClick={() => void openEvidence(host, item, quote)}
      >
        {location.pageText}
      </button>
    );
  return (
    <span className="evidence-page-text" title={location.statusText}>
      {location.pageText}
    </span>
  );
}
