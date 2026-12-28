export type HelpTopic = { title: string; content: string };

/** Section markers permit standard Markdown spacing and Windows newlines. */
export function parseHelpDocument(markdown: string): Record<string, HelpTopic> {
  markdown = markdown.replaceAll("\r\n", "\n");
  const headings = [
    ...markdown.matchAll(
      /^## (.+)\r?\n(?:\r?\n)*<!-- help:([a-zA-Z][\w-]*) -->\r?\n/gm,
    ),
  ];
  return Object.fromEntries(
    headings.map((heading, index) => [
      heading[2],
      {
        title: heading[1],
        content: markdown
          .slice(
            heading.index! + heading[0].length,
            headings[index + 1]?.index ?? markdown.length,
          )
          .trim(),
      },
    ]),
  );
}
