import test from 'node:test';
import assert from 'node:assert/strict';
import { createReadingStore } from '../src/app/reading-store.ts';

async function setup(t) {
  const states = [], events = [], receiptCalls = [];
  const hooks = {};
  const store = createReadingStore({
    changed: state => states.push(state), restored() {}, newId: () => 'writer',
    async call(op, args) {
      const { sessionId, attemptId } = args;
      const session = { id: sessionId, revision: 1, draft: '' };
      if (op === 'reading.get') return { session };
      if (op === 'reading.begin') return { session, attempt: { id: attemptId, sessionId, messageId: 'answer', status: 'generating', sequence: 0 } };
      if (op === 'reading.event') {
        events.push(args);
        return await hooks.event?.(args) ?? { session, attempt: { ...args, id: attemptId }, localSaved: true };
      }
      if (op === 'reading.receipt') {
        receiptCalls.push(args);
        return await hooks.receipt?.(args) ?? { session, attempt: { id: attemptId, sessionId }, localSaved: true, currentAttempt: true };
      }
      if (op === 'reading.save') return { session: { ...session, ...args } };
      throw Error('Unexpected IPC: ' + op);
    },
  });
  t.after(() => store.dispose());
  await store.load('A');
  await store.begin('run', {});
  return { store, hooks, states, events, receiptCalls, phase: () => states.at(-1).header };
}

test('finish returns confirmation for the exact terminal session, attempt and sequence', async t => {
  const { store, phase } = await setup(t);
  const result = await store.finish('run', 'completed', 'answer');
  assert.deepEqual(result, { confirmed: true, sessionId: 'A', attemptId: 'run', sequence: 1, currentAttempt: true });
  assert.equal(phase(), 'saved');
  assert.deepEqual(await store.flush({ reportUnconfirmed: true }), result);
});

test('localSaved false cannot confirm the terminal text; manual flush retries the same packet', async t => {
  const { store, hooks, events, phase } = await setup(t);
  hooks.event = args => ({ attempt: { ...args, id: args.attemptId }, localSaved: false });
  assert.equal((await store.finish('run', 'completed', 'answer')).confirmed, false);
  assert.equal(phase(), 'unconfirmed');
  assert.equal((await store.flush({ reportUnconfirmed: true })).confirmed, false);
  assert.equal(events.length, 2);
  assert.deepEqual(events.map(event => event.sequence), [1, 1]);
  hooks.event = undefined;
  assert.equal((await store.flush({ reportUnconfirmed: true })).confirmed, true);
  assert.equal(phase(), 'saved');
});

test('a wrong sequence remains unconfirmed and can never be acknowledged by a receipt', async t => {
  const { store, hooks, phase } = await setup(t);
  hooks.event = args => ({ attempt: { ...args, id: args.attemptId, sequence: 0, text: 'old' }, localSaved: true });
  assert.equal((await store.finish('run', 'completed', 'answer')).confirmed, false);
  await store.receipt('run', {});
  assert.equal((await store.flush({ reportUnconfirmed: true })).confirmed, false);
  assert.equal(phase(), 'unconfirmed');
});

test('a receipt for another attempt stays retryable and cannot update the protected provider', async t => {
  const { store, hooks, receiptCalls, phase } = await setup(t);
  hooks.receipt = args => ({ localSaved: true, attempt: { id: 'old', sessionId: args.sessionId } });
  assert.equal((await store.receipt('run', { threadId: 'foreign' })).confirmed, false);
  assert.equal((await store.finish('run', 'completed', 'answer')).confirmed, false);
  assert.equal(receiptCalls.length, 2);
  assert.equal(phase(), 'unconfirmed');
  hooks.receipt = undefined;
  assert.equal((await store.flush({ reportUnconfirmed: true })).confirmed, true);
});

test('an archived receipt cannot confirm the current attempt even when locally saved', async t => {
  const { store, hooks, phase } = await setup(t);
  hooks.receipt = args => ({ localSaved: true, currentAttempt: false, attempt: { id: args.attemptId, sessionId: args.sessionId } });
  const receipt = await store.receipt('run', {});
  assert.equal(receipt.confirmed, false);
  assert.equal(receipt.currentAttempt, false);
  assert.equal((await store.finish('run', 'completed', 'answer')).confirmed, false);
  assert.equal((await store.flush({ reportUnconfirmed: true })).confirmed, false);
  assert.equal(phase(), 'unconfirmed');
});

test('receipt exceptions leave the completed body terminal; automatic and manual retries stay explicit', async t => {
  const { store, hooks, events, receiptCalls, phase } = await setup(t);
  hooks.receipt = () => { throw Error('receipt disk'); };
  await assert.rejects(store.receipt('run', {}), /receipt disk/);
  await assert.rejects(store.finish('run', 'completed', 'answer'), /receipt disk/);
  assert.equal(events.at(-1).status, 'completed');
  assert.equal(events.at(-1).text, 'answer');
  assert.equal(phase(), 'failed');
  assert.equal(receiptCalls.length, 2);
  hooks.receipt = undefined;
  assert.equal((await store.flush({ reportUnconfirmed: true })).confirmed, true);
  assert.equal(phase(), 'saved');
});

test('an old completion receipt cannot confirm the new retry', async t => {
  const { store, hooks, phase } = await setup(t);
  await store.finish('run', 'failed', 'partial');
  await store.begin('new', { retryOf: 'run' });
  hooks.receipt = args => ({ localSaved: true, currentAttempt: false, attempt: { id: args.attemptId, sessionId: args.sessionId } });
  const old = await store.receipt('run', {});
  assert.equal(old.confirmed, false);
  assert.equal(old.currentAttempt, false);
  assert.equal(phase(), 'generating');
  hooks.receipt = undefined;
  const current = await store.finish('new', 'completed', 'new answer');
  assert.equal(current.confirmed, true);
  assert.equal(current.attemptId, 'new');
  assert.equal(phase(), 'saved');
});

test('default flush blocks existing switch and delete callers on unconfirmed writes', async t => {
  const { store, hooks } = await setup(t);
  hooks.event = args => ({ attempt: { ...args, id: args.attemptId }, localSaved: false });
  await store.finish('run', 'completed', 'answer');
  await assert.rejects(store.flush(), error => {
    assert.equal(error.confirmation.confirmed, false);
    assert.equal(error.confirmation.sessionId, 'A');
    assert.equal(error.confirmation.attemptId, 'run');
    return /未确认/.test(error.message);
  });
});
