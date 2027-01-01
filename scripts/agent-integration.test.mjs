import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { stripTypeScriptTypes } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "node:test";

// Run with Node 24. The tested callbacks come from the current source tree.
// Only the completion IIFE is instrumented to expose its otherwise void promise.
const root = process.env.RWB_TEST_ROOT || process.cwd();
const app = readFileSync(path.join(root, "src/app/App.tsx"), "utf8");
console.log(JSON.stringify({ node: process.version, appSha256: createHash("sha256").update(app).digest("hex") }));
const agent = await import(pathToFileURL(path.join(root, "src/features/agents/agent-operation.ts")));
function between(begin, end) {
  const start = app.indexOf(begin);
  assert.ok(start >= 0, `missing source marker: ${begin}`);
  const stop = app.indexOf(end, start + begin.length);
  assert.ok(stop > start, `missing source marker: ${end}`);
  return app.slice(start, stop).trim();
}
const finishSource = between("  async function finishReadingOperation(", "  function watchSources(");
const persistSource = between("  async function persistChat(", "  async function reviewChatDraft(");
let applySource = between("  function applyAgentEvent(", "  async function submitAgentOperation(");
assert.ok(applySource.includes("void (async () => {"), "completion promise marker changed");
applySource = applySource.replace("void (async () => {", "pending.push((async () => {");
const close = applySource.lastIndexOf("})();");
assert.ok(close >= 0, "completion promise closing marker changed");
applySource = applySource.slice(0, close) + "})());" + applySource.slice(close + "})();".length);
const callbacks = stripTypeScriptTypes(`${finishSource}\n${applySource}\n${persistSource}`, { mode: "strip" });
const compile = new Function("deps", `with (deps) { ${callbacks}; return { applyAgentEvent, finishReadingOperation, persistChat }; }`);

function deferred() {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function fixture({ receiptThrows = false, finishRecovers = false } = {}) {
  const receipt = deferred();
  const state = {
    workspaceId: "ws/a", projectId: "project/a", sessionId: "session/a",
    messages: [{ id: "answer/a", role: "assistant", uiOperationId: "A", text: "answer A", status: "generating" }],
    approvals: [], error: "", requestError: undefined, notices: [], saved: [], drafts: [], refreshes: 0,
  };
  const owner = {
    id: "A", purpose: "normal", adapter: "app-server", stage: "running",
    threadId: "thread/a", turnId: "turn/a", text: "answer A", cancelRequested: false,
    outputClosed: false, overflow: false, feedbackScope: JSON.stringify([state.workspaceId, state.projectId]),
  };
  const gate = { owner,
    owns(id) { return this.owner?.id === id; },
    freezeOutput(id) { if (this.owns(id)) this.owner.outputClosed = true; },
    release(id) { if (!this.owns(id)) return false; this.owner = undefined; return true; },
  };
  const refs = {
    agentOperations: { current: gate }, operationTerminal: { current: new Map() },
    operationActivity: { current: new Map() }, operationReceipts: { current: new Map() },
    operationRecords: { current: new Map([["A", { context: {}, question: "question A" }]]) },
    operationModelRuns: { current: new Map() }, completingOperations: { current: new Set() },
    activeSkill: { current: undefined }, latestInput: { current: "draft A" },
    latestReadingInput: { current: { title: "session A" } }, workspaceChanging: { current: false },
    currentProjectRef: { current: state.projectId },
  };
  const update = (key, value) => { state[key] = typeof value === "function" ? value(state[key]) : value; };
  const pending = [];
  const deps = {
    ...refs, pending,
    getWorkspaceIdentity: () => state.workspaceId,
    feedbackScope: owner.feedbackScope,
    readingStore: {
      get sessionId() { return state.sessionId; },
      get session() { return { id: state.sessionId }; },
      operationSessionId(id) { return id === "A" ? "session/a" : state.sessionId; },
      stream() {},
      async receipt() { if (receiptThrows) throw Error("receipt unavailable"); return await receipt.promise; },
      async finish(id, status, text, extra) {
        state.saved.push({ id, status, text, extra });
        if (receiptThrows && !finishRecovers) throw Error("receipt unavailable during finish retry");
        return { confirmed: true, localSaved: true, sessionId: "session/a", attemptId: id, sequence: 1 };
      },
      draft(text, defaults) { state.drafts.push({ sessionId: state.sessionId, text, defaults }); },
      async flush() { return { confirmed: true, sessionId: state.sessionId }; },
    },
    setMessages: value => update("messages", value), setApprovals: value => update("approvals", value),
    setError: value => update("error", value), setRequestError: value => update("requestError", value),
    flash: value => state.notices.push(value),
    setRetryOwner() {}, clearRetry() {}, isAgentRetry: agent.isAgentRetry, retryState: agent.retryState,
    agentAnswerUpdate: agent.agentAnswerUpdate, reduceAgentEvent: agent.reduceAgentEvent, updateAgentStreamActivity: () => undefined,
    publishOperationActivity() {}, finishOperationActivity: (_id, status, extra) => ({ status, ...extra }),
    stopSourceWatch() {}, releaseAgentOperation: id => gate.release(id),
    rejectActiveSkill(error, id) { if (refs.activeSkill.current?.operationId === id) refs.activeSkill.current.reject(error); },
    async refreshAgentEventState(current = () => true) { if (current()) state.refreshes++; },
    async refreshReadingHistory() { state.refreshes++; },
    agentCompletionError: event => event.status === "failed" ? "provider failed" : "",
    agentFailureFromEvent: event => Error(event.message || "provider failed"), errorText: value => String(value?.message || value),
    async verifyPreparedContext() {}, async verifySourceSnapshots() {}, async call() { return {}; },
  };
  const runtime = compile(deps);
  return { state, owner, gate, refs, deps, receipt, pending, runtime };
}
function startCompletion(f) {
  f.runtime.applyAgentEvent({ kind: "completed", status: "completed", generation: { model: "test" } }, "A");
  assert.equal(f.pending.length, 1, "completion handler must be tracked");
}
function interruptAndBeginB(f, { changeSession = false } = {}) {
  f.refs.operationTerminal.current.set("A", { status: "interrupted", text: "partial A", error: "connection interrupted" });
  f.gate.release("A");
  if (changeSession) { f.state.sessionId = "session/b"; f.state.workspaceId = "ws/b"; f.state.projectId = "project/b"; }
  f.gate.owner = { ...f.owner, id: "B", text: "answer B", outputClosed: false };
  f.state.messages.push({ id: "answer/b", role: "assistant", uiOperationId: "B", text: "answer B", status: "generating" });
  f.state.approvals = [{ requestId: "approval/b", uiOperationId: "B" }];
  f.state.error = "B actionable error";
  f.state.requestError = { scope: "B", id: "B", message: "B request error" };
  f.state.notices = ["B result notice"];
  f.refs.activeSkill.current = { operationId: "B", resolve() { throw Error("A must not resolve B"); }, reject() { throw Error("A must not reject B"); } };
  f.refs.latestInput.current = "draft B";
  f.refs.latestReadingInput.current = { title: "session B" };
}
for (const changeSession of [false, true]) {
  test(`late A receipt preserves B approval and feedback; changed session=${changeSession}`, async () => {
    const f = fixture();
    startCompletion(f);
    interruptAndBeginB(f, { changeSession });
    f.receipt.resolve({ confirmed: true, localSaved: true, sessionId: "session/a", attemptId: "A" });
    await Promise.all(f.pending);
    assert.equal(f.gate.owner?.id, "B");
    assert.deepEqual(f.state.approvals, [{ requestId: "approval/b", uiOperationId: "B" }]);
    assert.equal(f.state.error, "B actionable error");
    assert.deepEqual(f.state.requestError, { scope: "B", id: "B", message: "B request error" });
    assert.deepEqual(f.state.notices, ["B result notice"]);
    assert.equal(f.refs.operationTerminal.current.get("A")?.status, "interrupted");
    assert.equal(f.state.messages.find(message => message.uiOperationId === "B")?.status, "generating");
    assert.equal(f.state.drafts.length, 0, "old operation must not save the current input");
    assert.equal(f.state.saved.length, 1, "the old operation still finishes its own record");
    assert.equal(f.state.saved[0].id, "A");
    assert.equal(f.state.saved[0].status, "interrupted");
    assert.equal(f.state.saved[0].text, "partial A");
    assert.equal(f.refs.activeSkill.current?.operationId, "B");
    assert.equal(f.state.refreshes, 0, "the old completion must not refresh the current UI");
  });
}
test("receipt failure still freezes the completed body and leaves a save retry", async () => {
  const f = fixture({ receiptThrows: true });
  startCompletion(f);
  await Promise.all(f.pending);
  assert.equal(f.refs.operationTerminal.current.get("A")?.status, "completed");
  assert.equal(f.state.messages.find(message => message.uiOperationId === "A")?.status, "completed");
  assert.equal(f.state.messages.find(message => message.uiOperationId === "A")?.text, "answer A");
  assert.equal(f.gate.owner, undefined);
  assert.equal(f.refs.completingOperations.current.has("A"), false);
  assert.ok(f.state.error || f.state.requestError || f.state.saved.some(record => record.extra?.receiptError), "save failure must remain actionable");
  assert.equal(f.state.notices.length, 0, "receipt failure must not produce saved success");
});
test("a receipt retry confirmed by finish allows success only after confirmation", async () => {
  const f = fixture({ receiptThrows: true, finishRecovers: true });
  startCompletion(f);
  await Promise.all(f.pending);
  assert.equal(f.refs.operationTerminal.current.get("A")?.status, "completed");
  assert.equal(f.state.messages.find(message => message.uiOperationId === "A")?.text, "answer A");
  assert.equal(f.state.error, "");
  assert.equal(f.state.requestError, undefined);
  assert.equal(f.state.notices.length, 1);
  assert.match(f.state.notices[0], /已在本地保存/);
});

function manualFixture({ confirmation = { confirmed: true, sessionId: "session/a" }, flushError, waitNotes = false } = {}) {
  const f = fixture();
  f.notesRequested = deferred();
  f.notesResult = deferred();
  Object.assign(f.state, { calls: [], noteSaved: [], detailRefresh: 0, vaultNotes: undefined, localNoteRefreshes: [], broadcasts: [] });
  Object.assign(f.deps, {
    readingSave: {}, inputOwnerReady: true, prompt: "manual draft A", draftOwnerInput: { current: undefined },
    setAgentDraftRetry() {}, async reviewChatDraft() { throw Error("unexpected conflict review"); },
    setDetailRefresh: value => { f.state.detailRefresh = typeof value === "function" ? value(f.state.detailRefresh) : value; },
    setVaultNotes: value => { f.state.vaultNotes = value; },
    entries: result => result.items || [],
    async refreshLocalNotes(noteId) { f.state.localNoteRefreshes.push(noteId); },
    async broadcastNoteSaved(noteId, paperId) { f.state.broadcasts.push({ noteId, paperId }); },
    async call(op, args) {
      f.state.calls.push({ op, args });
      if (op === "reading.get") return { session: { id: args.sessionId }, note: { id: "note/a", title: "Session A", paperId: "paper/a" } };
      if (op === "notes.list") {
        f.notesRequested.resolve();
        return waitNotes ? await f.notesResult.promise : { items: [{ id: "note/a" }] };
      }
      throw Error(`unexpected manual save call: ${op}`);
    },
  });
  Object.assign(f.deps.readingStore, {
    async flush(options) {
      assert.deepEqual(options, { reportUnconfirmed: true });
      if (flushError) throw flushError;
      return confirmation;
    },
    noteSaved(sessionId, result) { f.state.noteSaved.push({ sessionId, result }); },
  });
  f.runtime = compile(f.deps);
  return f;
}
for (const confirmation of [{ confirmed: false, sessionId: "session/a" }, { confirmed: true, sessionId: "session/other" }]) {
  test(`manual save refuses unconfirmed or wrong-session flush: ${JSON.stringify(confirmation)}`, async () => {
    const f = manualFixture({ confirmation });
    await assert.rejects(f.runtime.persistChat(), /本地保存未确认/);
    assert.deepEqual(f.state.calls, []);
    assert.equal(f.state.refreshes, 0);
    assert.deepEqual(f.state.notices, []);
    assert.deepEqual(f.state.noteSaved, []);
  });
}
test("manual save propagates flush failure without reading or announcing success", async () => {
  const f = manualFixture({ flushError: Error("disk unavailable") });
  await assert.rejects(f.runtime.persistChat(), /disk unavailable/);
  assert.deepEqual(f.state.calls, []);
  assert.equal(f.state.refreshes, 0);
  assert.deepEqual(f.state.notices, []);
});
for (const replacement of ["session", "owner"]) {
  test(`manual save waiting on notes list ignores a replacement ${replacement}`, async () => {
    const f = manualFixture({ waitNotes: true });
    const saving = f.runtime.persistChat();
    await f.notesRequested.promise;
    if (replacement === "session") f.state.sessionId = "session/b";
    else f.gate.owner = { ...f.owner, id: "B" };
    f.notesResult.resolve({ items: [{ id: "note/a" }] });
    await saving;
    assert.deepEqual(f.state.notices, []);
    assert.equal(f.state.vaultNotes, undefined);
    assert.deepEqual(f.state.localNoteRefreshes, []);
    assert.deepEqual(f.state.broadcasts, []);
  });
}
test("manual save announces success after matching confirmation and current-note refresh", async () => {
  const f = manualFixture();
  await f.runtime.persistChat();
  assert.deepEqual(f.state.calls.map(entry => entry.op), ["reading.get", "notes.list"]);
  assert.equal(f.state.noteSaved[0]?.sessionId, "session/a");
  assert.deepEqual(f.state.vaultNotes, [{ id: "note/a" }]);
  assert.deepEqual(f.state.localNoteRefreshes, ["note/a"]);
  assert.deepEqual(f.state.broadcasts, [{ noteId: "note/a", paperId: "paper/a" }]);
  assert.equal(f.state.notices.length, 1);
  assert.match(f.state.notices[0], /已保存到《Session A》/);
});
