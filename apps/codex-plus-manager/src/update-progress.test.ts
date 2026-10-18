import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";
import ts from "typescript";

const source = readFileSync(new URL("./App.tsx", import.meta.url), "utf8");
const ast = ts.createSourceFile("App.tsx", source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
let handler: ts.Node | undefined;
const visit = (node: ts.Node) => {
  if (ts.isVariableDeclaration(node) && node.name.getText(ast) === "performUpdate") handler = node.initializer;
  ts.forEachChild(node, visit);
};
visit(ast);
assert.ok(handler);
const code = ts.transpileModule(`var performUpdate = ${handler.getText(ast)}`, {
  compilerOptions: { target: ts.ScriptTarget.ES2022 },
}).outputText;

test("update UI waits for real bytes, treats install stages as indeterminate, and removes its listener", async () => {
  let callback: ((event: unknown) => void) | undefined;
  let finish!: (value: unknown) => void;
  let ready!: () => void;
  const started = new Promise<void>(resolve => { ready = resolve; });
  let unlistened = false;
  let cleared = false;
  let state: any = { active: false, percent: 0, message: "" };
  const context = vm.createContext({
    updateInstallProgress: state,
    update: { latestVersion: "test", assetName: "fixture.exe", assetUrl: "https://example.invalid/fixture" },
    t: (text: string) => text,
    setUpdateInstallProgress: (value: any) => { state = typeof value === "function" ? value(state) : value; },
    listen: async (_name: string, cb: typeof callback) => { callback = cb; return () => { unlistened = true; }; },
    window: { setTimeout: () => 1, clearTimeout: () => { cleared = true; } },
    run: () => new Promise(resolve => { finish = resolve; ready(); }),
    call: () => {}, setUpdate: () => {}, setUpdateDialogOpen: () => {}, showNotice: () => {},
    isSuccessStatus: (status: string) => status === "ok",
  });
  vm.runInContext(code, context);
  const done = context.performUpdate();
  await started;
  assert.equal(state.indeterminate, true);
  assert.equal(state.percent, 0);
  callback!({ payload: { stage: "downloading", downloadedBytes: 25, totalBytes: 100, percent: 25 } });
  assert.equal(state.percent, 25);
  assert.equal(state.indeterminate, false);
  callback!({ payload: { stage: "downloading", downloadedBytes: 25, totalBytes: null, percent: null } });
  assert.equal(state.indeterminate, true);
  for (const stage of ["writing", "launching"]) {
    callback!({ payload: { stage, downloadedBytes: 100, totalBytes: 100, percent: null } });
    assert.equal(state.indeterminate, true);
    assert.equal(state.active, true);
  }
  finish({ status: "ok", message: "fixture installed", progress: 100 });
  await done;
  assert.equal(state.active, false);
  assert.equal(state.percent, 100);
  assert.equal(state.indeterminate, false);
  assert.equal(unlistened, true);
  assert.equal(cleared, true);
});
