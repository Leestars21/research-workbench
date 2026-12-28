// Empties the frontend output directory before a build.
//
// The desktop program embeds everything in `dist`, so files of earlier builds must not stay
// there. Vite empties the directory itself with `fs.rmSync`, and on Windows that call does
// nothing, without an error, when the path contains non-ASCII characters (seen with Node
// 24.11 in a directory under `文档`). Earlier bundles therefore piled up in `dist/assets`
// and were embedded in every program built since. `unlinkSync` and `rmdirSync` do not have
// the problem, so the directory is emptied with them.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const dist = path.join(root, "dist");

function empty(directory) {
  let removed = 0;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const target = path.join(directory, entry.name);
    // A link is removed as a link; what it points to is never followed.
    if (entry.isDirectory() && !entry.isSymbolicLink()) {
      removed += empty(target);
      fs.rmdirSync(target);
    } else {
      fs.unlinkSync(target);
      removed += 1;
    }
  }
  return removed;
}

if (fs.existsSync(dist)) {
  if (fs.lstatSync(dist).isSymbolicLink()) throw new Error("dist 是一个链接，未清理。");
  const removed = empty(dist);
  const left = fs.readdirSync(dist).length;
  if (left) throw new Error(`dist 未能清空，仍有 ${left} 项。`);
  console.log(`dist emptied: ${removed} file(s) of earlier builds removed`);
}
