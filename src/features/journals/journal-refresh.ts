import { errorText, type Row } from "../../shared/api.ts";

function identifiers(record: Row): string[] {
  return (Array.isArray(record.issns) ? record.issns : []).map((value: unknown) => String(value).replace(/-/g, "").toUpperCase());
}

export function sameJournal(left: Row, right: Row): boolean {
  if (left.id && left.id === right.id) return true;
  const a = identifiers(left), b = identifiers(right);
  if (a.some(id => b.includes(id))) return true;
  const name = (value: unknown) => String(value || "").normalize("NFKC").toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");
  return (!a.length || !b.length) && Boolean(name(left.name)) && name(left.name) === name(right.name);
}

/** Apply the completed Core record directly; background feedback never starts a new read. */
export function applyJournalRecords(detail: Row, records: Row[]): Row {
  if (!detail.journal) return detail;
  const current = detail.journal;
  const date = (record: Row) => Math.max(Date.parse(record.checkedAt || "") || 0, Date.parse(record.updatedAt || "") || 0);
  const match = records.filter(record => sameJournal(current, record) && date(record) >= date(current)).sort((a, b) => date(b) - date(a))[0];
  return match && match !== current ? { ...detail, journal: match } : detail;
}

export function journalFailureText(value: unknown): string {
  return errorText(value).replace(/Bearer\s+\S+/gi, "Bearer [已隐藏]")
    .replace(/((?:api[_-]?key|token|authorization|password)\s*[=:]\s*)[^\s,;]+/gi, "$1[已隐藏]")
    .replace(/[A-Za-z]:[\\/][^\r\n，；]+/g, "[本机路径已隐藏]").slice(0, 1200);
}

export function journalRefreshResult(payload: Row, owner: string | undefined, current: string | undefined) {
  if (!owner || payload.workspaceId !== owner || current !== owner) return undefined;
  const results: Row[] = Array.isArray(payload.results) ? payload.results : [];
  const records = results.map(result => result.record).filter((record): record is Row => Boolean(record?.id));
  const failures = results.filter(result => result.status !== "updated" && result.status !== "skipped")
    .map(result => journalFailureText(result.reason || result.error || result.message || "期刊查询未完成。"));
  if (Number(payload.failed || 0) > 0 && !failures.length) failures.push(journalFailureText(payload.reason || payload.error || payload.message || "期刊查询未完成。"));
  return { records, failures: [...new Set(failures)], updated: Number(payload.updated || 0), failed: Number(payload.failed || 0) };
}
