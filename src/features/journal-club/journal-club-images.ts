import type { JournalClubAsset } from "./journal-club-model.ts";

export type CropPoint = { x: number; y: number };
export type CropRectangle = { x: number; y: number; width: number; height: number };

export function cropRectangle(start: CropPoint, end: CropPoint, size: { width: number; height: number }): CropRectangle | null {
  if (![start.x, start.y, end.x, end.y, size.width, size.height].every(Number.isFinite) || size.width <= 0 || size.height <= 0) return null;
  const clamp = (value: number, maximum: number) => Math.max(0, Math.min(value, maximum));
  const x1 = clamp(Math.min(start.x, end.x), size.width), x2 = clamp(Math.max(start.x, end.x), size.width);
  const y1 = clamp(Math.min(start.y, end.y), size.height), y2 = clamp(Math.max(start.y, end.y), size.height);
  return x2 - x1 >= 3 && y2 - y1 >= 3 ? { x: x1, y: y1, width: x2 - x1, height: y2 - y1 } : null;
}
export function pdfCropRectangle(rect: CropRectangle, convert: (x: number, y: number) => number[]) {
  const points = [[rect.x, rect.y], [rect.x + rect.width, rect.y], [rect.x, rect.y + rect.height], [rect.x + rect.width, rect.y + rect.height]].map(([x, y]) => convert(x, y));
  if (points.some(point => point.length !== 2 || !point.every(Number.isFinite))) throw Error("选区无法转换为实际 PDF 坐标。");
  return [Math.min(...points.map(point => point[0])), Math.min(...points.map(point => point[1])), Math.max(...points.map(point => point[0])), Math.max(...points.map(point => point[1]))];
}
export function viewportCropRectangle(rect: CropRectangle, display: { width: number; height: number }, view: { width: number; height: number }) {
  if (![display.width, display.height, view.width, view.height].every(Number.isFinite) || display.width <= 0 || display.height <= 0 || view.width <= 0 || view.height <= 0)
    throw Error("PDF 画布尺寸已变化，请重新选择裁剪区域。");
  return { x: rect.x * view.width / display.width, y: rect.y * view.height / display.height, width: rect.width * view.width / display.width, height: rect.height * view.height / display.height };
}
export async function verifiedImageBytes(asset: JournalClubAsset, expectedHash?: string | null) {
  if (!["image/png", "image/jpeg", "image/webp"].includes(asset.mime) || typeof asset.base64 !== "string" || asset.bytes < 1 || asset.bytes > 20 * 1024 * 1024 || !Number.isInteger(asset.width) || !Number.isInteger(asset.height) || asset.width < 1 || asset.height < 1)
    throw Error("图片预览回执的格式或尺寸无效。");
  const bytes = Uint8Array.from(atob(asset.base64), character => character.charCodeAt(0));
  if (bytes.byteLength !== asset.bytes) throw Error("图片预览字节数与保存记录不一致。");
  const digest = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)), value => value.toString(16).padStart(2, "0")).join("");
  if (digest !== asset.sha256 || (expectedHash && digest !== expectedHash)) throw Error("图片预览内容与原候选校验值不一致。");
  return bytes;
}
