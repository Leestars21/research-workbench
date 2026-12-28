import { useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow, type Window } from "@tauri-apps/api/window";
import "./window-controls.css";

type WindowAction = "minimize" | "toggleMaximize" | "close";
type WindowCommands = Pick<Window, WindowAction>;
const actionNames: Record<WindowAction, string> = {
  minimize: "最小化窗口",
  toggleMaximize: "切换窗口大小",
  close: "关闭窗口",
};

/** Close requests pass through the existing native save-and-exit handler. */
export async function requestWindowAction(
  window: WindowCommands,
  action: WindowAction,
  onError: (message: string) => void,
): Promise<boolean> {
  try {
    await window[action]();
    return true;
  } catch (error) {
    onError(`${actionNames[action]}失败：${error instanceof Error ? error.message : String(error)}`);
    return false;
  }
}

type Props = { onError: (message: string) => void };

export default function WindowControls({ onError }: Props) {
  const [maximized, setMaximized] = useState(false);
  const [working, setWorking] = useState(false);
  const operation = useRef(false);
  const reportError = useRef(onError);
  reportError.current = onError;

  useEffect(() => {
    if (!isTauri()) return;
    const appWindow = getCurrentWindow();
    let active = true;
    let unlisten: (() => void) | undefined;
    const update = async () => {
      try {
        const value = await appWindow.isMaximized();
        if (active) setMaximized(value);
      } catch (error) {
        if (active) reportError.current(`读取窗口状态失败：${String(error)}`);
      }
    };
    void update();
    void appWindow.onResized(update).then(
      (stop) => { if (active) unlisten = stop; else stop(); },
      (error) => { if (active) reportError.current(`监听窗口状态失败：${String(error)}`); },
    );
    return () => { active = false; unlisten?.(); };
  }, []);

  if (!isTauri()) return null;
  const run = async (action: WindowAction) => {
    if (operation.current) return;
    operation.current = true;
    setWorking(true);
    try {
      const appWindow = getCurrentWindow();
      if (await requestWindowAction(appWindow, action, (message) => reportError.current(message)) && action === "toggleMaximize") {
        setMaximized(await appWindow.isMaximized());
      }
    } catch (error) {
      reportError.current(`读取窗口状态失败：${String(error)}`);
    } finally {
      operation.current = false;
      setWorking(false);
    }
  };
  return (
    <div className="window-controls" data-tauri-drag-region="false" aria-label="窗口操作">
      <button type="button" className="window-control" aria-label="最小化窗口" title="最小化" disabled={working} onClick={() => void run("minimize")}>
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 8.5h10" /></svg>
      </button>
      <button type="button" className="window-control" aria-label={maximized ? "还原窗口" : "最大化窗口"} title={maximized ? "还原" : "最大化"} disabled={working} onClick={() => void run("toggleMaximize")}>
        <svg viewBox="0 0 16 16" aria-hidden="true">{maximized ? <><path d="M5.5 5.5v-2h7v7h-2" /><path d="M3.5 5.5h7v7h-7z" /></> : <path d="M3.5 3.5h9v9h-9z" />}</svg>
      </button>
      <button type="button" className="window-control window-control-close" aria-label="关闭窗口" title="保存并关闭" disabled={working} onClick={() => void run("close")}>
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m3.5 3.5 9 9m0-9-9 9" /></svg>
      </button>
    </div>
  );
}
