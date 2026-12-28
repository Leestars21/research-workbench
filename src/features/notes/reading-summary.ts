import { appendSessionExcerpt } from "./session-human-content.ts";

export const readingSummaryFields = [
  { key: "conclusion", title: "核心结论" },
  { key: "judgment", title: "我的判断（可信/存疑点）" },
  { key: "questions", title: "未解决问题" },
  { key: "relationship", title: "与我研究的关系" },
] as const;

export type ReadingSummaryKey = typeof readingSummaryFields[number]["key"];
type Heading = { start: number; end: number; level: number; title: string };
export type ReadingSummarySection = {
  key: ReadingSummaryKey;
  title: string;
  present: boolean;
  ambiguous: boolean;
  content: string;
  start: number;
  end: number;
};

export function readReadingSummary(content: string) {
  const headings: Heading[] = [];
  let fence: { character: string; length: number } | undefined;
  for (const line of content.matchAll(/^.*(?:\n|$)/gm)) {
    const text = line[0].replace(/\r?\n$/, "");
    const delimiter = /^ {0,3}(\x60{3,}|~{3,})(.*)$/.exec(text);
    if (fence) {
      if (delimiter && delimiter[1][0] === fence.character &&
        delimiter[1].length >= fence.length && /^[ \t]*$/.test(delimiter[2]))
        fence = undefined;
      continue;
    }
    if (delimiter) {
      fence = { character: delimiter[1][0], length: delimiter[1].length };
      continue;
    }
    const heading = /^ {0,3}(#{1,6})[ \t]+(.+?)(?:[ \t]+#+)?[ \t]*$/.exec(text);
    if (heading)
      headings.push({
        start: line.index!,
        end: line.index! + line[0].length,
        level: heading[1].length,
        title: heading[2],
      });
  }
  const knownTitles = new Set<string>(readingSummaryFields.map((field) => field.title));
  const sections: ReadingSummarySection[] = readingSummaryFields.map((field) => {
    const matches = headings.filter((heading) => heading.title === field.title);
    const heading = matches[0];
    const end = heading
      ? headings.find((next) => next.start > heading.start &&
          (next.level <= heading.level || knownTitles.has(next.title)))?.start ?? content.length
      : content.length;
    return {
      ...field,
      present: Boolean(heading),
      ambiguous: matches.length > 1,
      content: heading
        ? content.slice(heading.end, end).replace(/^(?:\r?\n)+|(?:\r?\n)+$/g, "")
        : "",
      start: heading?.end ?? content.length,
      end,
    };
  });
  return { sections, unclosedFence: Boolean(fence) };
}

/** Insertion only adds missing headings; existing Markdown is left byte-for-byte. */
export function ensureReadingSummary(content: string) {
  const summary = readReadingSummary(content);
  if (summary.unclosedFence) return content;
  const missing = summary.sections.filter((section) => !section.present);
  if (!missing.length) return content;
  const newline = content.includes("\r\n") ? "\r\n" : "\n";
  return appendSessionExcerpt(content,
    missing.map((section) => "## " + section.title + newline + newline)
      .join(newline));
}

/** Editing one explicit field never replaces another section or unrelated text. */
export function editReadingSummary(
  content: string,
  key: ReadingSummaryKey,
  value: string,
) {
  const summary = readReadingSummary(content);
  if (summary.unclosedFence) return content;
  const section = summary.sections.find((field) => field.key === key);
  if (!section || section.ambiguous) return content;
  if (!section.present) {
    if (!value.trim()) return content;
    const newline = content.includes("\r\n") ? "\r\n" : "\n";
    return appendSessionExcerpt(content,
      "## " + section.title + newline + newline + value);
  }
  const newline = content.includes("\r\n") ? "\r\n" : "\n";
  const body = newline + value + (value ? newline + newline : newline);
  return content.slice(0, section.start) + body + content.slice(section.end);
}
