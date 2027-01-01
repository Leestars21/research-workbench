import test from "node:test";
import assert from "node:assert/strict";
import { reduceAgentEvent } from "../src/features/agents/agent-operation.ts";
const delta = (text, itemId) => ({ kind: "delta", params: { delta: text, itemId } });
const item = (method, id, text) => ({ kind: "item", method, params: { item: { type: "agentMessage", id, text } } });
const retry = { kind: "error", willRetry: true };
function setup() {
  const owner = { text: "", cancelRequested: false, outputClosed: false };
  let retryVisible = false, activity = 0, preview = "";
  const apply = event => {
    const result = reduceAgentEvent(owner, event);
    if (!result.accepted) return result;
    activity++;
    if (result.retry !== undefined) retryVisible = result.retry;
    if (result.text !== undefined) preview = result.text;
    return result;
  };
  return { owner, apply, state: () => ({ activity, retryVisible, preview, text: owner.text }) };
}
test("B.started immediately rejects late A.completed without body/activity/retry changes", () => {
  const t = setup(); t.apply(delta("old", "A")); t.apply(retry); t.apply(item("item/started", "B"));
  const before = t.state(); assert.equal(t.apply(item("item/completed", "A", "late")).accepted, false);
  assert.deepEqual(t.state(), before); assert.equal(before.retryVisible, true);
  assert.equal(t.apply(delta("new", "B")).text, "new"); assert.equal(t.owner.text, "new");
});
test("without B.started old A.snapshot cannot consume pending retry, B.delta starts fresh", () => {
  const t = setup(); t.apply(delta("old", "A")); t.apply(retry);
  const before = t.state(); assert.equal(t.apply(item("item/completed", "A", "late")).accepted, false);
  assert.deepEqual(t.state(), before); assert.equal(t.apply(delta("new", "B")).text, "new");
  assert.equal(t.owner.text, "new"); assert.equal(t.state().retryVisible, false);
});
test("identified same-item continuation retains canonical prefix and isolated preview", () => {
  const t = setup(); t.apply(delta("old", "A")); t.apply(retry);
  assert.equal(t.apply(delta("new", "A")).text, "new"); assert.equal(t.owner.text, "oldnew");
  assert.equal(t.state().retryVisible, false);
  const before = t.state(); assert.equal(t.apply(item("item/started", "A")).accepted, false);
  assert.deepEqual(t.state(), before); assert.equal(t.apply(delta("!", "A")).text, "new!");
  assert.equal(t.owner.text, "oldnew!");
});
test("explicit same-id started while pending still restarts", () => {
  const t = setup(); t.apply(delta("old", "A")); t.apply(retry); t.apply(item("item/started", "A"));
  assert.equal(t.apply(delta("new", "A")).text, "new"); assert.equal(t.owner.text, "new");
});
test("idless continuation preserves original and does not blindly clear retry", () => {
  const t = setup(); t.apply(delta("old", "A")); t.apply(retry);
  assert.equal(t.apply(delta("new")).text, "new"); assert.equal(t.owner.text, "oldnew");
  assert.equal(t.state().retryVisible, true);
  const before = t.state(); assert.equal(t.apply(item("item/completed", undefined, "unknown")).accepted, false);
  assert.deepEqual(t.state(), before);
});
test("explicit different-id snapshot replaces, old snapshot/started/delta/error stay rejected", () => {
  const t = setup(); t.apply(delta("old", "A")); t.apply(retry);
  assert.equal(t.apply(item("item/completed", "B", "new")).text, "new");
  for (const event of [item("item/completed", "A", "stale"), item("item/started", "A"), delta("late", "A"),
    { kind: "error", params: { itemId: "A" }, message: "late failure" }, { kind: "reasoning/delta", itemId: "A", summary: "late" }]) {
    const before = t.state(); assert.equal(t.apply(event).accepted, false); assert.deepEqual(t.state(), before);
  }
});
test("same-item snapshot after confirmed continuation is authoritative", () => {
  const t = setup(); t.apply(delta("old", "A")); t.apply(retry); t.apply(delta("new", "A"));
  assert.equal(t.apply(item("item/completed", "A", "oldnew!")).text, "oldnew!");
  assert.equal(t.owner.text, "oldnew!"); assert.equal(t.owner.retryOffset, undefined);
});
test("pending B boundary rejects unknown C packets and admits identity-free B continuation", () => {
  const t = setup(); t.apply(delta("old", "A")); t.apply(retry); t.apply(item("item/started", "B"));
  const before = t.state(); assert.equal(t.apply(delta("wrong", "C")).accepted, false); assert.deepEqual(t.state(), before);
  assert.equal(t.apply(delta("new")).text, "new"); assert.equal(t.owner.answerItemId, "B");
  assert.equal(t.owner.text, "new"); assert.equal(t.state().retryVisible, false);
});
test("cancel and freeze prevent retries/started/snapshots/deltas, terminal preserves text", () => {
  for (const flag of ["cancelRequested", "outputClosed"]) {
    const t = setup(); t.apply(delta("kept", "A")); t.owner[flag] = true;
    for (const event of [retry, item("item/started", "B"), delta("late", "B"), item("item/completed", "A", "stale")])
      assert.equal(t.apply(event).accepted, false);
    const completed = t.apply({ kind: "completed", status: "cancelled" });
    assert.equal(completed.retry, false); assert.equal(completed.text, undefined); assert.equal(t.owner.text, "kept");
  }
});
test("real active error and operation terminal clear retry while preserving partial text", () => {
  for (const event of [{ kind: "error", message: "quota" }, { kind: "completed", status: "failed" }]) {
    const t = setup(); t.apply(delta("kept", "A")); t.apply(retry);
    assert.equal(t.apply(event).retry, false); assert.equal(t.owner.text, "kept");
  }
});
