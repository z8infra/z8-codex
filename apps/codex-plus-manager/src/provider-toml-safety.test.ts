import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";
import ts from "typescript";

// Exercise the actual editor helpers against TOML-looking prompt contents.
const source = readFileSync(new URL("./App.tsx", import.meta.url), "utf8");
const app = ts.createSourceFile("App.tsx", source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
const names = new Set([
  "removeRootTomlKey", "splitTomlRootAndTables", "rootTomlStringValue", "codexModelFromConfig",
  "codexProviderStringFromConfig", "codexTopLevelIntFromConfig", "codexRequiresOpenAiAuthFromConfig",
  "tomlStructureMask", "tomlQuotedValue", "tomlDottedKeyPath", "tomlKeyPathName", "codexProviderSectionName",
  "tomlKeyAssignment", "tomlInlineComment", "tomlSectionName", "tomlStringAssignmentValue",
  "setRootTomlLine", "setTomlSectionRawKey", "removeTomlSectionKey", "ensureTrailingNewline", "tomlString",
]);
const helpers = app.statements.filter((node) => ts.isFunctionDeclaration(node) && node.name && names.has(node.name.text));
assert.equal(helpers.length, names.size);
const context = vm.createContext({ PROTOCOL_PROXY_BASE_URL: "http://127.0.0.1:57321/v1" });
vm.runInContext(ts.transpileModule(helpers.map(node => node.getText(app)).join("\n"), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText, context);

for (const quote of ['"""', "'''"]) {
  test(`provider edits preserve ${quote} prompt contents and ignore fake keys`, () => {
    const prompt = `developer_instructions = ${quote}\n[model_providers.vendor]\nbase_url = "https://prompt.invalid"\nexperimental_bearer_token = "prompt-text"\nmodel = "fake-model"\nmodel_context_window = 999\nrequires_openai_auth = true\n${quote}\n`;
    const input = '# comment with """\n' + prompt + 'model_provider = "vendor"\nmodel = "real-model"\nmodel_context_window = 128000\n\n[model_providers.vendor]\nbase_url = "https://relay.example/v1"\nexperimental_bearer_token = "fixture-key"\nrequires_openai_auth = false\n\n[plugins."sample.plugin"]\nenabled = true\n';
    assert.equal(context.rootTomlStringValue(input, "model_provider"), "vendor");
    assert.equal(context.codexModelFromConfig(input), "real-model");
    assert.equal(context.codexTopLevelIntFromConfig(input, "model_context_window"), "128000");
    assert.equal(context.codexProviderStringFromConfig(input, "base_url"), "https://relay.example/v1");
    assert.equal(context.codexRequiresOpenAiAuthFromConfig(input), false);
    let edited = context.setTomlSectionRawKey(input, "model_providers.vendor", "experimental_bearer_token", '"fixture-edited"');
    edited = context.setRootTomlLine(edited, "model", 'model = "edited-model"');
    assert.ok(edited.includes(prompt));
    assert.equal(context.codexProviderStringFromConfig(edited, "experimental_bearer_token"), "fixture-edited");
    assert.equal(context.codexModelFromConfig(edited), "edited-model");
    edited = context.removeTomlSectionKey(edited, "model_providers.vendor", "experimental_bearer_token");
    edited = context.removeRootTomlKey(edited, "model_context_window");
    assert.ok(edited.includes(prompt));
    assert.equal(context.codexProviderStringFromConfig(edited, "experimental_bearer_token"), "");
    assert.equal(context.codexTopLevelIntFromConfig(edited, "model_context_window"), "");
    assert.ok(edited.endsWith('[plugins."sample.plugin"]\nenabled = true\n'));
  });
}
