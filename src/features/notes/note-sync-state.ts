// Pure control logic. The panel saves a local plan; it never requests native authorization.
type Row = Record<string, any>;
export type NoteSyncCall = (op: string, args?: Row) => Promise<any>;
export type NoteSyncChoice = "local" | "remote" | "merge";
export type NoteSyncScope = { sessionId: string; workspaceId?: string };
type Draft = {
  content: string;
  version: number;
  packetId: string;
  localHash: string;
  remoteHash: string;
};
type Intent = {
  id: string;
  kind: "bind" | "resolve";
  args: Row;
  target: Row;
  noteId: string;
  draftVersion?: number;
  draftPacketId?: string;
};
type StoredDraft = Draft & {
  conflictId: string;
  packetId: string;
  updatedAt: number;
};
type Storage = {
  readonly length: number;
  key(index: number): string | null;
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
};
export type NoteSyncPanelState = {
  loaded: boolean;
  busy: string;
  error: string;
  storageError: string;
  message: string;
  warnings: string[];
  reading: Row | null;
  paperTitle: string;
  view: Row | null;
  preview: Row | null;
  previewStale: boolean;
  choice: NoteSyncChoice | null;
  drafts: Record<string, Draft>;
  recoveredDrafts: StoredDraft[];
  pending: Intent | null;
  archivedIntents: Intent[];
};
export type NoteSyncHost = {
  call: NoteSyncCall;
  storage?: Storage;
  isActive?(): boolean;
  onState?(state: NoteSyncPanelState): void;
  onChanged?(): void;
  makeId?(kind: string): string;
  paperTitle?: string;
};

const MAX_CONTENT_BYTES = 5 * 1024 * 1024;
const object = (value: unknown): Row | null =>
  value && typeof value === "object" && !Array.isArray(value)
    ? (value as Row)
    : null;
const copy = <T>(value: T): T => JSON.parse(JSON.stringify(value));
const canonical = (value: any): any =>
  Array.isArray(value)
    ? value.map(canonical)
    : object(value)
      ? Object.fromEntries(
          Object.keys(value)
            .sort()
            .map((key) => [key, canonical(value[key])]),
        )
      : value;
const same = (left: unknown, right: unknown) =>
  JSON.stringify(canonical(left)) === JSON.stringify(canonical(right));
const errorText = (error: unknown) =>
  typeof error === "string"
    ? error
    : error instanceof Error
      ? error.message
      : "操作没有返回有效结果，请重新读取。";
const id = (kind: string) =>
  `${kind}-${globalThis.crypto?.randomUUID?.() || `${Date.now()}-${Math.random().toString(36).slice(2)}`}`;

export function noteSyncDraftPrefix(scope: NoteSyncScope) {
  return `research-workbench:note-sync:${encodeURIComponent(JSON.stringify([scope.workspaceId || "", scope.sessionId]))}:`;
}

export function noteSyncStatusLabel(view: Row | null) {
  if (!view?.binding) return "尚未保存同步计划";
  if (view.binding.invalidBinding) return "同步计划需要修复 · 本地保存继续";
  if (view.hasUnknownResult) return "原操作结果待核对 · 当前持续写入未启用";
  if (view.status === "conflict") return "冲突待处理";
  if (view.binding.paused) return "同步计划已暂停";
  if (view.status === "failed") return "Zotero 内容核对失败";
  if (view.inSync) return "核对内容一致 · 持续写入未启用";
  return "本地待同步 · Zotero 尚未发送";
}

export function noteSyncConflictMessage(conflict: Row | null) {
  const messages: Record<string, string> = {
    "both-changed":
      "本地与 Zotero 内容都已变化。共同基线和双方版本已保存，请选择保留或合并。",
    "remote-deleted":
      "绑定的 Zotero 笔记未找到，原文和本地内容已保留，请先核对目标。",
    "range-changed":
      "原管理范围已变化，无法可靠定位。原 HTML 已保存，计划保持暂停。",
    "rich-text-unrepresentable":
      "管理范围包含暂不能完整保留的富文本、图片或公式。原 HTML 已保存，计划保持暂停。",
    "reserved-key-exists":
      "准备新建的位置已存在其他笔记，当前计划没有取得该内容的管理范围。",
    "inconsistent-remote-version":
      "同一个远端版本返回了不同内容，双方原文已保存，需要重新核对。",
    "unknown-result-unverified":
      "原操作是否执行仍缺少可靠证明，继续保留结果待确认状态。",
    "unknown-result-remote-changed":
      "原操作结果待确认，远端内容又有变化。当前保留原请求及双方原文。",
  };
  return (
    messages[conflict?.reason || ""] ||
    "当前版本或管理范围尚未核对清楚，双方原文已保存，计划保持暂停。"
  );
}

export function noteSyncCanResolve(view: Row | null) {
  return (
    view?.binding?.invalidBinding !== true &&
    view?.binding?.conflict?.resolvable === true &&
    !view.hasUnknownResult &&
    !(view.operations || []).some(
      (operation: Row) =>
        operation.frozen === true &&
        !["completed", "superseded", "rejected"].includes(operation.state),
    )
  );
}

/** Text comparison only. Original HTML remains in Core; this text is never a write payload. */
export function noteSyncHtmlText(html: string) {
  return html
    .replace(/<(script|style)\b[^>]*>[\s\S]*?(?:<\/\1\s*>|$)/gi, "")
    .replace(/<!--[\s\S]*?(?:-->|$)/g, "")
    .replace(/<img\b[^>]*>/gi, "〔图片已保留〕")
    .replace(/<br\b[^>]*>|<\/(?:p|div|pre|li|h[1-6]|tr|blockquote)\s*>/gi, "\n")
    .replace(/<[^>]*>/g, "")
    .replace(
      /&(#x[0-9a-f]+|#\d+|amp|lt|gt|quot|apos|nbsp);/gi,
      (entity, name: string) => {
        const named: Record<string, string> = {
          amp: "&",
          lt: "<",
          gt: ">",
          quot: '"',
          apos: "'",
          nbsp: " ",
        };
        if (!name.startsWith("#")) return named[name.toLowerCase()] || entity;
        const value = name.toLowerCase().startsWith("#x")
          ? parseInt(name.slice(2), 16)
          : parseInt(name.slice(1), 10);
        return value > 0 &&
          value <= 0x10ffff &&
          !(value >= 0xd800 && value <= 0xdfff)
          ? String.fromCodePoint(value)
          : entity;
      },
    );
}

function viewOf(
  value: unknown,
  scope: NoteSyncScope,
  noteId: string,
): Row | null {
  const result = object(value);
  if (!result) throw Error("没有读到同步计划状态，原输入仍保留。");
  if (Array.isArray(result.items)) {
    const items = result.items.filter(
      (item: Row) => item?.binding?.sessionId === scope.sessionId,
    );
    if (!items.length) return null;
    if (items.length !== 1) throw Error("该会话返回了多个绑定，请先核对目标。");
    return viewOf(items[0], scope, noteId);
  }
  const binding = object(result.binding);
  if (
    !binding ||
    binding.sessionId !== scope.sessionId ||
    binding.noteId !== noteId ||
    (binding.invalidBinding !== true &&
      (binding.target?.workspaceId !== scope.workspaceId ||
        !binding.target?.libraryIdentity ||
        !Number.isSafeInteger(binding.revision) ||
        binding.revision < 0)) ||
    !object(result.local) ||
    result.localSaved !== true ||
    result.local.saved !== true ||
    !Array.isArray(result.operations)
  ) {
    throw Error("返回的工作区、会话或笔记目标不同，已保留当前内容。");
  }
  if (
    result.writeEnabled === true ||
    result.capability?.writeEnabled === true
  ) {
    throw Error("此面板只保存本地同步计划，服务返回的写入能力需要重新核对。");
  }
  return copy(result);
}

export function createNoteSyncController(
  initialScope: NoteSyncScope,
  host: NoteSyncHost,
) {
  let scope = { ...initialScope };
  const packetId = host.makeId?.("note-sync-panel") || id("note-sync-panel");
  let restored = false;
  let disposed = false;
  let ticket = 0;
  let inputVersion = 0;
  let activeTask: Promise<boolean> | undefined;
  const outcomes = new Map<string, boolean>();
  let state: NoteSyncPanelState = {
    loaded: false,
    busy: "",
    error: "",
    storageError: "",
    message: "",
    warnings: [],
    reading: null,
    paperTitle: host.paperTitle || "",
    view: null,
    preview: null,
    previewStale: false,
    choice: null,
    drafts: {},
    recoveredDrafts: [],
    pending: null,
    archivedIntents: [],
  };
  const active = () => !disposed && host.isActive?.() !== false;
  const notify = () => {
    if (active()) host.onState?.(state);
  };
  function update(fields: Partial<NoteSyncPanelState>) {
    state = { ...state, ...fields };
    notify();
  }
  function changed() {
    try {
      if (active()) host.onChanged?.();
    } catch {
      update({ message: "本地结果已保存，请刷新主窗口查看。" });
    }
  }
  async function call(op: string, args: Row = {}) {
    if (!active()) throw Error("会话或工作区已切换，停止旧面板操作。");
    return host.call(op, args);
  }
  function persist() {
    if (!active() || !scope.workspaceId) return false;
    if (
      !Object.keys(state.drafts).length &&
      !state.pending &&
      !state.archivedIntents.length
    )
      return true;
    try {
      if (!host.storage) throw Error("本地草稿存储不可用");
      host.storage.setItem(
        noteSyncDraftPrefix(scope) + packetId,
        JSON.stringify({
          formatVersion: 1,
          ...scope,
          packetId,
          inputVersion,
          drafts: state.drafts,
          pending: state.pending,
          archivedIntents: state.archivedIntents,
          updatedAt: Date.now(),
        }),
      );
      update({ storageError: "" });
      return true;
    } catch {
      update({
        storageError:
          "合并草稿或处理请求的本机副本未能保存。请保留当前窗口并复制输入后重试。",
      });
      return false;
    }
  }
  function restore() {
    if (restored || !scope.workspaceId) return;
    restored = true;
    if (!host.storage) return;
    const packets: Row[] = [];
    const warnings: string[] = [];
    try {
      const prefix = noteSyncDraftPrefix(scope);
      for (let index = 0; index < host.storage.length; index++) {
        const key = host.storage.key(index);
        if (!key?.startsWith(prefix)) continue;
        try {
          const raw = host.storage.getItem(key);
          const packet = raw ? object(JSON.parse(raw)) : null;
          if (
            !packet ||
            packet.formatVersion !== 1 ||
            packet.workspaceId !== scope.workspaceId ||
            packet.sessionId !== scope.sessionId ||
            typeof packet.packetId !== "string" ||
            key !== prefix + packet.packetId ||
            !object(packet.drafts)
          )
            throw Error("invalid packet");
          packets.push(packet);
        } catch {
          warnings.push("有无法读取的旧合并草稿副本，原副本仍保留。");
        }
      }
    } catch {
      warnings.push("尚未读到本机合并草稿副本；当前输入会在本面板保留。");
    }
    packets.sort(
      (left, right) => (right.updatedAt || 0) - (left.updatedAt || 0),
    );
    const drafts: Record<string, Draft> = {};
    const recovered: StoredDraft[] = [];
    const archived: Intent[] = [];
    const pending: Intent[] = [];
    for (const packet of packets) {
      for (const [conflictId, value] of Object.entries(packet.drafts)) {
        const draft = object(value);
        if (
          !draft ||
          typeof draft.content !== "string" ||
          !Number.isSafeInteger(draft.version)
        )
          continue;
        const item = {
          ...copy(draft),
          conflictId,
          packetId: draft.packetId || packet.packetId,
          updatedAt: packet.updatedAt || 0,
        } as StoredDraft;
        recovered.push(item);
        if (!drafts[conflictId])
          drafts[conflictId] = {
            content: item.content,
            version: item.version,
            packetId: item.packetId,
            localHash: item.localHash || "",
            remoteHash: item.remoteHash || "",
          };
        inputVersion = Math.max(inputVersion, item.version);
      }
      if (Array.isArray(packet.archivedIntents))
        archived.push(
          ...packet.archivedIntents.filter(
            (intent: Row) => object(intent) && typeof intent.id === "string",
          ),
        );
      if (
        object(packet.pending) &&
        typeof packet.pending.id === "string" &&
        ["bind", "resolve"].includes(packet.pending.kind) &&
        object(packet.pending.args) &&
        packet.pending.args.sessionId === scope.sessionId
      ) {
        const intent = copy(packet.pending);
        if (intent.kind === "resolve" && intent.args.resolution === "merge") {
          intent.draftPacketId ||=
            packet.drafts[intent.args.conflictId]?.packetId || packet.packetId;
        }
        pending.push(intent);
      }
    }
    const archivedIds = new Set(archived.map((intent) => intent.id));
    state = {
      ...state,
      drafts,
      recoveredDrafts: recovered,
      warnings: [...new Set(warnings)],
      archivedIntents: archived,
      pending: pending.find((intent) => !archivedIds.has(intent.id)) || null,
    };
  }
  function archivePending(message: string) {
    if (!state.pending) return;
    outcomes.set(state.pending.id, false);
    update({
      archivedIntents: [...state.archivedIntents, state.pending],
      pending: null,
      message,
    });
    persist();
  }
  function finishPending(message: string) {
    const intent = state.pending;
    if (!intent) return;
    const drafts = { ...state.drafts };
    outcomes.set(intent.id, true);
    if (intent.kind === "resolve" && intent.args.resolution === "merge") {
      const draft = drafts[intent.args.conflictId];
      if (
        draft &&
        draft.version === intent.draftVersion &&
        draft.packetId === intent.draftPacketId &&
        draft.content === intent.args.content
      )
        delete drafts[intent.args.conflictId];
    }
    update({
      drafts,
      choice: null,
      archivedIntents: [...state.archivedIntents, intent],
      pending: null,
      message,
    });
    persist();
    changed();
  }
  function inspectPending() {
    const intent = state.pending;
    const view = state.view;
    if (!intent || !view) return;
    if (view.binding.invalidBinding) {
      update({
        error: "同步计划记录尚不能核对，原请求和输入仍保留；本地笔记保存继续。",
      });
      return;
    }
    if (intent.kind === "bind") {
      if (
        view.binding.previewHash === intent.args.previewHash &&
        same(view.binding.target, intent.target)
      ) {
        finishPending(
          "同步计划已保存在本地。Zotero 笔记尚未创建，持续写入未启用。",
        );
      } else {
        archivePending(
          "已有另一版同步计划；原预览和处理请求仍保留，请按当前计划核对。",
        );
      }
      return;
    }
    const receipt = (view.binding.resolutionHistory || []).find(
      (receipt: Row) => receipt.operationId === intent.args.operationId,
    );
    if (receipt) {
      const expected = {
        conflictId: intent.args.conflictId,
        resolution: intent.args.resolution,
        content:
          intent.args.resolution === "merge" ? intent.args.content : null,
        expectedRevision: intent.args.expectedRevision,
        expectedLocalHash: intent.args.expectedLocalHash,
        expectedRemoteHash: intent.args.expectedRemoteHash,
      };
      const actual = receipt.payload;
      if (!same(actual, expected)) {
        update({
          error: "处理回执与原请求不同，原合并输入仍保留，请重新核对。",
        });
        return;
      }
      finishPending("冲突处理结果已保存在本地；远端尚未发送，新输入仍保留。");
    } else if (view.binding.revision > intent.args.expectedRevision) {
      archivePending(
        "绑定或冲突已更新，原处理不能再应用。双方版本和合并输入仍保留，请核对新版本。",
      );
    }
  }
  function acceptView(value: unknown) {
    if (!state.reading) throw Error("请先读取当前会话。");
    const view = viewOf(value, scope, state.reading.session.noteId);
    if (
      state.view &&
      (!view || view.binding.revision < state.view.binding.revision)
    ) {
      update({ message: "已保留较新的本地状态，忽略迟到的旧版本。" });
      return false;
    }
    update({
      view,
      choice:
        state.view?.binding?.conflict?.id !== view?.binding?.conflict?.id
          ? null
          : state.choice,
    });
    inspectPending();
    if (state.view?.binding.invalidBinding) return true;
    const confirmedMerges = state.archivedIntents.filter((intent) => {
      if (
        intent.kind !== "resolve" ||
        intent.args.resolution !== "merge" ||
        !intent.draftPacketId
      )
        return false;
      const receipt = (state.view?.binding.resolutionHistory || []).find(
        (item: Row) => item.operationId === intent.args.operationId,
      );
      return (
        receipt &&
        same(receipt.payload, {
          conflictId: intent.args.conflictId,
          resolution: "merge",
          content: intent.args.content,
          expectedRevision: intent.args.expectedRevision,
          expectedLocalHash: intent.args.expectedLocalHash,
          expectedRemoteHash: intent.args.expectedRemoteHash,
        })
      );
    });
    const submitted = (draft: Draft, conflictId: string) =>
      confirmedMerges.some(
        (intent) =>
          intent.args.conflictId === conflictId &&
          intent.draftVersion === draft.version &&
          intent.draftPacketId === draft.packetId &&
          intent.args.content === draft.content,
      );
    const drafts = Object.fromEntries(
      Object.entries(state.drafts).filter(
        ([conflictId, draft]) => !submitted(draft, conflictId),
      ),
    );
    const recoveredDrafts = state.recoveredDrafts.filter(
      (draft) => !submitted(draft, draft.conflictId),
    );
    if (
      Object.keys(drafts).length !== Object.keys(state.drafts).length ||
      recoveredDrafts.length !== state.recoveredDrafts.length
    ) {
      update({ drafts, recoveredDrafts });
      persist();
    }
    return true;
  }
  async function readCurrent() {
    const current = ++ticket;
    const [reading, status] = await Promise.all([
      call("reading.get", { sessionId: scope.sessionId }),
      call("notes.sync.status", { sessionId: scope.sessionId }),
    ]);
    if (!active() || current !== ticket) return false;
    if (
      !object(reading) ||
      reading.session?.id !== scope.sessionId ||
      !object(reading.note) ||
      typeof reading.note.content !== "string" ||
      typeof reading.session.noteId !== "string" ||
      typeof reading.session.workspaceId !== "string"
    )
      throw Error("没有读到当前会话的已保存笔记。");
    if (scope.workspaceId && scope.workspaceId !== reading.session.workspaceId)
      throw Error("返回的会话来自另一工作区，当前输入仍保留。");
    scope.workspaceId = reading.session.workspaceId;
    restore();
    update({
      reading: copy({
        session: {
          id: reading.session.id,
          workspaceId: reading.session.workspaceId,
          noteId: reading.session.noteId,
          paperId: reading.session.paperId,
          title: reading.session.title,
        },
        note: {
          id: reading.note.id,
          title: reading.note.title,
          content: reading.note.content,
        },
      }),
    });
    acceptView(status);
    if (!state.paperTitle && reading.session.paperId) {
      try {
        const paper = await call("paper.get", {
          paperId: reading.session.paperId,
        });
        if (active() && current === ticket && typeof paper?.title === "string")
          update({ paperTitle: paper.title });
      } catch {
        /* The target title stays explicitly unavailable until cached metadata can be read. */
      }
    }
    if (active()) update({ loaded: true });
    return true;
  }
  function task(label: string, work: () => Promise<boolean>) {
    if (!active() || state.busy) return Promise.resolve(false);
    update({ busy: label, error: "", message: "" });
    const promise = (async () => {
      try {
        return await work();
      } catch (error) {
        if (!active()) return false;
        update({ error: errorText(error) });
        return false;
      } finally {
        activeTask = undefined;
        if (active()) update({ busy: "" });
      }
    })();
    activeTask = promise;
    return promise;
  }

  async function executePending() {
    const intent = state.pending;
    if (
      !intent ||
      !state.reading ||
      intent.args.sessionId !== scope.sessionId ||
      intent.target.workspaceId !== scope.workspaceId ||
      intent.noteId !== state.reading.session.noteId
    ) {
      throw Error("原处理请求与当前会话不同，原草稿已保留，停止提交。");
    }
    if (state.view?.binding.invalidBinding)
      throw Error("同步计划记录尚不能核对，原请求和输入仍保留。");
    if (!persist()) return false;
    try {
      const result = await call(
        intent.kind === "bind" ? "notes.sync.bind" : "notes.sync.resolve",
        copy(intent.args),
      );
      if (!active()) return false;
      acceptView(result);
      if (state.pending?.id === intent.id) {
        update({ error: "保存结果尚未核对，原请求和合并输入已保留。" });
        await readCurrent();
      }
    } catch (error) {
      if (!active()) return false;
      const message = errorText(error);
      update({
        error: message,
        previewStale: intent.kind === "bind" || state.previewStale,
      });
      if (
        intent.kind === "bind" &&
        /预览中的本地正文|确认期间本地内容/.test(message)
      ) {
        archivePending(
          "预览已变化，旧请求仍保留。请更新预览后重新保存同步计划。",
        );
      }
      try {
        await readCurrent();
      } catch {
        /* The immutable request remains available for explicit readback or retry. */
      }
    }
    const confirmed = outcomes.get(intent.id) === true;
    if (confirmed) update({ error: "" });
    persist();
    return confirmed;
  }

  async function boundOperation(op: string, args: Row, message: string) {
    if (!state.loaded || !state.view?.binding)
      throw Error("请先保存当前会话的同步计划。");
    if (state.view.binding.invalidBinding && op !== "notes.sync.run")
      throw Error("同步计划记录需要修复，原记录已保留；本地保存继续。");
    try {
      const result = await call(op, { sessionId: scope.sessionId, ...args });
      if (!active()) return false;
      if (result?.sent === true)
        throw Error("当前面板仅整理本地计划，返回的发送状态需要重新核对。");
      acceptView(result);
      if (result?.localSaved !== true)
        throw Error("本地结果尚未确认，原状态和输入仍保留。");
      if (state.view?.status === "failed") {
        update({
          error:
            state.view.binding.lastReadError?.message ||
            "Zotero 内容核对失败，本地笔记和队列已保留。",
        });
        return false;
      }
      update({
        message: result?.stale
          ? "收到旧远端版本，已保留较新的共同基线。"
          : message,
      });
      changed();
      return true;
    } catch (error) {
      if (!active()) return false;
      update({ error: errorText(error) });
      try {
        await readCurrent();
      } catch {
        /* Preserve the previous view, drafts, and readable failure. */
      }
      return false;
    }
  }

  function select(choice: NoteSyncChoice) {
    if (!active() || state.pending || !noteSyncCanResolve(state.view)) return;
    update({ choice, error: "" });
    if (choice === "merge") {
      const conflict = state.view!.binding.conflict;
      if (!state.drafts[conflict.id]) editMerge(conflict.local?.markdown || "");
    }
  }

  function editMerge(content: string) {
    const conflict = state.view?.binding?.conflict;
    if (!active() || !state.loaded || !conflict || typeof content !== "string")
      return false;
    const draft = {
      content,
      version: ++inputVersion,
      packetId,
      localHash: conflict.local?.hash || "",
      remoteHash: conflict.remote?.hash || "",
    };
    update({ drafts: { ...state.drafts, [conflict.id]: draft } });
    return persist();
  }

  return {
    snapshot: () => state,
    refresh: () => task("正在读取本地计划", readCurrent),
    preview: () =>
      task("正在核对目标和预览", async () => {
        if (!state.loaded || state.view?.binding || state.pending)
          throw Error("请先读取会话并核对已有计划。");
        const preview = await call("notes.sync.preview", {
          sessionId: scope.sessionId,
          mode: "create",
        });
        if (!active()) return false;
        if (
          !object(preview) ||
          preview.mode !== "create" ||
          preview.readyForBinding !== true ||
          preview.sessionId !== scope.sessionId ||
          preview.noteId !== state.reading?.session.noteId ||
          preview.target?.workspaceId !== scope.workspaceId ||
          typeof preview.previewHash !== "string" ||
          typeof preview.local?.markdown !== "string" ||
          preview.writeEnabled === true
        ) {
          throw Error("没有读到当前会话的完整新建预览，未保存计划。");
        }
        update({ preview: copy(preview), previewStale: false });
        return true;
      }),
    savePlan: () =>
      task("正在保存本地同步计划", async () => {
        const preview = state.preview;
        if (
          !state.loaded ||
          state.view?.binding ||
          state.pending ||
          !preview ||
          state.previewStale
        )
          throw Error("请先更新并核对本轮预览。");
        update({
          pending: {
            id: host.makeId?.("sync-plan") || id("sync-plan"),
            kind: "bind",
            args: {
              sessionId: scope.sessionId,
              mode: "create",
              previewHash: preview.previewHash,
              confirmed: true,
            },
            target: copy(preview.target),
            noteId: preview.noteId,
          },
        });
        return executePending();
      }),
    run: () =>
      task("正在整理本地待同步内容", () =>
        boundOperation(
          "notes.sync.run",
          {},
          "已整理本地待同步内容；尚未发送到 Zotero。",
        ),
      ),
    pause: () =>
      task("正在暂停同步计划", () =>
        boundOperation(
          "notes.sync.pause",
          { expectedRevision: state.view?.binding.revision },
          "同步计划已暂停，本地笔记继续保存。",
        ),
      ),
    resume: () =>
      task("正在恢复同步计划", () =>
        boundOperation(
          "notes.sync.resume",
          { expectedRevision: state.view?.binding.revision },
          "已解除用户暂停；持续写入仍未启用，系统暂停原因仍需处理。",
        ),
      ),
    reconcile: () =>
      task("正在只读核对 Zotero", () =>
        boundOperation(
          "notes.sync.reconcile",
          {},
          "已读回原目标并保存核对状态，当前没有向 Zotero 发送内容。",
        ),
      ),
    select,
    editMerge,
    resolve: () =>
      task("正在保存明确处理结果", async () => {
        const view = state.view;
        const choice = state.choice;
        if (
          !state.loaded ||
          state.pending ||
          !view ||
          !choice ||
          !noteSyncCanResolve(view)
        )
          throw Error("请先核对双方版本并明确选择处理方式。");
        const conflict = view.binding.conflict;
        const draft = state.drafts[conflict.id];
        if (
          choice === "merge" &&
          (!draft ||
            new TextEncoder().encode(draft.content).length > MAX_CONTENT_BYTES)
        )
          throw Error("人工合并需要完整文本，正文不能超过 5MB。");
        const args: Row = {
          sessionId: scope.sessionId,
          conflictId: conflict.id,
          operationId:
            host.makeId?.("sync-resolution") || id("sync-resolution"),
          confirmed: true,
          expectedRevision: view.binding.revision,
          expectedLocalHash: conflict.local.hash,
          expectedRemoteHash: conflict.remote.hash,
          resolution: choice,
        };
        if (choice === "merge") args.content = draft.content;
        update({
          pending: {
            id: args.operationId,
            kind: "resolve",
            args,
            target: copy(view.binding.target),
            noteId: view.noteId,
            draftVersion: draft?.version,
            draftPacketId: draft?.packetId,
          },
        });
        return executePending();
      }),
    retryPending: () =>
      task("正在核对并重试原本地请求", async () => {
        const original = state.pending;
        await readCurrent();
        if (!state.pending)
          return !original || outcomes.get(original.id) === true;
        return executePending();
      }),
    flush: async () => {
      if (!active()) return false;
      if (activeTask) await activeTask;
      if (!active()) return false;
      return !state.pending && !Object.keys(state.drafts).length
        ? true
        : persist();
    },
    dispose: () => {
      disposed = true;
      ticket++;
    },
  };
}
