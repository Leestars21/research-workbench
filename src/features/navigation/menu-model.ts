/**
 * The application menu: what it contains and how the keyboard moves through it.
 * Pure logic, imported directly by tests. Command ids are the ones the shell understands.
 */
export type MenuEntry =
  | { id: string; label: string; shortcut?: string }
  | { separator: true };
export type MenuGroup = {
  id: string;
  label: string;
  /** Letter that opens the menu with Alt. */
  mnemonic: string;
  entries: MenuEntry[];
};

const line: MenuEntry = { separator: true };

export const menuGroups: MenuGroup[] = [
  {
    id: "file",
    label: "文件",
    mnemonic: "f",
    entries: [
      { id: "file.open-pdf", label: "打开 PDF…", shortcut: "Ctrl+O" },
      { id: "file.open-workspace", label: "打开工作区…" },
      { id: "file.open-recent", label: "最近的工作区…" },
      line,
      { id: "file.import-configuration", label: "导入科研配置…" },
      { id: "file.export", label: "导出当前笔记或回答…" },
      line,
      { id: "file.preferences", label: "设置…", shortcut: "Ctrl+," },
      line,
      { id: "file.exit", label: "退出" },
    ],
  },
  {
    id: "edit",
    label: "编辑",
    mnemonic: "e",
    entries: [
      { id: "edit.undo", label: "撤销", shortcut: "Ctrl+Z" },
      { id: "edit.redo", label: "重做", shortcut: "Ctrl+Y" },
      line,
      { id: "edit.cut", label: "剪切", shortcut: "Ctrl+X" },
      { id: "edit.copy", label: "复制", shortcut: "Ctrl+C" },
      { id: "edit.paste", label: "粘贴", shortcut: "Ctrl+V" },
      { id: "edit.select-all", label: "全选", shortcut: "Ctrl+A" },
      line,
      { id: "edit.find", label: "查找…", shortcut: "Ctrl+F" },
    ],
  },
  {
    id: "view",
    label: "视图",
    mnemonic: "v",
    entries: [
      { id: "view.reading", label: "阅读模式" },
      { id: "view.research", label: "研究模式" },
      { id: "view.agent", label: "Agent 模式" },
      line,
      { id: "view.sidebar", label: "显示或隐藏侧栏", shortcut: "Ctrl+B" },
      { id: "view.agent-panel", label: "显示或隐藏 Agent 面板" },
      { id: "view.bottom-panel", label: "显示或隐藏任务详情" },
      line,
      { id: "view.zoom-in", label: "放大", shortcut: "Ctrl+=" },
      { id: "view.zoom-out", label: "缩小", shortcut: "Ctrl+-" },
      { id: "view.zoom-reset", label: "重置缩放", shortcut: "Ctrl+0" },
      line,
      { id: "view.reset-layout", label: "重置布局" },
      { id: "view.fullscreen", label: "全屏", shortcut: "F11" },
    ],
  },
  {
    id: "tools",
    label: "工具",
    mnemonic: "t",
    entries: [
      { id: "tools.discovery", label: "文献发现" },
      { id: "tools.evidence", label: "证据分析" },
      { id: "tools.graph", label: "引用图谱" },
      { id: "tools.summaries", label: "AI 总结" },
      line,
      { id: "tools.skills", label: "科研 Skills" },
      { id: "tools.tasks", label: "定时任务" },
      line,
      { id: "tools.diagnostics", label: "连接诊断" },
      { id: "tools.mcp-access", label: "外部 MCP 访问（已关闭）" },
      { id: "tools.mcp-revoke", label: "撤销本次 MCP 访问" },
    ],
  },
  {
    id: "help",
    label: "帮助",
    mnemonic: "h",
    entries: [
      { id: "help.getting-started", label: "快速入门" },
      { id: "help.guide", label: "使用指南" },
      { id: "help.shortcuts", label: "键盘快捷键" },
      { id: "help.troubleshooting", label: "故障排查" },
      line,
      { id: "help.about", label: "关于 Research Workbench" },
    ],
  },
];

export function isCommand(
  entry: MenuEntry,
): entry is { id: string; label: string; shortcut?: string } {
  return "id" in entry;
}
/** Commands of a menu in order, without separators. */
export function commandsOf(group: MenuGroup) {
  return group.entries.filter(isCommand);
}

/** Where arrow keys, Home and End move within a list of `count` items; -1 means none yet. */
export function moveIndex(count: number, current: number, key: string) {
  if (count <= 0) return -1;
  if (key === "Home") return 0;
  if (key === "End") return count - 1;
  if (key === "ArrowDown") return current < 0 ? 0 : (current + 1) % count;
  if (key === "ArrowUp")
    return current < 0 ? count - 1 : (current - 1 + count) % count;
  return current;
}
/** The neighbouring menu for ArrowLeft / ArrowRight, wrapping around. */
export function moveMenu(count: number, current: number, key: string) {
  if (count <= 0) return 0;
  if (key === "ArrowRight") return (current + 1) % count;
  if (key === "ArrowLeft") return (current - 1 + count) % count;
  return current;
}

type KeyLike = {
  key: string;
  ctrlKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  metaKey?: boolean;
};
/** Index of the menu that Alt+letter opens. AltGr (Ctrl+Alt) types characters and is ignored. */
export function mnemonicMenu(event: KeyLike) {
  if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey)
    return -1;
  const key = event.key.toLowerCase();
  return menuGroups.findIndex((group) => group.mnemonic === key);
}
/**
 * Shortcuts that used to belong to the native menu and are not handled elsewhere in the
 * application. Editing shortcuts (Ctrl+Z/X/C/V/A) stay with the focused editor.
 */
export function acceleratorCommand(event: KeyLike) {
  if (event.altKey || event.metaKey) return undefined;
  if (event.key === "F11" && !event.ctrlKey && !event.shiftKey)
    return "view.fullscreen";
  if (!event.ctrlKey || event.shiftKey) return undefined;
  if (event.key === ",") return "file.preferences";
  if (event.key === "=" || event.key === "+") return "view.zoom-in";
  if (event.key === "-") return "view.zoom-out";
  if (event.key === "0") return "view.zoom-reset";
  return undefined;
}
/** Commands applied by the desktop shell itself rather than by the frontend. */
export function handledByShell(command: string) {
  return command === "tools.mcp-access" || command === "tools.mcp-revoke"
    || command === "view.fullscreen" || command.startsWith("view.zoom-");
}
