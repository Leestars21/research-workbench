/** Small formatters shared by the settings panels. No React and no Tauri imports. */

function pad(value: number): string {
  return String(value).padStart(2, "0");
}

/** Local date and time of an ISO timestamp, `YYYY-MM-DD HH:mm`. Empty for a missing value. */
export function formatTime(value: unknown): string {
  if (typeof value !== "string" || !value) return "";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function formatDuration(milliseconds: unknown): string {
  const value = Number(milliseconds);
  if (!Number.isFinite(value) || value < 0) return "";
  if (value < 1000) return `${Math.round(value)} 毫秒`;
  return `${(value / 1000).toFixed(value < 10_000 ? 1 : 0)} 秒`;
}

export function formatBytes(bytes: unknown): string {
  const value = Number(bytes);
  if (!Number.isFinite(value) || value < 0) return "";
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
  if (value < 1024 * 1024 * 1024)
    return `${(value / 1024 / 1024).toFixed(1)} MB`;
  return `${(value / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

/** A number for display; a missing value stays "未知" instead of becoming 0. */
export function formatCount(value: unknown): string {
  return typeof value === "number" && Number.isFinite(value)
    ? String(value)
    : "未知";
}

/**
 * Looks a key up among the entries a table was written with. A key that only exists on
 * every object, such as "toString", is not an entry.
 */
export function own<T>(table: Record<string, T>, key: unknown): T | undefined {
  return typeof key === "string" && Object.hasOwn(table, key)
    ? table[key]
    : undefined;
}
