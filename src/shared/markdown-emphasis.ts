type MarkdownNode = {
  type: string;
  value?: string;
  children?: MarkdownNode[];
  position?: { start: { offset?: number }; end: { offset?: number } };
};

/**
 * CommonMark can leave a Chinese lead-in literal when its closing ** follows punctuation
 * and touches the next Chinese sentence. Recover that short emphasis in parsed text only.
 * Code, formulas, HTML and escaped/entity-decoded source never pass through this repair.
 * The original Markdown and link targets remain unchanged.
 */
export function remarkReadableEmphasis() {
  return (tree: MarkdownNode, file: { value: unknown }) => {
    const source = String(file.value);
    function repair(node: MarkdownNode): MarkdownNode[] {
      const value = node.value;
      const start = node.position?.start.offset;
      const end = node.position?.end.offset;
      if (typeof value !== "string" || start === undefined || end === undefined || source.slice(start, end) !== value)
        return [node];
      const pieces: MarkdownNode[] = [];
      let cursor = 0;
      for (const match of value.matchAll(/\*\*([^*\r\n]{1,180})\*\*/gu)) {
        const at = match.index;
        const content = match[1].trim();
        if (value[at - 1] === "*" || value[at + match[0].length] === "*" || !/\p{Script=Han}/u.test(content)) continue;
        const following = value[at + match[0].length] || "";
        const brokenBoundary = match[1] !== content || /\p{Punctuation}$/u.test(content) && /\p{Script=Han}/u.test(following);
        if (!content || !brokenBoundary) continue;
        if (at > cursor) pieces.push({ type: "text", value: value.slice(cursor, at) });
        const leading = match[1].match(/^\s*/)?.[0] || "";
        const trailing = match[1].match(/\s*$/)?.[0] || "";
        if (leading) pieces.push({ type: "text", value: leading });
        pieces.push({ type: "strong", children: [{ type: "text", value: content }] });
        if (trailing) pieces.push({ type: "text", value: trailing });
        cursor = at + match[0].length;
      }
      if (!pieces.length) return [node];
      if (cursor < value.length) pieces.push({ type: "text", value: value.slice(cursor) });
      return pieces;
    }
    function visit(node: MarkdownNode) {
      if (["code", "inlineCode", "math", "inlineMath", "html"].includes(node.type) || !node.children) return;
      node.children = node.children.flatMap(child => {
        if (child.type === "text") return repair(child);
        visit(child);
        return [child];
      });
    }
    visit(tree);
  };
}
