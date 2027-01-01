import type { Plugin } from "unified";
import type { Root, RootContent } from "mdast";

// remark-math accepts EOF as the end of a display fence. Only inspect nodes it
// actually parsed as math, never dollar signs in code, escapes or inline math.
export const remarkAnswerMath: Plugin<["generating" | "final"], Root> = function (phase) {
  return (tree, file) => {
    const source = String(file.value);
    const recover = (node: RootContent): RootContent[] => {
      if (node.type !== "math" || !node.position) {
        if ("children" in node) visit(node);
        return [node];
      }
      const { start, end } = node.position;
      const raw = source.slice(start.offset, end.offset);
      const fence = raw.match(/^\${2,}/)?.[0];
      if (!fence) return [node];
      const close = raw.match(/[\r\n](?:[ \t]*>)*[ \t]*(\${2,})[ \t]*$/)?.[1];
      if (close && close.length >= fence.length &&
          (!node.value || end.line - start.line > node.value.split(/\r\n?|\n/).length)) return [node];

      // Reparse just the swallowed body with the same Markdown extensions.
      // A partial TeX expression stays verbatim until the closing fence arrives.
      const body = (this.parse(node.value) as Root).children;
      const prose = body.length > 1 || body.some(part => part.type !== "paragraph" ||
        part.children.some(child => child.type !== "text"));
      // A shorter, still-open nested fence must not re-enter KaTeX.
      if (body.some(part => part.type === "math")) {
        return [{ type: "code", value: phase === "generating" ? raw : "公式未闭合\n" + raw }];
      }
      const literal = prose ? raw.split(/[\r\n]/, 1)[0] : raw;
      const value = phase === "generating" ? literal : "公式未闭合\n" + literal;
      return [{ type: "code", value }, ...(prose ? body : [])];
    };
    function visit(parent: { children: RootContent[] }) {
      parent.children = parent.children.flatMap(recover);
    }
    visit(tree);
  };
};
