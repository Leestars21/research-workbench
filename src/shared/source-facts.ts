const sourceDescriptions: Record<string, string> = {
  "parser-output-unverified": "解析结果尚未与原页核对",
  "parser-page-unverified": "解析标注页码尚未核对",
  "pdf-text-verified": "摘录页码已与当前 PDF 核对",
  "pdf-text-layer": "PDF 文本层",
  "fulltext-mineru": "论文正文的自动解析文本",
  "fulltext-pdf-text": "论文正文的 PDF 文本",
  "metadata-abstract": "书目与摘要材料",
};

/** A new request's view of an old AI diagnostic; the stored answer stays intact. */
export function aiHistoryForModel(text: string): string {
  let fence = "";
  return text.split("\n").map(line => {
    const marker = line.trim().match(/^(`{3,}|~{3,}|\$\$)/)?.[1];
    if (marker) { if (!fence) fence = marker[0]; else if (fence === marker[0]) fence = ""; return line; }
    if (fence || /^\s*>/.test(line)) return line;
    return line.split(/(`+[^`]*`+|\$[^$]*\$|“[^”]*”|"[^"]*")/g).map((part, index) => {
      if (index % 2) {
        const code = part.replace(/^`+|`+$/g, "").replace(/^[“"]|[”"]$/g, "");
        return sourceDescriptions[code] || part;
      }
      for (const [code, description] of Object.entries(sourceDescriptions)) part = part.replaceAll(code, description);
      return part;
    }).join("");
  }).join("\n");
}
