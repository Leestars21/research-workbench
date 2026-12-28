export type JournalClubSource = {
  paperId?: string;
  title?: string;
  doi?: string;
  page?: number | null;
  quote?: string;
  reference?: string;
  verification?: string;
  url?: string;
};
export type JournalClubMetadata = {
  description?: string;
  sources?: JournalClubSource[];
};
export type DeckPage = {
  title: string;
  body: string;
  original: string;
  links: { label: string; href: string }[];
  estimatedLines: number;
};

const charactersPerLine = 44;
const maximumBodyLines = 14;

export function textWidth(text: string) {
  return [...text].reduce(
    // eslint-disable-next-line no-control-regex -- The width heuristic deliberately classifies the entire ASCII range.
    (sum, character) => sum + (/^[\x00-\x7f]$/.test(character) ? 0.55 : 1),
    0,
  );
}
export function estimatedLines(text: string) {
  return text
    .split("\n")
    .reduce(
      (sum, line) =>
        sum + Math.max(1, Math.ceil(textWidth(line) / charactersPerLine)),
      0,
    );
}
export function sourceLinks(text: string) {
  const links: { label: string; href: string }[] = [];
  const seen = new Set<string>();
  for (const match of text.matchAll(
    /\[([^\]]+)\]\(((?:rwb:\/\/paper\/|https?:\/\/)[^\s)]+)\)/g,
  )) {
    if (seen.has(match[2])) continue;
    seen.add(match[2]);
    links.push({ label: match[1], href: match[2] });
  }
  return links;
}

// Keep each paragraph, display equation, code fence and table intact.
function markdownUnits(text: string) {
  const units: string[] = [];
  let current: string[] = [],
    fence = "",
    equation = false;
  const flush = () => {
    if (current.length) {
      units.push(current.join("\n"));
      current = [];
    }
  };
  for (const line of text.split("\n")) {
    if (!fence && !equation && /^#{1,6}\s+/.test(line)) {
      flush();
      units.push(line);
      continue;
    }
    const marker = line.trim().match(/^(`{3,}|~{3,})/);
    if (marker) {
      if (!fence) {
        flush();
        fence = marker[1][0];
      } else if (marker[1][0] === fence) {
        current.push(line);
        flush();
        fence = "";
        continue;
      }
    }
    if (!fence && line.trim() === "$$") {
      if (!equation) {
        flush();
        equation = true;
      } else {
        current.push(line);
        flush();
        equation = false;
        continue;
      }
    }
    if (!line.trim() && !fence && !equation) flush();
    else current.push(line);
  }
  if (fence || equation)
    throw Error("Markdown 代码块或公式未闭合，请检查后导出。");
  flush();
  const grouped: string[] = [];
  for (const unit of units) {
    const onlyLinks =
      sourceLinks(unit).length > 0 &&
      !unit
        .replace(
          /\[([^\]]+)\]\(((?:rwb:\/\/paper\/|https?:\/\/)[^\s)]+)\)/g,
          "",
        )
        .trim();
    const previous = grouped.at(-1);
    if (onlyLinks && previous && !/^#{1,6}\s+/.test(previous))
      grouped[grouped.length - 1] += "\n\n" + unit;
    else grouped.push(unit);
  }
  return grouped;
}

export function journalClubPlan(
  content: string,
  titleText: string,
): DeckPage[] {
  if (!content.trim()) throw Error("汇报内容为空");
  if (!titleText.trim()) throw Error("汇报标题为空");
  if (textWidth(titleText) > 150)
    throw Error("汇报标题过长，请改为适合封面的完整短标题后导出。");
  const pages: DeckPage[] = [];
  let title = "原文证据",
    body: string[] = [],
    lines = 0,
    sectionOriginal = "",
    part = 1;
  const emit = () => {
    if (!body.length) return;
    const text = body.join("\n\n");
    pages.push({
      title: part === 1 ? title : `${title}（续 ${part}）`,
      body: text,
      original: sectionOriginal + text,
      links: sourceLinks(text),
      estimatedLines: lines,
    });
    body = [];
    lines = 0;
    part++;
  };
  for (const unit of markdownUnits(content.replace(/\r\n?/g, "\n"))) {
    const heading = unit.match(/^(#{1,6})\s+([^\n]+)(?:\n([\s\S]*))?$/);
    let actual = unit;
    if (heading) {
      emit();
      title = heading[2].trim();
      part = 1;
      sectionOriginal = `${heading[1]} ${heading[2]}\n\n`;
      if (textWidth(title) > 70)
        throw Error(`章节标题“${title}”超过两行容量，请使用完整短标题。`);
      actual = heading[3] || "";
      if (!actual.trim()) continue;
    }
    const size = estimatedLines(actual);
    if (size > maximumBodyLines)
      throw Error(
        `章节“${title}”含单个过长段落、公式或表格（估计 ${size} 行，上限 ${maximumBodyLines} 行）。请按完整句子/行拆成多个段落；原文不会自动改写或截断。`,
      );
    const gap = body.length ? 1 : 0;
    if (lines + gap + size > maximumBodyLines) emit();
    body.push(actual);
    lines += (body.length > 1 ? 1 : 0) + size;
  }
  emit();
  if (!pages.length) throw Error("汇报只有标题，没有可导出的正文。");
  if (pages.length > 30)
    throw Error(
      "内容超过30张正文页，请减少完整段落或分成多份导出；不会静默截断。",
    );
  return pages;
}

export function pageSourceFooter(
  page: DeckPage,
  doi: string,
  sources: JournalClubSource[] = [],
) {
  const labels = page.links.map((link) => link.label);
  const footer = labels.length
    ? `来源：${labels.join("；")}`
    : doi
      ? `来源 DOI：${doi}`
      : sources.length
        ? `来源：${sources.length} 篇/条资料，完整标识见演讲备注`
        : "来源：工作站笔记，原文待核验";
  return textWidth(footer) <= 95
    ? footer
    : `来源：${labels.length} 条链接，完整标识见演讲备注`;
}

export function sourceNotes(sources: JournalClubSource[]) {
  return sources
    .map(
      (source, index) =>
        `${source.reference || `来源 ${index + 1}`}\n论文：${source.title || "未提供题名"}\npaperId：${source.paperId || "未提供"}\nDOI：${source.doi || "未提供"}\n页码：${source.page ?? "未知"}\n核验：${source.verification || "pending"}\n链接：${source.url || (source.paperId && source.page ? `rwb://paper/${encodeURIComponent(source.paperId)}/page/${source.page}` : "未提供")}\n原文：\n${source.quote || "未提供"}`,
    )
    .join("\n\n");
}
