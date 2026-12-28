// Deciding which PDF of a paper is meant, and asking the user when that cannot be decided.
// Pure logic only: imported directly by Node tests. Core is injected as `call`.
import type { Row } from "../../shared/api.ts";
import type { AttachmentRef } from "../../shared/contracts.ts";
import {
  attachmentLabel,
  attachmentName,
  attachmentRoles,
  formatBytes,
  mineruStatusText,
} from "../../shared/attachments.ts";

export type CoreCall = (op: string, args?: Row) => Promise<any>;

export type PickerCandidate = {
  key: string;
  /** Title as Zotero shows it, else the file name. */
  name: string;
  filename: string;
  /** The role the user gave the attachment, "" when none. */
  role: string;
  roleLabel: string;
  sizeLabel: string;
  /** The file is on this machine, so the PDF can be opened and read. */
  available: boolean;
  preferred: boolean;
  /** Plain-language MinerU state; `unknown` until the paper's detail has been read. */
  mineru: { label: string; tone: "ok" | "warn" | "muted" };
};

export type AttachmentDecision =
  /** Nothing to ask: the paper has a preferred PDF, or exactly one that can be opened. */
  | {
      kind: "resolved";
      ref: AttachmentRef;
      /** `explicit`, `preferred`, `only-pdf` or `only-available-pdf`. */
      by: string;
      label: string;
    }
  /** The user has to choose. `message` says why, in the words of Core. */
  | {
      kind: "choose";
      paperId: string;
      reason: "ambiguous" | "preferred-unavailable" | "requested-unavailable";
      message: string;
      candidates: PickerCandidate[];
    }
  /** No PDF of this paper can be opened. */
  | {
      kind: "none";
      paperId: string;
      status: string;
      message: string;
      candidates: PickerCandidate[];
    };

const text = (value: unknown) => (typeof value === "string" ? value : "");

function candidate(attachment: Row, preferredKey = ""): PickerCandidate {
  const role = text(attachment.role);
  const key = text(attachment.key);
  return {
    key,
    name: attachmentName(attachment),
    filename: text(attachment.filename),
    role,
    roleLabel: attachmentRoles[role] || "未指定",
    sizeLabel: formatBytes(
      typeof attachment.bytes === "number" ? attachment.bytes : undefined,
    ),
    available: attachment.available === true,
    preferred: attachment.preferred === true || (!!key && key === preferredKey),
    mineru:
      "mineru" in attachment
        ? mineruStatusText(attachment.mineru)
        : { label: "解析状态未读取", tone: "muted" },
  };
}

/** Candidates the user can pick: openable PDFs first, in the order Zotero lists them. */
function ordered(candidates: PickerCandidate[]) {
  return candidates
    .map((item, index) => ({ item, index }))
    .sort(
      (a, b) =>
        Number(b.item.available) - Number(a.item.available) ||
        a.index - b.index,
    )
    .map((entry) => entry.item);
}

/**
 * Turns the answer of `attachments.resolve` into what the caller has to do. Several PDFs
 * without a preference are never settled by taking the first one, and a preferred PDF that
 * disappeared is not silently replaced by another.
 */
export function attachmentDecision(
  paperId: string,
  resolution: Row,
): AttachmentDecision {
  const status = text(resolution?.status);
  const attachment = resolution?.attachment as Row | undefined;
  if (status === "resolved" && attachment && text(attachment.key))
    return {
      kind: "resolved",
      ref: { paperId, attachmentKey: text(attachment.key) },
      by: text(resolution.by),
      label: attachmentLabel(attachment),
    };
  const candidates = ordered(
    (Array.isArray(resolution?.candidates) ? resolution.candidates : [])
      .filter((item: unknown) => item && typeof item === "object")
      .filter((item: Row) => item.isPdf !== false && text(item.key))
      .map((item: Row) => candidate(item)),
  );
  const message = text(resolution?.message);
  const usable = candidates.filter((item) => item.available).length;
  if (status === "ambiguous" && usable > 0)
    return {
      kind: "choose",
      paperId,
      reason: "ambiguous",
      message:
        message ||
        `此文献有 ${usable} 个可打开的 PDF 附件，请选择要使用的一个。`,
      candidates,
    };
  if (status === "preferred-unavailable" && usable > 0)
    return {
      kind: "choose",
      paperId,
      reason: "preferred-unavailable",
      message: message || "首选阅读附件当前不可用，请重新选择。",
      candidates,
    };
  if (
    (status === "not-found" ||
      status === "unavailable" ||
      status === "not-pdf") &&
    usable > 0
  )
    return {
      kind: "choose",
      paperId,
      reason: "requested-unavailable",
      message: message || "指定的附件不可用，请选择其他附件。",
      candidates,
    };
  return {
    kind: "none",
    paperId,
    status: status || "unknown",
    message:
      message ||
      (candidates.length
        ? "PDF 附件没有可用的本地文件。请在 Zotero 下载或同步附件后重试。"
        : "此文献没有 PDF 附件。"),
    candidates,
  };
}

/**
 * Candidates with what the detail of the paper knows about them: preferred mark, role and
 * the MinerU state of each PDF. Used by the chooser so the user sees what they pick.
 */
export function candidatesFromDetail(detail: Row): PickerCandidate[] {
  const preferred = text(detail?.preferredAttachmentKey);
  return ordered(
    (Array.isArray(detail?.attachments) ? detail.attachments : [])
      .filter((item: Row) => item && item.isPdf === true && text(item.key))
      .map((item: Row) => candidate(item, preferred)),
  );
}

/**
 * Asks Core which PDF of the paper is meant. When the user has to choose, the candidates
 * are completed from `paper.detail` (without re-reading the paper from Zotero); if that
 * fails the choice is still offered with the facts `attachments.resolve` returned.
 */
export async function decideAttachment(
  call: CoreCall,
  paperId: string,
  attachmentKey?: string,
): Promise<AttachmentDecision> {
  const resolution = await call(
    "attachments.resolve",
    attachmentKey ? { paperId, attachmentKey } : { paperId },
  );
  const decision = attachmentDecision(paperId, resolution);
  if (decision.kind !== "choose") return decision;
  try {
    const detailed = candidatesFromDetail(
      await call("paper.detail", { paperId, refresh: false }),
    );
    const known = new Map(detailed.map((item) => [item.key, item]));
    return {
      ...decision,
      candidates: decision.candidates.map(
        (item) => known.get(item.key) || item,
      ),
    };
  } catch {
    return decision;
  }
}

/** One chooser the shell has to show. Call `finish` exactly once with the outcome. */
export type PickerRequest = {
  id: number;
  paperId: string;
  /** Why an attachment is needed, e.g. "用于询问 Agent". */
  purpose: string;
  reason: "ambiguous" | "preferred-unavailable" | "requested-unavailable";
  message: string;
  candidates: PickerCandidate[];
  /** The user's choice, or `null` when they closed the chooser. */
  finish(choice: AttachmentRef | null): void;
};

function describe(error: unknown) {
  return typeof error === "string"
    ? error
    : error instanceof Error
      ? error.message
      : "附件选择失败";
}

/**
 * Implements `WorkbenchHost.pickAttachment` for the shell.
 *
 * `pick` answers at once when Core can decide. Otherwise it hands a `PickerRequest` to
 * `present` and waits for the user; requests arriving meanwhile wait their turn, so every
 * caller gets its own answer. `present(undefined)` means there is nothing left to show.
 * `pick` never rejects: a paper without a usable PDF, or a failing lookup, is reported
 * through `report` and answered with `null`.
 */
export function createAttachmentPicker(options: {
  call: CoreCall;
  present(request: PickerRequest | undefined): void;
  report?(message: string): void;
}) {
  const queue: PickerRequest[] = [];
  let sequence = 0;
  const show = () => options.present(queue[0]);
  return {
    async pick(
      paperId: string,
      purpose: string,
    ): Promise<AttachmentRef | null> {
      let decision: AttachmentDecision;
      try {
        decision = await decideAttachment(options.call, paperId);
      } catch (error) {
        options.report?.(describe(error));
        return null;
      }
      if (decision.kind === "resolved") return decision.ref;
      if (decision.kind === "none") {
        options.report?.(decision.message);
        return null;
      }
      const { reason, message, candidates } = decision;
      return new Promise<AttachmentRef | null>((resolve) => {
        let settled = false;
        const request: PickerRequest = {
          id: (sequence += 1),
          paperId,
          purpose,
          reason,
          message,
          candidates,
          finish(choice) {
            if (settled) return;
            settled = true;
            const index = queue.indexOf(request);
            if (index >= 0) queue.splice(index, 1);
            resolve(choice);
            if (index === 0) show();
          },
        };
        queue.push(request);
        if (queue.length === 1) show();
      });
    },
    /** Answers every waiting request with `null`, e.g. when the workspace is switched. */
    cancelAll() {
      for (const request of [...queue].reverse()) request.finish(null);
    },
    get pending() {
      return queue.length;
    },
  };
}

/**
 * The user's choice in the chooser. With `makePreferred` the attachment is first stored as
 * the preferred one, so the paper stops asking; a failure there is returned and the choice
 * is not applied half-way.
 */
export async function confirmChoice(
  call: CoreCall,
  paperId: string,
  attachmentKey: string,
  makePreferred: boolean,
): Promise<{ ok: true; ref: AttachmentRef } | { ok: false; message: string }> {
  if (makePreferred) {
    try {
      await call("attachments.set", {
        paperId,
        attachmentKey,
        preferred: true,
      });
    } catch (error) {
      return { ok: false, message: describe(error) };
    }
  }
  return { ok: true, ref: { paperId, attachmentKey } };
}
