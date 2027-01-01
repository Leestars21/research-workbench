// Run with Node 22.18+ from a checkout with dependencies already installed.
import assert from "node:assert/strict";
import test from "node:test";
import { AgentOperationGate, agentAnswerUpdate } from "../src/features/agents/agent-operation.ts";
import { remarkAnswerMath } from "../src/features/agents/answer-math.ts";
import { remarkReadableEmphasis } from "../src/shared/markdown-emphasis.ts";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ReactMarkdown from "react-markdown";
import remarkMath from "remark-math";
import remarkGfm from "remark-gfm";
import rehypeKatex from "rehype-katex";
import { transformUrl } from "../src/features/notes/markdown-policy.ts";

function render(text, phase = "generating") {
  return renderToStaticMarkup(createElement(ReactMarkdown, {
    children: text,
    remarkPlugins: [remarkMath, remarkGfm, [remarkAnswerMath, phase], remarkReadableEmphasis],
    rehypePlugins: [rehypeKatex],
    urlTransform: (url, key, node) => transformUrl(url, key, node.tagName),
  }));
}

const prefix = "开头 **正确**\n\n下面的公式用于生成实验数据：\n\n$$\n";
const restart = "# 标题\n正文 **重点** [P1](rwb://cite/P1)";

test("unfinished display never consumes a Markdown restart", () => {
  for (const phase of ["generating", "final"]) {
    const html = render(prefix + restart, phase);
    assert.doesNotMatch(html, /katex-error/);
    assert.match(html, /<h1>标题<\/h1>/);
    assert.match(html, /<strong>重点<\/strong>/);
    assert.match(html, /href="rwb:\/\/cite\/P1"/);
    assert.equal(html.includes("公式未闭合"), phase === "final");
  }
});

test("split closing fence and incomplete TeX wait for the full delimiter", () => {
  const formula = "$$\n\\frac{1}{2}\n$$";
  for (let i = 1; i < formula.length; i++)
    assert.doesNotMatch(render(formula.slice(0, i)), /class="katex/);
  assert.match(render(formula), /class="katex-display"/);
  assert.match(render("$$\n\\frac{", "final"), /公式未闭合/);
});

test("complete bad formula remains local, preserving later prose", () => {
  const html = render("$$\n\\frac{\n$$\n\n" + restart, "final");
  assert.match(html, /class="katex-error"/);
  assert.match(html, /<h1>标题<\/h1>/);
  assert.match(html, /href="rwb:\/\/cite\/P1"/);
});

test("valid inline, display, quoted math, GFM and literal code", () => {
  const html = render("中文 $x$ 和 **重点**\n\n$$\r\ny\r\n$$\r\n\r\n> $$\n> z\n> $$\n\n~~删除~~");
  assert.equal(html.match(/class="katex"/g)?.length, 3);
  assert.equal(html.match(/class="katex-display"/g)?.length, 2);
  assert.match(html, /<del>删除<\/del>/);
  const code = render("`$$`\n\n```txt\n$$\n# 标题\n[P1](rwb://cite/P1)\n```\n\n\\$\\$", "final");
  assert.doesNotMatch(code, /katex|公式未闭合|<h1>|href=/);
  assert.match(code, /<code>\$\$<\/code>/);
});

const scope = {threadId: "thread", turnId: "turn"};
const retry = {kind: "error", willRetry: true};
const delta = (delta, itemId) => ({kind: "delta", params: {delta, itemId}});
const item = (method, id, text) => ({kind: "item", method, params: {item: {type: "agentMessage", id, text}}});
function setup() {
  const gate = new AgentOperationGate();
  const owner = gate.begin("op", "normal", "app-server");
  gate.sending("op");
  return {gate, owner};
}

test("buffered retry, stale packets, authoritative completion, new operation", () => {
  const {gate, owner} = setup();
  for (const e of [delta(prefix, "old"), retry, item("item/started", "new"), delta("late", "old"), delta(restart, "new")])
    assert.equal(gate.receive({...scope, ...e}), "buffer");
  const previews = gate.bind("op", scope).map(e => agentAnswerUpdate(owner, e));
  assert.deepEqual(previews, [prefix, undefined, undefined, undefined, restart]);
  assert.equal(owner.text, restart);
  assert.equal(agentAnswerUpdate(owner, item("item/completed", "old", "stale")), undefined);
  assert.equal(agentAnswerUpdate(owner, item("item/completed", "new", restart + "!")), restart + "!");
  assert.equal(owner.text, restart + "!");
  assert.equal(gate.receive({...scope, turnId: "other", ...retry}), "ignore");
  gate.freezeOutput("op");
  assert.equal(gate.receive({...scope, ...delta("late")}), "ignore");
  gate.release("op");
  assert.equal(gate.begin("next", "normal", "app-server").text, "");
});

test("no restart on notice alone, isolate ambiguous preview, replace snapshot", () => {
  const {owner} = setup();
  agentAnswerUpdate(owner, delta(prefix));
  agentAnswerUpdate(owner, {kind:"error", params:{willRetry:true}});
  assert.equal(agentAnswerUpdate(owner, delta("")), undefined);
  assert.equal(owner.text, prefix);
  assert.equal(agentAnswerUpdate(owner, delta(restart)), restart);
  assert.equal(agentAnswerUpdate(owner, item("item/completed", "new", restart)), restart);
  assert.equal(owner.text, restart);
});

test("resumed item keeps canonical prefix, changed item starts fresh", () => {
  const {owner} = setup();
  agentAnswerUpdate(owner, delta("a", "one"));
  agentAnswerUpdate(owner, retry);
  assert.equal(agentAnswerUpdate(owner, delta("b", "one")), "b");
  assert.equal(owner.text, "ab");
  agentAnswerUpdate(owner, retry);
  assert.equal(agentAnswerUpdate(owner, delta("c", "two")), "c");
  assert.equal(owner.text, "c");
  agentAnswerUpdate(owner, {kind:"error", willRetry:false});
  assert.equal(owner.text, "c");
});

test("explicit restart can reuse the item id and repeated events stay deduplicated", () => {
  const {gate, owner} = setup();
  gate.bind("op", scope);
  for (const e of [delta(prefix, "same"), retry, item("item/started", "same")])
    agentAnswerUpdate(owner, e);
  const packet = {...scope, ...delta(restart, "same"), eventId:"delta-1"};
  assert.equal(gate.receive(packet), "accept");
  assert.equal(agentAnswerUpdate(owner, packet), restart);
  assert.equal(gate.receive(packet), "ignore");
  assert.equal(owner.text, restart);
  gate.cancel("op");
  assert.equal(gate.receive({...scope, ...item("item/completed", "same", "late")}), "ignore");
  assert.equal(owner.text, restart);
});

test("longer fences and single-line math follow remark-math semantics", () => {
  assert.doesNotMatch(render("$$$\nx\n$$"), /class="katex/);
  assert.match(render("$$$\nx\n$$$"), /class="katex-display"/);
  assert.match(render("$$x$$"), /class="katex"/);
  assert.doesNotMatch(render("$$$\n$$\n# 标题"), /katex-error/);
});
