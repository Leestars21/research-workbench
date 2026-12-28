import type { Row } from "../../shared/api.ts";

export function journalDate(value: unknown): string {
  if (typeof value !== "string" || !value || !Number.isFinite(Date.parse(value))) return "尚未更新";
  return new Date(value).toLocaleDateString("zh-CN", { timeZone: "Asia/Shanghai" });
}

export function impactFactorText(record: Row | undefined): string {
  const impact = record?.impactFactor;
  if (typeof impact?.value === "number" && Number.isFinite(impact.value))
    return `${impact.value} · ${impact.year || "年份待核验"}年${impact.yearKind === "source-label" ? "（来源标注年份）" : ""}`;
  return record?.impactFactorStatus === "not-applicable" ? "不适用" : "尚未确认";
}

export function journalIsStale(record: Row, days = 30): boolean {
  const date = Date.parse(record.checkedAt || "");
  return !Number.isFinite(date) || Date.now() - date > days * 86400000;
}
