// Run from the workbench root with Node 24. No DOM or external services.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const requireRoot = createRequire(resolve("package.json"));
const ts = requireRoot("typescript");
const folder = "src/features/research-roles/";
const view = await import(pathToFileURL(resolve(folder + "candidate-view.ts")));
const file = resolve(process.env.CANDIDATE_ROOT || ".", folder + "ResearchCandidates.tsx");
const js = ts.transpileModule(readFileSync(file, "utf8"), {
  fileName: file, compilerOptions: {
    target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX
  }
}).outputText;
console.log("Component", file);

class ButtonNode {
  constructor(id, parent, focus) {
    this.dataset = { candidateId: id };
    this.parentElement = parent;
    this.focus = focus;
  }
  closest(selector) { return selector === "button[data-candidate-id]" ? this : null; }
  scrollIntoView() {}
}

// Execute the real component and JSX handlers with persistent hook slots.
// Effects (timers, scroll resets) are deliberately omitted.
function fixture() {
  const slots = [], frames = [], calls = [];
  let cursor, focused, buttons;
  const hooks = {
    useEffect() {},
    useRef(value) { return slots[cursor++] ??= { current: value }; },
    useState(initial) {
      const i = cursor++;
      if (!(i in slots)) slots[i] = typeof initial === "function" ? initial() : initial;
      return [slots[i], value => { slots[i] = value; }];
    }
  };
  const modules = {
    react: hooks, "react/jsx-runtime": requireRoot("react/jsx-runtime"),
    "../../shared/ui": { Button: "action" }, "./candidate-view": view
  };
  const exports = {};
  Function("exports", "require", "Element", "requestAnimationFrame", js)(
    exports, name => modules[name], ButtonNode, fn => frames.push(fn)
  );
  const items = ["A","B","C"].map(id => ({ id, title: id, inLibrary: true }));
  const list = { querySelectorAll: () => buttons };
  function render(runId = "r") {
    cursor = 0;
    const tree = exports.default({
      run: { runId, items }, busy: false, actions: () => null,
      onProject: p => calls.push(["project", p]), onOpen: p => calls.push(["open", p])
    });
    const nodes = [];
    function visit(node) {
      if (Array.isArray(node)) return node.forEach(visit);
      if (!node?.props) return;
      nodes.push(node.props);
      visit(node.props.children);
    }
    visit(tree);
    const pane = nodes.find(n => n.className === "research-candidate-list");
    pane.ref.current = list;
    const rows = nodes.filter(n => "aria-pressed" in n);
    buttons = rows.map(n => {
      const id = n["data-candidate-id"];
      return new ButtonNode(id, list, () => { focused = id; });
    });
    return { pane, rows, nodes };
  }
  render().nodes.find(n => n["aria-label"] === "候选范围").onChange({ target: { value: "library" } });
  return {
    render, list, items, calls, buttons: () => buttons,
    flush() { frames.splice(0).forEach(f => f()); return focused; }
  };
}

for (const [selected, origin, key, expected] of [
  ["A","C","ArrowUp","B"], ["A","B","ArrowDown","C"], ["C","B","ArrowUp","A"],
  ["A","A","ArrowDown","B"], ["C","C","ArrowDown","C"], ["A","A","ArrowUp","A"],
  ["A","B","Home","A"], ["A","B","End","C"], ["B","unknown","ArrowDown","C"],
  ["B","foreign","ArrowUp","A"], ["B","none","ArrowDown","C"]
]) {
  test([selected, origin, key, expected].join(" "), () => {
    const f = fixture();
    f.render().rows.find(n => n["data-candidate-id"] === selected).onClick();
    const { pane } = f.render();
    const target = origin === "foreign" ? new ButtonNode("C", {}) :
      origin === "unknown" ? new ButtonNode("X", f.list) :
      f.buttons().find(b => b.dataset.candidateId === origin) ?? f.list;
    let prevented = false;
    pane.onKeyDown({ key, target, currentTarget: f.list, preventDefault() { prevented = true; } });
    assert.ok(prevented);
    const { rows, nodes } = f.render();
    const focus = f.flush();
    const pressed = rows.filter(n => n["aria-pressed"]).map(n => n["data-candidate-id"]);
    const detail = nodes.find(n => n.className === "research-candidate-detail");
    assert.deepEqual(f.calls, []);
    for (const label of ["关联项目","打开文献"]) nodes.find(n => n.children === label).onClick();
    const paper = f.items.find(p => p.id === expected);
    assert.deepEqual([focus, pressed, detail["data-candidate-id"], f.calls.map(c => c[1].id)],
      [expected, [expected], expected, [expected, expected]]);
    assert.deepEqual(f.calls.map(c => c[0]), ["project","open"]);
    for (const [, p] of f.calls) assert.equal(p, paper);
  });
}

for (const stale of [true, false]) {
  test(stale ? "ignore previous run handler" : "cancel previous run frame", () => {
    const f = fixture();
    const { pane } = f.render();
    const event = { key: "ArrowDown", target: f.buttons()[0], currentTarget: f.list, preventDefault() {} };
    if (stale) f.render("next");
    pane.onKeyDown(event);
    if (!stale) f.render("next");
    assert.equal(f.flush(), undefined);
    if (stale) assert.equal(f.render("next").rows[0]["aria-pressed"], true);
  });
}
