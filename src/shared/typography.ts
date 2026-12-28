/** Saved per-workspace interface size; PDF zoom remains independent. */
export const uiFontSizeKey = "uiFontSize";
export const uiFontSizeOptions = [
  { value: 14, label: "标准（14 px）" },
  { value: 15, label: "舒适（15 px）" },
  { value: 16, label: "大字（16 px）" },
] as const;
export type UiFontSize = (typeof uiFontSizeOptions)[number]["value"];

export function parseUiFontSize(value: unknown): UiFontSize {
  if (value === 15 || value === "15") return 15;
  if (value === 16 || value === "16") return 16;
  return 14;
}

type TypographyTarget = { style: { setProperty(name: string, value: string): void } };

/** Applies saved preferences or a temporary settings preview without writing any settings. */
export function applyTypography(target: TypographyTarget, settings: Record<string, unknown>): void {
  target.style.setProperty("--ui-font-size", `${parseUiFontSize(settings[uiFontSizeKey])}px`);
}
