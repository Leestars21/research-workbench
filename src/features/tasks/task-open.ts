type Viewed = Record<string, string>;

export function readTaskViewed(storage: Pick<Storage, "getItem">, key: string): Viewed {
  if (!key) return {};
  try {
    const data = JSON.parse(storage.getItem(key) || "{}");
    return data && typeof data === "object" && !Array.isArray(data)
      ? Object.fromEntries(Object.entries(data).filter(([, value]) => typeof value === "string")) as Viewed : {};
  } catch { return {}; }
}

/** Navigation alone isn't a receipt. Mark only the same displayed task revision. */
export function createTaskOpener() {
  const tickets = new Map<string, number>();
  return async (options: {
    id: string; workspaceId: string; version: string;
    currentWorkspace: () => string | undefined;
    currentVersion: () => string | undefined;
    open: () => unknown | Promise<unknown>;
    read: () => Viewed;
    write: (viewed: Viewed) => void;
    timeoutMs?: number;
    setTimer?: typeof setTimeout;
    clearTimer?: typeof clearTimeout;
  }): Promise<boolean> => {
    const key = `${options.workspaceId}:${options.id}`;
    const ticket = (tickets.get(key) || 0) + 1;
    tickets.set(key, ticket);
    if (!options.workspaceId || options.currentWorkspace() !== options.workspaceId) return false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      const receipt = await Promise.race([
        Promise.resolve().then(options.open),
        new Promise<false>(resolve => { timer = (options.setTimer || setTimeout)(() => resolve(false), options.timeoutMs ?? 10000); }),
      ]);
      if (receipt !== true || tickets.get(key) !== ticket || options.currentWorkspace() !== options.workspaceId || options.currentVersion() !== options.version) return false;
      options.write({ ...options.read(), [options.id]: options.version });
      return true;
    } finally { if (timer !== undefined) (options.clearTimer || clearTimeout)(timer); }
  };
}
