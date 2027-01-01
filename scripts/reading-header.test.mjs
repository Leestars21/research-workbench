import test from "node:test";
import assert from "node:assert/strict";
import { createReadingStore, readingHeader } from "../src/app/reading-store.ts";

async function setup(t) {
  const states = [], events = [];
  const hooks = {};
  let revision = 0;
  const store = createReadingStore({
    changed: state => states.push(state), restored() {}, newId: () => "writer",
    async call(op, args) {
      const { sessionId, attemptId } = args;
      const session = { id: sessionId, revision: ++revision, draft: "" };
      if (op === "reading.get") return { session };
      if (op === "reading.begin") return { session, attempt: {
        id: attemptId, sessionId, messageId: "answer", status: "generating", sequence: 0,
      } };
      if (op === "reading.save") {
        await hooks.draft?.();
        return { session: { ...session, draft: args.draft } };
      }
      if (op === "reading.receipt") {
        return await hooks.receipt?.(args) ?? { session, attempt: { id: attemptId, sessionId }, localSaved: true };
      }
      assert.equal(op, "reading.event");
      events.push(args);
      const attempt = { ...args, id: attemptId };
      return await hooks.event?.(attempt) ?? { session, attempt, localSaved: true, applied: true };
    },
  });
  t.after(() => store.dispose());
  await store.load("A");
  return { store, hooks, events, states, phase: () => states.at(-1).header };
}

test("continuous stream keeps one accessible label and 750 ms journal cadence", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { store, events, states, phase } = await setup(t);
  await store.begin("run", {});
  states.length = 0;
  for (let i = 1; i <= 120; i++) {
    store.stream("run", "x".repeat(i));
    t.mock.timers.tick(75);
    await new Promise(resolve => setImmediate(resolve));
  }
  assert.deepEqual(events.map(e => e.sequence), Array.from({ length: 12 }, (_, i) => 10 * (i + 1)));
  assert.ok(states.some(s => s.saving) && states.some(s => s.saved));
  assert.ok(states.every(s => s.header === "generating"));
  assert.deepEqual(readingHeader[phase()], ["生成中", "生成中"]);
  await store.finish("run", "completed", "done");
  assert.equal(phase(), "saved");
  assert.equal(readingHeader[phase()][0], "会话已保存");
});

test("queued final write cannot be confirmed by an earlier event", async t => {
  const { store, hooks, phase, states } = await setup(t);
  await store.begin("run", {});
  const first = Promise.withResolvers(), last = Promise.withResolvers();
  hooks.event = a => a.sequence === 1 ? first.promise : last.promise;
  store.stream("run", "x");
  const flushing = store.flush();
  await new Promise(resolve => setImmediate(resolve));
  const end = store.finish("run", "completed", "xy");
  states.length = 0;
  first.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(phase(), "pending");
  assert.ok(states.every(s => s.header === "pending"));
  last.resolve();
  await Promise.all([end, flushing]);
  assert.equal(phase(), "saved");
});

test("failure remains visible through autosaves and retry until confirmed", async t => {
  const { store, hooks, phase, states } = await setup(t);
  await store.begin("run", {});
  hooks.event = () => { throw Error("disk"); };
  store.stream("run", "a");
  await assert.rejects(store.flush(), /disk/);
  assert.equal(phase(), "warning");
  hooks.event = undefined;
  store.stream("run", "ab");
  await store.flush();
  assert.equal(phase(), "warning");
  hooks.event = () => { throw Error("disk"); };
  await assert.rejects(store.finish("run", "completed", "abc"), /disk/);
  assert.equal(phase(), "failed");
  assert.equal(states.at(-1).error, "disk");
  hooks.event = undefined;
  await store.flush();
  assert.equal(phase(), "saved");
});

test("cancel, retry and a late receipt from the previous session", async t => {
  const { store, states, phase } = await setup(t);
  await store.begin("old", {});
  await store.finish("old", "cancelled", "partial");
  assert.equal(store.stream("old", "late"), false);
  await store.begin("new", { retryOf: "old" });
  await store.receipt("old", {});
  assert.equal(phase(), "generating");
  await store.load("B");
  assert.equal(phase(), "saved");
  states.length = 0;
  await store.receipt("old", {});
  await store.finish("new", "interrupted", "partial");
  assert.ok(states.every(s => s.session.id === "B" && s.header === "saved"));
  await store.load("A");
  assert.equal(phase(), "saved");
});

test("stale event or mismatched attempt never confirms the terminal text", async t => {
  const { store, hooks, phase } = await setup(t);
  await store.begin("run", {});
  hooks.event = attempt => ({ applied: false, attempt: { ...attempt, sequence: 0, text: "old" } });
  await store.finish("run", "completed", "new");
  assert.equal(phase(), "unconfirmed");
  await store.receipt("run", {});
  assert.equal(phase(), "unconfirmed");
});

test("failed receipt and draft remain recoverable after unrelated success", async t => {
  const { store, hooks, phase } = await setup(t);
  await store.begin("run", {});
  hooks.receipt = () => { throw Error("receipt"); };
  await assert.rejects(store.receipt("run", {}), /receipt/);
  await assert.rejects(store.finish("run", "completed", "answer"), /receipt/);
  assert.equal(phase(), "failed");
  hooks.receipt = undefined;
  await store.flush();
  assert.equal(phase(), "saved");
  store.draft("question");
  assert.equal(phase(), "pending");
  hooks.draft = () => { throw Error("draft"); };
  await assert.rejects(store.flush(), /draft/);
  await store.receipt("run", {});
  assert.equal(phase(), "failed");
  hooks.draft = undefined;
  await store.flush();
  assert.equal(phase(), "saved");
});

test("late packets cannot reopen a reset view", async t => {
  const { store, phase } = await setup(t);
  await store.begin("old", {});
  await store.resetView();
  await store.receipt("old", {});
  await store.finish("old", "cancelled", "partial");
  assert.equal(store.sessionId, "");
  assert.equal(phase(), "idle");
});

test("wrong receipt cannot clear a current failure or confirm a write", async t => {
  const { store, hooks, phase } = await setup(t);
  await store.begin("old", {});
  await store.finish("old", "cancelled", "partial");
  await store.begin("new", { retryOf: "old" });
  hooks.receipt = () => ({ localSaved: true, attempt: { id: "old", sessionId: "A" } });
  await store.receipt("new", {});
  await store.finish("new", "completed", "text");
  await store.receipt("old", {});
  assert.equal(phase(), "unconfirmed");
  hooks.receipt = undefined;
  await store.receipt("new", {});
  assert.equal(phase(), "saved");
});
