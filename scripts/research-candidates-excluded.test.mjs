import assert from "node:assert/strict";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

const moduleUrl = process.env.CANDIDATE_VIEW_SOURCE
  ? pathToFileURL(process.env.CANDIDATE_VIEW_SOURCE)
  : new URL("../src/features/research-roles/candidate-view.ts", import.meta.url);
const { filterRoleCandidates } = await import(moduleUrl.href);
const ids = rows => rows.map(row => row.id);

function screeningFixture() {
  return [
    { id: "A", title: "低照度误差评估", abstract: "低照度场景实测 5 lx 下的预测误差。", doi: "10.0000/rw-a", screeningStatus: "included", screeningReason: "摘要报告低照度实测", selected: true, noveltyVerified: true },
    { id: "B", title: "低照度误差模拟", abstract: "仅模拟低照度场景的预测误差。", screeningStatus: "excluded", screeningReason: "命中角色排除词：模拟", selected: false, noveltyVerified: true },
    { id: "C", title: "低照度误差研究", screeningStatus: "manual-review", screeningReason: "只有题名，证据不足", selected: false, noveltyVerified: true },
  ];
}

test("S: automatically excluded simulation remains recoverable from the existing excluded filter", () => {
  const rows = screeningFixture();
  assert.deepEqual(ids(filterRoleCandidates(rows, "excluded", "", true)), ["B"]);
  assert.deepEqual(ids(filterRoleCandidates(rows, "all", "", true)), ["A", "B", "C"]);
  assert.deepEqual(ids(filterRoleCandidates(rows, "new", "", true)), ["A"]);
});

test("manual ignore and exclude still appear while ordinary keep and pending remain outside", () => {
  const rows = [
    { id: "auto", screeningStatus: "excluded", noveltyVerified: true },
    { id: "ignored", userDecision: { action: "ignore" }, noveltyVerified: true },
    { id: "excluded", userDecision: { action: "exclude" }, noveltyVerified: true },
    { id: "kept", screeningStatus: "included", userDecision: { action: "keep" }, noveltyVerified: true },
    { id: "pending", screeningStatus: "manual-review", noveltyVerified: true, userDecision: { action: "pending" } },
  ];
  assert.deepEqual(ids(filterRoleCandidates(rows, "excluded", "", true)), ["auto", "ignored", "excluded"]);
  assert.deepEqual(ids(filterRoleCandidates(rows, "keep", "", true)), ["kept"]);
  assert.deepEqual(ids(filterRoleCandidates(rows, "pending", "", true)), ["pending"]);
});

test("scope and text query both apply to automatic and manual exclusions", () => {
  const rows = [...screeningFixture(), { id: "manual", title: "Other topic", screeningReason: "User ignored", userDecision: { action: "ignore" } }];
  assert.deepEqual(ids(filterRoleCandidates(rows, "excluded", "  模拟  ", true)), ["B"]);
  assert.deepEqual(ids(filterRoleCandidates(rows, "excluded", "USER IGNORED", true)), ["manual"]);
  assert.deepEqual(filterRoleCandidates(rows, "excluded", "实测", true), []);
  assert.deepEqual(filterRoleCandidates(rows, "excluded", "no-match", true), []);
});

test("automatic status stays visible alongside manual keep or pending without rewriting either decision", () => {
  const rows = [
    { id: "kept-auto", screeningStatus: "excluded", userDecision: { action: "keep" }, noveltyVerified: true },
    { id: "pending-auto", screeningStatus: "excluded", userDecision: { action: "pending" }, noveltyVerified: true },
  ];
  const before = structuredClone(rows);
  assert.deepEqual(ids(filterRoleCandidates(rows, "excluded", "", true)), ["kept-auto", "pending-auto"]);
  assert.deepEqual(ids(filterRoleCandidates(rows, "keep", "", true)), ["kept-auto"]);
  assert.deepEqual(ids(filterRoleCandidates(rows, "pending", "", true)), ["pending-auto"]);
  assert.deepEqual(rows, before);
});

test("excluded records do not depend on fresh inventory proof and are returned once in original order", () => {
  const rows = [
    { id: "manual", userDecision: { action: "ignore" } },
    { id: "both", screeningStatus: "excluded", userDecision: { action: "exclude" } },
    { id: "auto", screeningStatus: "excluded" },
    { id: "unverified", screeningStatus: "identity-pending" },
  ];
  for (const verified of [true, false]) {
    assert.deepEqual(ids(filterRoleCandidates(rows, "excluded", "", verified)), ["manual", "both", "auto"]);
  }
  assert.deepEqual(filterRoleCandidates(rows, "new", "", false), []);
});

test("other screening states and empty inputs do not create exclusions", () => {
  const rows = ["included", "manual-review", "identity-pending", "archived", "deferred", "blocked-policy", "method-reference"].map(screeningStatus => ({ id: screeningStatus, screeningStatus }));
  rows.push({ id: "legacy" }, { id: "null-decision", userDecision: null });
  assert.deepEqual(filterRoleCandidates(rows, "excluded", "", true), []);
  assert.deepEqual(filterRoleCandidates([], "excluded", "", true), []);
  assert.deepEqual(ids(filterRoleCandidates(rows, "all", "", true)), ids(rows));
});
