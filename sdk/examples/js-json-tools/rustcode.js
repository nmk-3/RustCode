// A small library for writing RustCode plugins in JavaScript (Node.js).
//
// See docs/plugins-process.md for usage. Copy this file into your plugin folder.
// No npm packages are needed.
//
//   const rustcode = require("./rustcode");
//   rustcode.command("hello", async (context, arg) => {
//     await rustcode.editor.replaceSelection("Hello!");
//   });
//   rustcode.run();
//
// Requests to the host return a Promise. console.log output appears in the RustCode "Output" panel.
"use strict";

const util = require("util");

const output = process.stdout.write.bind(process.stdout);
// Standard output carries the protocol, so console.log and friends are redirected to standard error (the Output panel).
const toLog = (...values) => process.stderr.write(util.format(...values) + "\n");
// console.table, dir, time, count, group and others also write to standard output, so replace them all.
const errorConsole = new console.Console(process.stderr, process.stderr);
for (const name of Object.keys(console)) {
  if (typeof errorConsole[name] === "function") console[name] = errorConsole[name].bind(errorConsole);
}

const commandHandlers = new Map();
const eventHandlers = new Map();
const taskHandlers = new Map();
const pending = new Map();
let uiHandler = null;
let nextId = 0;

// Information received from initialize: {id, name, dir, permissions}.
const plugin = {};

// The host refused the request. code is the JSON-RPC error number.
class RustCodeError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "RustCodeError";
    this.code = code;
  }
}

// The host rejects lone surrogates (a string cut in the middle of an emoji), so replace them.
const wellFormed = (key, value) => (typeof value === "string" ? value.replace(/\p{Surrogate}/gu, "\uFFFD") : value);
const send = (message) => output(JSON.stringify(message, wellFormed) + "\n");

// Send and, if that throws (BigInt, circular value), forget the waiting entry.
const request = (id, method, params) => {
  try {
    send({ jsonrpc: "2.0", id, method, params });
  } catch (error) {
    pending.delete(id);
    throw error;
  }
};

// Send a request to the host. Arguments whose value is undefined are not sent.
function call(method, params = {}) {
  nextId += 1;
  const id = nextId;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    request(id, method, params);
  });
}

// A request whose result arrives repeatedly. Resolved by task number. callback receives {task, ok, value, error, done, context}.
async function stream(callback, method, params) {
  nextId += 1;
  const id = nextId;
  return new Promise((resolve, reject) => {
    pending.set(id, {
      resolve: (result) => {
        // Register before the continuation.
        taskHandlers.set(result.task, callback);
        resolve(result.task);
      },
      reject,
    });
    request(id, method, params);
  });
}

const orUndefined = (value) => (value === null ? undefined : value);

const editor = {
  get: () => call("editor.get"),
  getText: () => call("editor.getText"),
  getSelection: () => call("editor.getSelection"),
  setText: (text, path) => call("editor.setText", { text, path: orUndefined(path) }),
  replaceSelection: (text, path) => call("editor.replaceSelection", { text, path: orUndefined(path) }),
  goto: (line, col = 1) => call("editor.goto", { line, col }),
  open: (path) => call("editor.open", { path }),
  // Open a new unnamed tab with the given content. language is "json", "diff", "rust", etc. or an extension.
  newDocument: (text, language) => call("editor.newDocument", { text, language: orUndefined(language) }),
  setDecorations: (decorations, path) => call("editor.setDecorations", { decorations, path }),
  setDiagnostics: (diagnostics, path) => call("editor.setDiagnostics", { diagnostics, path }),
};

const languages = {
  setCompletions: (language, items) => call("languages.setCompletions", { language, items }),
};

const commands = {
  run: (command, arg) => call("commands.run", { command, arg }),
};

const window = {
  notify: (message) => call("window.notify", { message: String(message) }),
  setStatus: (text, { id = "", tooltip = "", command } = {}) =>
    call("window.setStatus", { id, text, tooltip, command }),
  setPanel: (widgets) => call("window.setPanel", { widgets }),
  setView: (view, widgets) => call("window.setView", { view, widgets }),
  viewValues: (view = "") => call("window.viewValues", { view: orUndefined(view) }),
  showView: (view) => call("window.showView", { view }),
  quickPick: (items, { title = "", placeholder = "", multiple = false } = {}) =>
    call("window.quickPick", { items, title, placeholder, multiple }),
  inputBox: ({ title = "", prompt = "", value = "", placeholder = "", password = false } = {}) =>
    call("window.inputBox", { title, prompt, value, placeholder, password }),
  confirm: (message, { title = "", buttons } = {}) => call("window.confirm", { message, title, buttons: orUndefined(buttons) }),
};

const config = { get: (key) => call("config.get", { key }) };

const storage = {
  get: (key) => call("storage.get", { key }),
  set: (key, value) => call("storage.set", { key, value }),
  keys: () => call("storage.keys"),
};

const timers = {
  start: (callback, delayMs, repeat = false) => stream(callback, "timers.start", { delayMs, repeat }),
};

const tasks = {
  cancel: async (task) => {
    const cancelled = await call("tasks.cancel", { task });
    if (cancelled) taskHandlers.delete(task);
    return cancelled;
  },
};

const workspace = {
  root: () => call("workspace.root"),
  list: (path = "", recursive = false) => call("workspace.list", { path, recursive }),
  findFiles: (pattern, limit) => call("workspace.findFiles", { pattern, limit }),
  search: (query, { regex = false, caseSensitive = false, include, limit } = {}) =>
    call("workspace.search", { query, regex, caseSensitive, include, limit }),
  // { exists, isFile, isDir, size, modifiedMs }
  stat: (path) => call("workspace.stat", { path }),
  readFile: (path) => call("workspace.readFile", { path }),
  writeFile: (path, text) => call("workspace.writeFile", { path, text }),
  createDir: (path) => call("workspace.createDir", { path }),
  rename: (from, to) => call("workspace.rename", { from, to }),
  // Moves to the trash by default. With permanent: true it is deleted for good.
  delete: (path, permanent = false) => call("workspace.delete", { path, permanent }),
};

const fs = {
  readFile: (path) => call("fs.readFile", { path }),
  writeFile: (path, text) => call("fs.writeFile", { path, text }),
  list: (path) => call("fs.list", { path }),
  stat: (path) => call("fs.stat", { path }),
  createDir: (path) => call("fs.createDir", { path }),
  rename: (from, to) => call("fs.rename", { from, to }),
  delete: (path, permanent = false) => call("fs.delete", { path, permanent }),
};

// Named processes so it does not clash with the Node global process.
const processes = {
  exec: (command, { cwd, stdin, timeoutMs } = {}) =>
    call("process.exec", { command, cwd, stdin, timeoutMs }),
  spawn: (command, callback, { cwd } = {}) => stream(callback, "process.spawn", { command, cwd }),
  // close: true closes standard input after sending.
  write: (task, data, close = false) => call("process.write", { task, data, close }),
};

const http = {
  request: (url, { method, headers, body, timeoutMs } = {}) =>
    call("http.request", { url, method, headers, body, timeoutMs }),
};

const clipboard = {
  readText: () => call("clipboard.readText"),
  writeText: (text) => call("clipboard.writeText", { text }),
};

async function handle(message) {
  const { id, method } = message;
  if (method === undefined) {
    const waiting = pending.get(id);
    if (!waiting) return;
    pending.delete(id);
    if (message.error) waiting.reject(new RustCodeError(message.error.code, message.error.message));
    else waiting.resolve(message.result);
    return;
  }
  const params = message.params || {};
  if (method === "shutdown") process.exit(0);
  try {
    if (method === "initialize") {
      Object.assign(plugin, params.plugin, { permissions: params.permissions || [] });
      send({ jsonrpc: "2.0", id, result: { events: [...eventHandlers.keys()] } });
      return;
    }
    if (method === "command") {
      const handler = commandHandlers.get(params.id);
      if (!handler) throw new Error(`No function for command ${params.id} (register it with rustcode.command)`);
      await handler(params.context, params.arg);
    } else if (method === "event") {
      await eventHandlers.get(params.name)?.(params.context, params.data);
    } else if (method === "ui") {
      await uiHandler?.(params.event, params.context);
    } else if (method === "task") {
      const handler = taskHandlers.get(params.task);
      if (params.done) taskHandlers.delete(params.task);
      await handler?.(params);
    }
  } catch (error) {
    console.error(error.stack || String(error));
    if (id !== undefined) send({ jsonrpc: "2.0", id, error: { code: -32002, message: String(error) } });
    return;
  }
  if (id !== undefined) send({ jsonrpc: "2.0", id, result: null });
}

// Start handling calls from RustCode. Call this after registering handlers.
function run() {
  let buffer = "";
  process.stdin.setEncoding("utf8");
  process.stdin.on("data", (chunk) => {
    // readline also splits lines on U+2028, so split on '\n' only.
    const lines = (buffer + chunk).split("\n");
    buffer = lines.pop();
    for (const line of lines) {
      if (!line.trim()) continue;
      let message;
      try {
        message = JSON.parse(line);
      } catch (error) {
        console.error(`Ignored a line that is not JSON: ${error.message}`);
        continue;
      }
      handle(message).catch((error) => console.error(error.stack || String(error)));
    }
  });
  process.stdin.on("end", () => process.exit(0));
  process.stdout.on("error", () => process.exit(0));
  process.on("unhandledRejection", (error) => console.error(error?.stack || String(error)));
}

module.exports = {
  RustCodeError,
  plugin,
  command: (id, handler) => commandHandlers.set(id, handler),
  on: (event, handler) => eventHandlers.set(event, handler),
  onUi: (handler) => {
    uiHandler = handler;
  },
  run,
  call,
  stream,
  log: (...values) => call("log", { message: util.format(...values) }),
  editor,
  languages,
  commands,
  window,
  config,
  storage,
  timers,
  tasks,
  workspace,
  fs,
  processes,
  http,
  clipboard,
};
