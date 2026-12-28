import type { Row } from "../../shared/api.ts";
import type { BusinessArtifactKind } from "../../shared/business-contracts.ts";

const researchKinds = new Set<BusinessArtifactKind>(["project-report", "literature-qa", "literature-review", "evidence-matrix", "research-graph", "journal-club"]);
const sections = ["background", "problem", "objective", "theory", "methods", "results", "novelty", "limitations", "future"];
const object = (value: unknown): value is Row => !!value && typeof value === "object" && !Array.isArray(value);
const text = (value: unknown) => typeof value === "string" && value.length <= 500000;
const id = (value: unknown) => typeof value === "string" && !!value.trim() && value.length <= 200;

/** Candidate data remains distinct from human verification and actual module saving. */
export function validateResearchBusinessData(kind: BusinessArtifactKind, data: Row, allowedPapers?: string[]): void {
  if (!researchKinds.has(kind)) return;
  if (!text(data.title) || !data.title.trim() || data.title.length > 500 || !text(data.content) || !data.content.trim())
    throw Error("科研成果需要完整的标题与 data.content 正文，原回答已保留。");
  const paper = (value: unknown) => id(value) && (!allowedPapers || allowedPapers.includes(value as string));
  if (kind === "evidence-matrix") {
    if (!Array.isArray(data.fields) || data.fields.length > 30 || data.fields.some((field: Row) => !object(field) || !id(field.name) || field.name.length > 60 || !text(field.description) || field.description.length > 400 || !text(field.query) || field.query.length > 200) ||
        new Set(data.fields.map((field: Row) => field.name)).size !== data.fields.length || !Array.isArray(data.cells) || data.cells.length > 500 ||
        data.cells.some((cell: Row) => !object(cell) || !paper(cell.paperId) || !id(cell.field) || !text(cell.value) || !text(cell.quote) || cell.verification !== "pending" || cell.page != null && (!Number.isInteger(cell.page) || cell.page < 1)) || new Set(data.cells.map((cell: Row) => JSON.stringify([cell.paperId, cell.field]))).size !== data.cells.length)
      throw Error("矩阵候选字段、文献范围、来源或待核验状态无效，原回答已保留。");
  }
  if (kind === "research-graph") {
    if (!Array.isArray(data.nodes) || !data.nodes.length || data.nodes.length > 300 || data.nodes.some((node: Row) => !object(node) || !paper(node.id) || Object.keys(node).some(key => !["id", "position"].includes(key)) || node.position != null && (!object(node.position) || !Number.isFinite(node.position.x) || !Number.isFinite(node.position.y))) ||
        new Set(data.nodes.map((node: Row) => node.id)).size !== data.nodes.length || !Array.isArray(data.edges) || data.edges.length > 600 ||
        data.edges.some((edge: Row) => !object(edge) || Object.keys(edge).some(key => !["source", "target"].includes(key)) || edge.source === edge.target || !data.nodes.some((node: Row) => node.id === edge.source) || !data.nodes.some((node: Row) => node.id === edge.target)))
      throw Error("图谱候选需要真实授权节点与有效引用边，原回答已保留。");
  }
  if (kind === "journal-club") {
    if (!Array.isArray(data.sections) || data.sections.length !== 9 || new Set(data.sections.map((section: Row) => section.id)).size !== 9 ||
        data.sections.some((section: Row) => !object(section) || !sections.includes(section.id) || !text(section.title) || !text(section.text) || !Array.isArray(section.figureIds) || section.figureIds.some((value: unknown) => !id(value)) || !Array.isArray(section.sourceReferences) || section.sourceReferences.some((value: unknown) => !id(value))))
      throw Error("组会候选需要完整九节及实际图片、来源关联列表，原回答已保留。");
  }
}
