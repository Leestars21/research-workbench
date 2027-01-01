import type { Preview } from "../local-library-service";

export type Kind = "bibliography" | "citation";
export type FileFormat = "txt" | "html" | "rtf";
export type Formatted = Record<Kind, readonly { id: string; text: string; html: string; rtf: string }[]> & {
  style: { key: string; label: string; updated: string };
  locale: string; sourceSha256: string; notices: readonly string[]; losses: Preview["losses"];
};
export function sha256(text: string): Promise<string>;
export function preview(
  input: { selectedIds: string[]; style: string; locale?: string },
  host: {
    getRaw(op: "localLibrary.export.preview", args: { format: "csl-json"; selectedIds: string[] }): Promise<Preview>;
    render(request: Record<string, unknown>, signal: AbortSignal): Promise<unknown>;
  }, signal: AbortSignal,
): Promise<Formatted>;
export function fileFor(result: Formatted, kind: Kind, format: FileFormat): Promise<{ name: string; content: string; sha256: string }>;
