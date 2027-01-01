// node --test scripts/notification-lifecycle.test.mjs (Node 24, no installation)
import test from "node:test";
import assert from "node:assert/strict";
import { feedbackDuration, startFeedbackClock } from "../src/shared/feedback-lifetime.ts";
import { feedbackKind } from "../src/shared/feedback-origin.ts";
import { AgentOperationGate, retryState, retryVisible, unscopedAgentFailure } from "../src/features/agents/agent-operation.ts";

test("plain and preserved-data notices expire, actionable notices and errors stay", () => {
  assert.equal(feedbackDuration(feedbackKind("已保存")), 5000);
  assert.equal(feedbackDuration(feedbackKind("正在同步")), 5000);
  assert.equal(feedbackDuration("attention", false), 5000);
  assert.equal(feedbackDuration("attention", true), 0);
  assert.equal(feedbackDuration(feedbackKind("保存失败，请重试")), 0);
});

function clock(t) {
  let now = 0, serial = 0;
  const jobs = new Map();
  t.mock.method(performance, "now", () => now);
  globalThis.window = {
    setTimeout(fn, ms) { jobs.set(++serial, { fn, at: now + ms }); return serial; },
    clearTimeout(id) { jobs.delete(id); },
  };
  globalThis.Node = EventTarget;
  t.after(() => { delete globalThis.window; delete globalThis.Node; });
  const el = new EventTarget();
  el.matches = () => false;
  return { el, jobs, fire: type => el.dispatchEvent(new Event(type)), tick(ms) {
    now += ms;
    for (const [id, job] of jobs) if (job.at <= now) { jobs.delete(id); job.fn(); }
  }};
}

test("hover and focus independently pause the remaining time", t => {
  const { el, tick, fire, jobs } = clock(t);
  let closed = 0;
  const dispose = startFeedbackClock(el, 5000, () => closed++);
  tick(2000); fire("mouseenter"); fire("focusin"); tick(8000);
  fire("mouseleave"); tick(7000); fire("focusout"); tick(2999);
  assert.equal(closed, 0);
  tick(1); assert.equal(closed, 1);
  dispose(); fire("focusin"); fire("focusout"); assert.equal(jobs.size, 0);
});

test("manual close/unmount cancels timers, a queued callback cannot dismiss its replacement", t => {
  const { el, tick, jobs } = clock(t);
  let text = "first";
  const clear = () => text = "";
  const dispose = startFeedbackClock(el, 5000, clear);
  const stale = jobs.get(1).fn;
  tick(4500); dispose(); assert.equal(jobs.size, 0);
  text = "second";
  const disposeNext = startFeedbackClock(el, 5000, clear);
  stale(); tick(4999); assert.equal(text, "second");
  disposeNext(); tick(5001); assert.equal(text, "second");
});

const identity = { threadId: "thread", turnId: "turn", uiOperationId: "attempt-a" };
const retry = { ...identity, kind: "error", willRetry: true, eventId: "1" };
function begin() {
  const gate = new AgentOperationGate();
  const owner = gate.begin(identity.uiOperationId, "normal", "app-server", "ws/a");
  gate.sending(owner.id);
  assert.equal(gate.receive(retry), "buffer");
  const [accepted] = gate.bind(owner.id, identity);
  assert.equal(retryState(owner, accepted), true);
  return { gate, owner };
}

test("buffer replay, duplicate, nested retry, usage and actual output", () => {
  const { gate, owner } = begin();
  assert.equal(gate.receive(retry), "ignore");
  for (const [payload, expected] of [
    [{ kind: "usage" }, undefined], [{ kind: "delta", text: "" }, undefined],
    [{ kind: "delta", text: "answer" }, false], [{ kind: "error", params: { willRetry: true } }, true],
    [{ kind: "item", method: "item/completed", params: { item: { type: "agentMessage", text: "done" } } }, false],
    [{ kind: "completed", status: "completed" }, false], [{ kind: "completed", status: "failed" }, false],
    [{ kind: "error", message: "quota" }, false],
  ]) {
    const event = { ...identity, ...payload };
    assert.equal(gate.receive(event), "accept");
    assert.equal(retryState(owner, event), expected);
  }
});

test("project, workspace, attempt and idle fallback fence the inline status", () => {
  const { gate, owner } = begin();
  const visible = (scope, id, busy = true) => retryVisible(owner, gate.owner, scope, id, busy);
  assert.equal(visible("ws/a", owner.id), true);
  assert.equal(visible("ws/b", owner.id), false);
  assert.equal(visible("ws2/a", owner.id), false);
  assert.equal(visible("ws/a", "attempt-b"), false);
  assert.equal(visible("ws/a", owner.id, false), false);
  gate.release(owner.id);
  assert.equal(visible("ws/a", owner.id), false);
  gate.begin("attempt-b", "normal", "app-server", "ws/a");
  assert.equal(visible("ws/a", owner.id), false);
});

test("cancel or freeze prevents late retries from resurrecting a status", () => {
  for (const action of ["cancel", "freezeOutput"]) {
    const { gate, owner } = begin();
    gate[action](owner.id);
    assert.equal(retryState(owner, retry), false);
    assert.equal(retryVisible(owner, gate.owner, "ws/a", owner.id, true), false);
  }
});

test("only genuine unscoped failures use the connection fallback", () => {
  assert.equal(unscopedAgentFailure({ kind: "error", message: "offline" }), true);
  for (const fields of [{ willRetry: true }, { params: { willRetry: true } }, { turnId: "old" },
    { params: { uiOperationId: "old" } }, { sessionId: "old" }, { params: { turn: { id: "old" } } }])
    assert.equal(unscopedAgentFailure({ kind: "error", ...fields }), false);
});
