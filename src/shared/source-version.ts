import type { Row } from "./api.ts";
import { parsePaperLink } from "./attachments.ts";

/** PDF identities guard requests; a paper directory's versions are navigation, not read evidence. */
export function contextSnapshots(value: Row | undefined): Row[] {
  const context = value?.context || value;
  const candidates = [
    ...(context?.sourceSnapshots || []),
    ...(context?.bundleKind === "paper-reading" ? context?.snapshot?.sourceVersions || [] : []),
    ...(context?.bundleKind === "project" ? [] : context?.sources || []),
    ...(context?.items || []),
    ...(context?.selection ? [context.selection] : []),
  ];
  const snapshots = new Map<string, Row>();
  for (const entry of candidates) {
    if (!entry || entry.level === "excluded") continue;
    if (entry.nativeSourceSnapshot && (!String(entry.level || "").startsWith("fulltext") || !entry.attachmentKey)) continue;
    const snapshot = entry.sourceSnapshot || entry.nativeSourceSnapshot || entry;
    const sha = snapshot.contentSha256 || snapshot.attachmentSha256 || entry.attachmentSha256;
    const paperId = snapshot.paperId || entry.paperId;
    const attachmentKey = snapshot.attachmentKey || entry.attachmentKey;
    if (!sha || !paperId || !attachmentKey) continue;
    const key = JSON.stringify([snapshot.libraryIdentity || "", paperId, attachmentKey, sha, snapshot.extractionMethod || "", snapshot.extractionVersion || "", snapshot.extractionFingerprint || ""]);
    if (!snapshots.has(key)) snapshots.set(key, { ...snapshot, paperId, attachmentKey, contentSha256: sha });
  }
  return [...snapshots.values()];
}

export async function verifySourceSnapshots(
  call: (op: string, args?: Row) => Promise<Row>,
  context: Row | undefined,
): Promise<Row[]> {
  const candidates = contextSnapshots(context);
  const checked = new Map<string, Row>();
  const verified: Row[] = [];
  for (const expected of candidates) {
    const identity = JSON.stringify([expected.libraryIdentity, expected.paperId, expected.attachmentKey, expected.contentSha256]);
    let result = checked.get(identity);
    if (!result) {
      result = await call("sources.check", { paperId: expected.paperId, attachmentKey: expected.attachmentKey, expectedSha256: expected.contentSha256 || undefined, forceHash: true });
      checked.set(identity, result);
    }
    const snapshot = result.snapshot;
    if (!result.usable || !snapshot || (expected.libraryIdentity && snapshot.libraryIdentity !== expected.libraryIdentity)) {
      throw Error(result.message || "原文来源已变化或不可访问，请重新打开并选择附件；历史内容仍已保留。");
    }
    if (expected.contentSha256 && snapshot.contentSha256 !== expected.contentSha256) {
      throw Error("所选原文属于旧 PDF 内容，请重新打开当前附件并选择原文。");
    }
    verified.push({ ...snapshot, extractionMethod: expected.extractionMethod || snapshot.extractionMethod, extractionVersion: expected.extractionVersion || snapshot.extractionVersion, extractionFingerprint: expected.extractionFingerprint || snapshot.extractionFingerprint });
  }
  return verified;
}

/** A staged turn verifies its exact frozen request without refreshing source audit records. */
export async function verifyModelSourceSnapshots(
  call: (op: string, args?: Row) => Promise<Row>,
  context: Row | undefined,
  binding: { modelRunId: string; question?: string },
): Promise<Row[]> {
  if (context?.bundleKind !== "context-analysis") return verifySourceSnapshots(call, context);
  if (!binding.modelRunId || !binding.question) throw Error("分阶段发送缺少原模型或问题身份，尚未开始推理。");
  const verified = await call("context-analysis.verify", { bundle: context, modelRunId: binding.modelRunId, question: binding.question });
  if (verified.valid !== true) throw Error("分阶段来源尚未核验，尚未开始推理。");
  return contextSnapshots(context);
}

export function snapshotForAttachment(record: Row | undefined, ref: { paperId: string; attachmentKey: string }): Row | undefined {
  return contextSnapshots(record).find(row => row.paperId === ref.paperId && row.attachmentKey === ref.attachmentKey);
}

export function readerSourceNeedsReload(loaded: Row | undefined, expected: Row): boolean {
  return !loaded || ["libraryIdentity", "paperId", "attachmentKey", "contentSha256"].some(key => loaded[key] !== expected[key]);
}

/** Versioned note links must be checked before an existing reader tab is reused. */
export async function verifyPaperSourceLink(
  call: (op: string, args?: Row) => Promise<Row>,
  href: string,
  requireVersion = false,
): Promise<Row | undefined> {
  const target = parsePaperLink(href);
  if (!target) return;
  const parameters = new URLSearchParams(href.split("?")[1]?.split("#")[0] || "");
  if (!parameters.has("sha") && !parameters.has("lib")) {
    if (requireVersion) throw Error("这条历史页码没有保存内容版本，请先打开文献详情核对原文；旧页码保留为待核验。" );
    return;
  }
  const sha = parameters.get("sha");
  const library = parameters.get("lib");
  if (!sha || !library || !target.attachmentKey) {
    throw Error("历史引用的附件、文献库或内容版本不完整，请查看保存的原文片段并重新核对来源。");
  }
  const [snapshot] = await verifySourceSnapshots(call, {
    sourceSnapshots: [{
      paperId: target.paperId,
      attachmentKey: target.attachmentKey,
      contentSha256: sha,
      libraryIdentity: library,
    }],
  });
  return snapshot;
}
