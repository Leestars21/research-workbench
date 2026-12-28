type Line = { raw: string; plain: string; quoted: boolean; listed: boolean };
type HiddenPart = { offset: number; raw: string };

function linesOf(content: string): Line[] {
  return (content.match(/[^\r\n]*(?:\r\n|\n|\r|$)/g)?.filter(Boolean) || []).map(raw => {
    const trimmed = raw.trim().replace(/^\uFEFF/u, "");
    const quoted = /^>/u.test(trimmed);
    const unquoted = trimmed.replace(/^(?:>\s*)+/u, "");
    const listed = /^(?:[-+*]|\d+[.)])\s+/u.test(unquoted);
    return { raw, quoted, listed, plain: unquoted.replace(/^(?:[-+*]|\d+[.)])\s+/u, "").replace(/\*\*|__/gu, "").trim() };
  });
}

function sourceLevel(value: string): boolean {
  return /^(?:全文[（(](?:MinerU\s*解析|PDF\s*文本层)[）)]|仅依据摘要(?:[（(]未读取全文[）)])?|没有可读取的内容)[。.]?$/u.test(value.trim());
}

function attachment(value: string): boolean {
  return /^(?:附件|实际(?:读取|使用)的附件)[：:]\s*(?:未读取附件|[^\r\n]+[（(][A-Z0-9]{8}[）)]|[^\r\n]+\.pdf)[。.]?$/iu.test(value);
}

function sourceLine(value: string): boolean {
  const parts = value.split(/[；;]/u);
  return /^来源等级[：:]/u.test(parts[0]) && sourceLevel(parts[0].replace(/^来源等级[：:]\s*/u, ""))
    && (parts.length === 1 || parts.length === 2 && attachment(parts[1].trim()));
}

function banner(value: string): boolean {
  const parts = value.split(/\s*[·｜|]\s*/u);
  return /^AI\s*生成内容$/u.test(parts[0]) && sourceLevel(parts[1] || "") && parts.slice(2).every(flag => ["不完整", "已人工修改", "部分覆盖"].includes(flag));
}

function generatedNotice(value: string): boolean {
  return /^(?:仅依据摘要：这份总结只读取了文献库中的摘要，没有读取全文，不能当作全文总结。|部分覆盖：\d+ 个正文片段没有完整提供(?:，\d+ 个正文片段没有提供)?。|不完整：模型输出在长度上限处被截断。)$/u.test(value);
}

function generatedTime(value: string): boolean {
  return /^(?:\.\.\.|…|\d{4}[-/]\d{1,2}[-/]\d{1,2}(?:(?:T| )\d{2}:\d{2}(?::\d{2}(?:\.\d{1,9})?)?(?:Z|[+-]\d{2}:?\d{2})?)?)$/u.test(value.trim());
}

function templateVersion(value: string): boolean {
  return /^模板[：:]\s*[^；;\r\n]+\s+v\d+(?:\.\d+)*[。.]?$/iu.test(value);
}

function technicalField(value: string): boolean {
  if (attachment(value) || /^(?:附件\s*key|附件标识)[：:]\s*[A-Z0-9]{8}$/iu.test(value)) return true;
  if (/^人工修改[：:]\s*(?:否|是|未修改|已修改|true|false)[。.]?$/iu.test(value)) return true;
  const editedAt = value.match(/^人工修改[：:]\s*是，最后修改于\s*(.+)$/u);
  if (editedAt && generatedTime(editedAt[1])) return true;
  if (/^覆盖范围[：:]\s*(?:全文|全部正文|仅摘要|只读取了摘要（\d+ 个字符），没有读取全文|纳入\s*\d+\s*\/\s*\d+\s*个正文片段[，,；;]\s*提供\s*\d+\s*\/\s*\d+\s*个字符(?:；(?:\d+ 个片段没有完整提供|因篇幅没有提供 \d+ 个正文片段（[^\r\n]*）|未纳入后置部分 \d+ 个（[^\r\n]*）|模板范围外 \d+ 个片段（[^\r\n]*）))*)[。.]?$/u.test(value)) return true;
  if (/^生成步骤[：:]\s*\d+\s*(?:步|个步骤)?[。.]?$/u.test(value)) return true;
  if (/^生成时间[：:]/u.test(value)) return generatedTime(value.replace(/^生成时间[：:]\s*/u, ""));
  if (/^模板[：:]\s*(?:快速阅读摘要|详细阅读笔记|科研分析|文献摘要|论文分析|[^；;\r\n]+\s+v\d+(?:\.\d+)*)(?:\s+v\d+(?:\.\d+)*)?[。.]?$/iu.test(value)) return true;
  if (/^模型[：:]/u.test(value)) {
    const parts = value.split(/[；;]/u).map(part => part.trim());
    const model = parts[0].replace(/^模型[：:]\s*/u, "").replace(/\s*（[^（）\r\n]*）$/u, "");
    if (parts.length === 3 && model && templateVersion(parts[1]) && /^生成时间[：:]/u.test(parts[2]) && technicalField(parts[2])) return true;
    const identifier = /^(?:[\w.-]+\/[\w./:+[\]-]+|(?:gpt|claude|gemini|deepseek|qwen|nemotron|openrouter|o[134](?:-mini)?)[\w.:/[\]-]*)$/iu.test(model) || model === "未报告" && parts.length === 3;
    return identifier && parts.slice(1).every(part => /^(?:模板|生成时间)[：:]/u.test(part) && technicalField(part));
  }
  if (/^标记[：:]/u.test(value)) {
    const legend = value.replace(/^标记[：:]\s*/u, "").replace(/\s/gu, "").replace(/[·;]/gu, "；").replace(/[。.]$/u, "");
    return legend === "〔原文〕原文明确陈述；〔综合〕基于证据的综合判断；〔AI建议〕AI提出的问题或建议；〔未找到〕所给证据中未找到";
  }
  return false;
}

/** Only the deterministic generated prefix is projected out. Unknown prose ends
 * recognition, and no hidden bytes are removed from the persisted document. */
function readingLayout(content: string): { body: string; metadata: string; hidden: HiddenPart[] } {
  const lines = linesOf(content);
  const hiddenIndexes = new Set<number>();
  let titleSeen = false;
  let hasSource = false;
  let hasBanner = false;
  let structure: "quoted" | "listed" | "plain" | undefined;
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index];
    if (structure === "quoted" && !line.quoted || structure === "listed" && line.plain && !line.listed || structure === "plain" && !line.plain) break;
    if (!line.plain) {
      if (line.quoted && hiddenIndexes.size) hiddenIndexes.add(index);
      continue;
    }
    if (!titleSeen && !hiddenIndexes.size && /^#\s+\S/u.test(line.plain) && !line.quoted) { titleSeen = true; continue; }
    if (!hasSource && banner(line.plain) && (line.quoted || line.listed)) {
      hasBanner = true;
      structure = line.quoted ? "quoted" : "listed";
      hiddenIndexes.add(index);
      continue;
    }
    if (hasBanner && line.quoted && generatedNotice(line.plain)) { hiddenIndexes.add(index); continue; }
    if (sourceLine(line.plain)) {
      hasSource = true;
      structure ||= line.quoted ? "quoted" : line.listed ? "listed" : "plain";
      hiddenIndexes.add(index);
      continue;
    }
    if (hasBanner && (line.quoted || line.listed) && /^文献[：:]\s*\S/u.test(line.plain)) {
      hiddenIndexes.add(index);
      continue;
    }
    if ((hasSource || hasBanner) && technicalField(line.plain)) { hiddenIndexes.add(index); continue; }
    break;
  }
  // A banner alone is not sufficient to classify an ordinary note as a summary.
  if (!hasSource) return { body: content, metadata: "", hidden: [] };
  let body = "";
  let metadata = "";
  const hidden: HiddenPart[] = [];
  lines.forEach((line, index) => {
    if (!hiddenIndexes.has(index)) { body += line.raw; return; }
    metadata += line.raw;
    const previous = hidden[hidden.length - 1];
    if (previous?.offset === body.length) previous.raw += line.raw;
    else hidden.push({ offset: body.length, raw: line.raw });
  });
  return { body, metadata, hidden };
}

export function summaryReadingView(content: string): { body: string; metadata: string } {
  const { body, metadata } = readingLayout(content);
  return { body, metadata };
}

/** Editing the projection preserves each hidden original byte sequence. Edits
 * within the removed prefix keep those records at the nearest surviving boundary. */
export function updateSummaryBody(original: string, editedBody: string): string {
  const layout = readingLayout(original);
  if (editedBody === layout.body) return original;
  if (!layout.hidden.length) return editedBody;
  const newline = original.match(/\r\n|\n|\r/u)?.[0] || "\n";
  // Keep the exact hidden records together outside the edited scientific body.
  // A complete first heading is the only interior insertion point; this also
  // avoids splitting CRLF pairs or inserting metadata inside a new code fence.
  const title = editedBody.match(/^(?:\uFEFF)?#\s+[^\r\n]*(?:\r\n|\n|\r|$)/u);
  const offset = title?.[0].length || 0;
  const before = editedBody.slice(0, offset);
  const after = editedBody.slice(offset);
  return before + (before && !/[\r\n]$/u.test(before) ? newline : "")
    + layout.metadata + (after && !/[\r\n]$/u.test(layout.metadata) ? newline : "") + after;
}

export function summaryReadingWarnings(metadata: string): string[] {
  const warnings = new Set<string>();
  for (const line of linesOf(metadata)) {
    if (generatedNotice(line.plain)) {
      if (line.plain.startsWith("仅依据摘要")) warnings.add("仅依据摘要，未读取全文。");
      else if (line.plain.startsWith("不完整")) warnings.add("输出不完整，已保留收到的内容。");
      else warnings.add(line.plain);
    }
    if (sourceLine(line.plain) || banner(line.plain)) {
      if (line.plain.includes("仅依据摘要")) warnings.add("仅依据摘要，未读取全文。");
      if (line.plain.includes("没有可读取的内容")) warnings.add("没有可读取的原文，请核对来源。");
      if (line.plain.includes("不完整")) warnings.add("输出不完整，已保留收到的内容。");
      if (line.plain.includes("部分覆盖")) warnings.add("来源仅覆盖部分正文，请核对覆盖范围。");
    }
    const coverage = line.plain.match(/^覆盖范围[：:]\s*纳入\s*(\d+)\s*\/\s*(\d+)\s*个正文片段[，,；;]\s*提供\s*(\d+)\s*\/\s*(\d+)\s*个字符/u);
    if (coverage && /(?:没有完整提供|因篇幅没有提供)/u.test(line.plain)) warnings.add("部分正文片段未完整提供，请核对覆盖范围。");
    if (coverage && (Number(coverage[1]) < Number(coverage[2]) || Number(coverage[3]) < Number(coverage[4]))) warnings.add(`来源仅覆盖 ${coverage[1]}/${coverage[2]} 个正文片段、${coverage[3]}/${coverage[4]} 个字符。`);
  }
  return [...warnings];
}
