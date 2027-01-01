import { callInWorkspace, getWorkspaceIdentity } from "../../../shared/api";
import type { Format, Library, Preview } from "../local-library-service";
import { preview, sha256, type Formatted, type Kind } from "./preview.mjs";

export type ExportFormat = Format | Kind;
export type Result = { raw: Preview } | { formatted: Formatted; kind: Kind };
export const exportFormats: Record<ExportFormat, string> = {
  bibliography: "参考文献表", citation: "文内引文", ris: "RIS", bibtex: "BibTeX", "csl-json": "CSL JSON",
};
export const rawNames = { ris: "references.ris", bibtex: "references.bib", "csl-json": "references.json" };

async function render(workspace: string, request: Record<string, unknown>, signal: AbortSignal) {
  signal.throwIfAborted();
  const requestId = crypto.randomUUID();
  const cancel = () => {
    if (workspace === getWorkspaceIdentity()) {
      void callInWorkspace(workspace, "localLibrary.csl.cancel", { requestId }).catch(() => {});
    }
  };
  signal.addEventListener("abort", cancel, { once: true });
  try {
    return await callInWorkspace(workspace, "localLibrary.csl.render", { requestId, request });
  } finally {
    signal.removeEventListener("abort", cancel);
  }
}

export async function loadExport(input: {
  workspaceId: string; library: Library; ids: string[]; format: ExportFormat; style: string; locale: string;
}, signal: AbortSignal): Promise<Result> {
  const { workspaceId, library, ids, format, style, locale } = input;
  signal.throwIfAborted();
  if (format === "bibliography" || format === "citation") {
    const formatted = await preview({ selectedIds: ids, style, locale: locale || undefined }, {
      getRaw: (_, args) => library.preview(args.format, args.selectedIds),
      render: (request, token) => render(workspaceId, request, token),
    }, signal);
    return { kind: format, formatted };
  }
  const raw = await library.preview(format, ids);
  signal.throwIfAborted();
  if (!raw.content.trim() || await sha256(raw.content) !== raw.contentSha256) throw Error("CSL_INVALID_SNAPSHOT");
  return { raw };
}

export function failure(reason: unknown, formatted: boolean) {
  if (!formatted) return "原始预览未通过核对或读取失败，请刷新本地库后重试。";
  const message = reason instanceof Error ? reason.message : reason;
  const code = typeof message === "string" && /^CSL_[A-Z_]+$/.test(message) ? message : "CSL_PREVIEW_FAILED";
  let detail = "无法生成引文，请检查选择范围和样式。";
  if (code === "CSL_INSTALLATION_REQUIRED") detail = "未配置可信的本地引文引擎。";
  if (code === "CSL_UNSAFE_PATH") detail = "本地引擎路径不安全。";
  if (code.startsWith("CSL_MISSING_")) detail = "本地引擎或所需资源缺失。";
  if (code.startsWith("CSL_CHANGED_")) detail = "本地引擎或资源与锁定版本不符。";
  return detail + "可在导出格式中选择 RIS、BibTeX 或 CSL JSON。" + code;
}
