/**
 * Saving a text file through the shell's save dialog and copying to the clipboard.
 * Uses Tauri, so it is only imported by components, never by the tested logic modules.
 */
import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { call, getWorkspaceIdentity } from "../../shared/api";

/** Asks where to save, then writes the file. Returns the path, or "" when the user cancels. */
export async function saveTextFile(
  name: string,
  text: string,
  kind: "md" | "json",
): Promise<string> {
  const outputs = await call("directories.outputs.get");
  const directory = outputs.paths?.summaries;
  const path = await save({
    defaultPath: typeof directory === "string" && directory ? `${directory.replace(/[\\/]+$/, "")}/${name}` : name,
    filters: [
      { name: kind === "md" ? "Markdown" : "JSON", extensions: [kind] },
    ],
  });
  if (!path) return "";
  await invoke("export_file", {
    path,
    content: Array.from(new TextEncoder().encode(text)),
    workspaceId: getWorkspaceIdentity(),
  });
  return path;
}

export async function copyText(text: string) {
  if (!navigator.clipboard?.writeText)
    throw new Error("当前窗口未提供剪贴板写入，请改用“导出”。");
  await navigator.clipboard.writeText(text);
}
