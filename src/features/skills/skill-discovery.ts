import type { Row } from "../../shared/api.ts";
import type { AgentTaskContext, WorkbenchHost } from "../../shared/contracts.ts";
import type { BusinessArtifact, BusinessArtifactReview, BusinessSource, BusinessToolReceipt } from "../../shared/business-contracts.ts";

export type SkillCandidate = {
  id: string; name: string; author: string | null; repositoryOwner: string | null; description: string | null; version: string | null;
  repository: string; skillPath: string; commit: string; url: string;
  inventory: Row[]; license: Row; maintenance: Row;
  match: { reason: string; evidence: string[] };
  compatibility: { status: "direct-use" | "needs-adaptation" | "external-dependencies" | "not-applicable" | "unverified"; reason: string; executionVerified: false };
  dependencies: string[]; permissions: string[]; risks: string[]; overlap: string[]; adaptation: string;
  sources: BusinessSource[]; inspectedFiles: string[]; uninspectedFiles: string[];
};
export type SkillDiscoveryArtifact = BusinessArtifact & { kind: "skill-discovery"; data: { query: string; candidates: SkillCandidate[]; limitations: string[] } };
export function createSkillDiscoveryTask({ workspaceId, query, projectId, cwd }: { workspaceId: string; query: string; projectId?: string; cwd?: string }): AgentTaskContext {
  if (!workspaceId || !query.trim()) throw Error("请确认工作区并输入要寻找的 Skill。");
  const origin = { module: "skills" as const, objectId: "skill-discovery", ...(projectId ? { projectId } : {}), ...(cwd ? { cwd } : {}) };
  return {
    formatVersion: 1, workspaceId, origin, title: "寻找 Skill", intent: "discuss", sourceVersion: JSON.stringify([query.trim(), projectId || "", cwd || ""]),
    question: query.trim(), cwd, artifactType: "skill-discovery",
    businessTools: { formatVersion: 1, workspaceId, origin, toolIds: ["skill.repository.search", "skill.repository.inspect", "skill.repository.read", "business.skill.list", "business.skill.read", "business.artifact.submit"], allowNetwork: true, maxCalls: 24 },
    contextRecord: { query: query.trim(), artifactType: "skill-discovery" },
    instructions: '根据用户需求实际寻找公开 Skill。先检索，再读取候选实际Commit和SKILL.md、目录、许可证；查询已安装Skills检查功能重叠。未访问的信息保持未知，不能编造作者、版本、维护或已验证能力；不能读取GitHub Stars私有信息或自动安装。最终只返回JSON {"kind":"workbench-artifact","artifactType":"skill-discovery","data":{"query":"原需求","candidates":[{"repository":"owner/repo","skillPath":"实际Skill子目录或空文本","commit":"实际40位Commit","match":{"reason":"匹配理由","evidence":["实际依据"]},"compatibility":{"status":"unverified","reason":"兼容性依据"},"dependencies":[],"permissions":[],"risks":[],"overlap":[],"adaptation":"适配建议"}],"limitations":[]},"sources":[{"id":"来源标识","url":"实际来源URL","verification":"retrieved"}]}。compatibility.status可用direct-use/needs-adaptation/external-dependencies/not-applicable/unverified；direct-use仅表示指令结构可复用，执行能力在工作站验证前保持未验证。候选名称、作者、版本、文件和许可证由工作站根据实际工具回执核验，不接受模型改写。用户需求：' + query.trim(),
  };
}
const strings = (value: unknown): string[] => Array.isArray(value) && value.every(item => typeof item === "string") ? value : [];
export function validateSkillDiscoveryArtifact(artifact: BusinessArtifact, trace: BusinessToolReceipt[]): SkillDiscoveryArtifact {
  if (artifact.kind !== "skill-discovery" || typeof artifact.data.query !== "string" || !artifact.data.query.trim() || !Array.isArray(artifact.data.candidates) || artifact.data.candidates.length > 50)
    throw Error("Skill 发现成果缺少需求或候选列表。");
  const seen = new Set<string>();
  const candidates = artifact.data.candidates.map((value: Row): SkillCandidate => {
    const receipt = trace.find(receipt => receipt.state === "completed" && receipt.toolId === "skill.repository.inspect" &&
      receipt.result?.source?.repository === value.repository && receipt.result?.source?.skillPath === value.skillPath && receipt.result?.source?.commit === value.commit && receipt.result?.completeTree === true);
    if (!receipt?.result || receipt.workspaceId !== artifact.workspaceId || receipt.runId !== artifact.runId)
      throw Error("候选缺少本任务实际读取的Commit、Skill目录或完整目录树回执。");
    const read = receipt.result, source = read.source;
    const id = source.repository + ":" + source.skillPath + "@" + source.commit;
    if (seen.has(id)) throw Error("Skill候选包含重复的来源和版本。");
    seen.add(id);
    const statuses = ["direct-use", "needs-adaptation", "external-dependencies", "not-applicable", "unverified"];
    if (!value.match || typeof value.match.reason !== "string" || !value.compatibility || !statuses.includes(value.compatibility.status) || typeof value.compatibility.reason !== "string")
      throw Error("候选缺少匹配理由或具有明确依据的兼容性判断。");
    const inventory: Row[] = read.inventory || [];
    const inspectedFiles = [...new Set([...(read.readFiles || []).filter((file: Row) => file.textStatus === "complete").map((file: Row) => file.path),
      ...trace.filter(item => item.workspaceId === artifact.workspaceId && item.runId === artifact.runId && item.state === "completed" && item.toolId === "skill.repository.read" && item.result?.textStatus === "complete" && item.result?.source?.repository === source.repository && item.result?.source?.skillPath === source.skillPath && item.result?.source?.commit === source.commit && inventory.some(file => file.path === item.result?.path && file.gitSha === item.result?.gitSha)).map(item => item.result!.path)])] as string[];
    const metadata = read.skillMetadata || {};
    return { id, name: typeof metadata.name === "string" ? metadata.name : read.name || source.repository, author: typeof metadata.author === "string" ? metadata.author : typeof metadata.metadata?.author === "string" ? metadata.metadata.author : null, repositoryOwner: read.author ?? null, description: typeof metadata.description === "string" ? metadata.description : read.description || null, version: typeof metadata.version === "string" ? metadata.version : typeof metadata.metadata?.version === "string" ? metadata.metadata.version : null,
      repository: source.repository, skillPath: source.skillPath, commit: source.commit, url: source.url, inventory,
      license: read.license || { status: "unknown" }, maintenance: read.maintenance || {},
      match: { reason: value.match.reason, evidence: strings(value.match.evidence) },
      compatibility: { status: value.compatibility.status, reason: value.compatibility.reason, executionVerified: false },
      dependencies: strings(value.dependencies), permissions: strings(value.permissions), risks: strings(value.risks), overlap: strings(value.overlap),
      adaptation: typeof value.adaptation === "string" ? value.adaptation : "",
      sources: [{ id: receipt.callId, url: source.url, accessedAt: source.accessedAt, verification: "retrieved" }],
      inspectedFiles, uninspectedFiles: inventory.filter(file => file.kind === "blob" && !inspectedFiles.includes(file.path)).map(file => file.path),
    };
  });
  return { ...artifact, kind: "skill-discovery", data: { query: artifact.data.query, candidates, limitations: strings(artifact.data.limitations) } };
}
export function skillDiscoveryFromRun(run: Row): SkillDiscoveryArtifact | undefined {
  if (run.origin?.module !== "skills" || run.origin?.objectId !== "skill-discovery" || run.state !== "completed") return;
  const artifact = (run.result?.artifacts || []).find((item: BusinessArtifact) => item.kind === "skill-discovery");
  if (!artifact || artifact.workspaceId !== run.workspaceId || artifact.runId !== run.id) return;
  return validateSkillDiscoveryArtifact(artifact, run.result?.toolTrace || run.toolTrace || []);
}
export function skillCandidateImportSource(candidate: SkillCandidate) {
  return { kind: "github", repository: candidate.repository, skillPath: candidate.skillPath, revision: candidate.commit, mode: "managed" };
}
export function skillCandidateReview(run: Row | undefined, artifact: SkillDiscoveryArtifact | undefined, candidateId: string): BusinessArtifactReview | undefined {
  if (!run || !artifact?.fingerprint || run.workspaceId !== artifact.workspaceId || run.id !== artifact.runId || !artifact.data.candidates.some(candidate => candidate.id === candidateId)) return;
  return [...(Array.isArray(run.artifactReviews) ? run.artifactReviews : [])].reverse().find((review: BusinessArtifactReview) =>
    review.workspaceId === run.workspaceId && review.runId === run.id && review.artifactFingerprint === artifact.fingerprint && review.candidateId === candidateId);
}
export async function startSkillDiscovery(host: WorkbenchHost, input: Parameters<typeof createSkillDiscoveryTask>[0]) {
  await host.openAgentTask(createSkillDiscoveryTask(input));
}
