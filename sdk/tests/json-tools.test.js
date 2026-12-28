// Run with: node --test sdk/tests/json-tools.test.js
"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const source = readFileSync(path.join(__dirname, "../examples/js-json-tools/main.js"), "utf8");

function formatter(legacy) {
  const commands = new Map();
  let original, result, notices;
  const host = {
    command: (id, fn) => commands.set(id, fn), on() {}, run() {},
    // No API for mutating the original: all successful conversions must make a new document.
    editor: {
      get: async () => ({ path: "sample.json", text: original }),
      newDocument: async (value, language) => { assert.equal(language, "json"); result = value; },
    },
    window: { notify: async (message) => notices.push(message) },
  };
  const ctx = vm.createContext({ require: () => host });
  if (legacy) vm.runInContext("JSON.rawJSON = undefined; JSON.isRawJSON = undefined", ctx);
  vm.runInContext(source, ctx);
  return async (text, context = { path: "sample.json", selection: "" }) => {
    original = text;
    result = undefined;
    notices = [];
    await commands.get("minify")(context);
    return [result, notices.length];
  };
}

test("refuses ambiguous document targets and incomplete selection previews", async () => {
  const format = formatter(false);
  for (const context of [
    { path: "switched.json", selection: "" }, { path: "", selection: "" },
    { path: "sample.json", selection: "1", selectionTruncated: true },
  ]) assert.deepEqual(await format("1", context), [undefined, 1]);
  assert.deepEqual(await format("1", { path: "", selection: "2", selectionTruncated: false }), ["2", 0]);
});

test("older engines preserve roundtrippable numbers and ignore digits in strings", async () => {
  const format = formatter(true);
  assert.deepEqual(await format('{"x":"9007199254740993 \\"42\\"", "y":3}'),
    ['{"x":"9007199254740993 \\"42\\"","y":3}', 0]);
});

test("older engines leave the document untouched if number spellings would change", async () => {
  const format = formatter(true);
  for (const text of ["[9007199254740993]", "[1.200]", "[-0]", "[1e999]", "not-json"]) {
    assert.deepEqual(await format(text), [undefined, 1], text);
  }
});

test("raw-number support preserves number spellings, otherwise conversion is refused", async () => {
  const input = "[9007199254740993,1e+300,-0,0.000]";
  const supported = typeof JSON.rawJSON === "function" && typeof JSON.isRawJSON === "function"
    && JSON.parse("1", (_key, _value, ctx) => ctx?.source) === "1";
  assert.deepEqual(await formatter(false)(input), supported ? [input, 0] : [undefined, 1]);
});

test("JSON diagnostics do not report unknown error positions at EOF", async () => {
  const events = new Map();
  let current, diagnostics;
  const host = {
    command() {}, on: (id, fn) => events.set(id, fn), run() {},
    editor: {
      get: async () => ({path: "sample.json", text: current}),
      setDiagnostics: async (found) => {diagnostics = found;},
    },
  };
  vm.runInContext(source, vm.createContext({require: () => host}));
  const check = async text => {
    current = text;
    await events.get("open")({path: "sample.json"});
    return diagnostics;
  };
  const invalid = '{\n "a": [1,]\n}\n';
  const result = await check(invalid);
  assert.equal(result.length, 1);
  assert.notEqual(result[0].line, 4, "misleading EOF location");
  assert.ok(result[0].line === 2 || (result[0].line === 1 && result[0].message.includes("位置は不明")), result[0].message);
  assert.equal((await check('{"a":[1]}')).length, 0);
});
