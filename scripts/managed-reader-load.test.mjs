import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";

// Run the Reader's actual request through the IPC boundary, stopping before PDF.js.
const reader = readFileSync(new URL("../src/features/reader/Reader.tsx", import.meta.url), "utf8");
const callAt = reader.indexOf('await call("reader.load"');
const start = reader.lastIndexOf("(async () => {", callAt);
const stop = reader.indexOf("if (!live()) return;", callAt);
assert.ok(start > 0 && start < callAt && callAt < stop);
const load = new Function("paper", "source", "call",
  "return " + stripTypeScriptTypes(reader.slice(start, stop) + "})();"));
const attachmentKey = "rwb-local-" + "a".repeat(64);
const path = "synthetic/document.pdf";
const expectedSha256 = "b".repeat(64);
const sourceSnapshot = Object.freeze({ attachmentKey, path, contentSha256: expectedSha256 });

for (const [name, source, omitPath] of [
  ["first managed open", { attachmentKey }, true],
  ["reactivated tab", { attachmentKey, path, sourceSnapshot }, true],
  ["forced reopen", { attachmentKey, path, sourceSnapshot, reloadToken: 1 }, true],
  ["restored tab", { attachmentKey, path }, true],
  ["versioned jump", { attachmentKey, path, sourceSnapshot, expectedSha256 }, true],
  ["Zotero", { attachmentKey: "ATTACHA1", path, expectedSha256 }, false],
  ["local attachment", { attachmentKey: "local", path }, false],
  ["opened from disk", { path }, false],
  ["unrelated key containing prefix", { attachmentKey: "other-rwb-local-1", path }, false],
]) {
  test(name, async () => {
    const requests = [];
    const paper = { id: "synthetic" };
    await load(paper, Object.freeze(source), (op, args) => requests.push({ op, args }));
    const expected = { paperId: paper.id, ...source };
    if (omitPath) delete expected.path;
    assert.deepEqual(requests, [{ op: "reader.load", args: expected }]);
  });
}
