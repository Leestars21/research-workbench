/**
 * Line-by-line comparison of two versions of a summary. Pure logic, tested in Node.
 */
export type DiffLine = { kind: "same" | "added" | "removed"; text: string };
export type Diff = {
  lines: DiffLine[];
  added: number;
  removed: number;
  /** The texts were too long to align; every line is listed as removed and added. */
  unaligned: boolean;
};

const MAX_CELLS = 4_000_000;

export function diffLines(before: string, after: string): Diff {
  const left = before.replace(/\r\n/g, "\n").split("\n");
  const right = after.replace(/\r\n/g, "\n").split("\n");
  // Lines shared at both ends need no alignment.
  let head = 0;
  while (head < left.length && head < right.length && left[head] === right[head]) head += 1;
  let tail = 0;
  while (
    tail < left.length - head &&
    tail < right.length - head &&
    left[left.length - 1 - tail] === right[right.length - 1 - tail]
  )
    tail += 1;
  const a = left.slice(head, left.length - tail);
  const b = right.slice(head, right.length - tail);
  const lines: DiffLine[] = left.slice(0, head).map((text) => ({ kind: "same", text }));
  let unaligned = false;
  if ((a.length + 1) * (b.length + 1) > MAX_CELLS) {
    unaligned = true;
    for (const text of a) lines.push({ kind: "removed", text });
    for (const text of b) lines.push({ kind: "added", text });
  } else {
    // Longest common subsequence, filled from the end so the walk goes forwards.
    const width = b.length + 1;
    const table = new Uint32Array((a.length + 1) * width);
    for (let i = a.length - 1; i >= 0; i -= 1)
      for (let j = b.length - 1; j >= 0; j -= 1)
        table[i * width + j] =
          a[i] === b[j]
            ? table[(i + 1) * width + j + 1] + 1
            : Math.max(table[(i + 1) * width + j], table[i * width + j + 1]);
    let i = 0;
    let j = 0;
    while (i < a.length && j < b.length) {
      if (a[i] === b[j]) {
        lines.push({ kind: "same", text: a[i] });
        i += 1;
        j += 1;
      } else if (table[(i + 1) * width + j] >= table[i * width + j + 1]) {
        lines.push({ kind: "removed", text: a[i] });
        i += 1;
      } else {
        lines.push({ kind: "added", text: b[j] });
        j += 1;
      }
    }
    for (; i < a.length; i += 1) lines.push({ kind: "removed", text: a[i] });
    for (; j < b.length; j += 1) lines.push({ kind: "added", text: b[j] });
  }
  for (const text of left.slice(left.length - tail)) lines.push({ kind: "same", text });
  return {
    lines,
    added: lines.filter((line) => line.kind === "added").length,
    removed: lines.filter((line) => line.kind === "removed").length,
    unaligned,
  };
}
