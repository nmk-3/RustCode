// JSON の整形と検査をするプラグイン(JavaScript の例)。
"use strict";

const rustcode = require("./rustcode");

// 大きな整数などが丸められないように、数値は元の書き方のまま残す。
const hasRawNumbers = typeof JSON.rawJSON === "function" && typeof JSON.isRawJSON === "function"
  && JSON.parse("1", (_key, _value, context) => context?.source) === "1";

function parse(text) {
  if (hasRawNumbers) {
    return JSON.parse(text, (_key, value, context) =>
      typeof value === "number" ? JSON.rawJSON(context.source) : value);
  }
  const value = JSON.parse(text);
  // Older engines cannot recover original number tokens after parsing. Only proceed
  // when each token will round-trip byte for byte; numbers inside strings are skipped.
  const tokens = /"(?:[^"\\]|\\.)*"|-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/g;
  for (const [token] of text.matchAll(tokens)) {
    if (token[0] !== '"' && JSON.stringify(Number(token)) !== token) {
      throw new Error("この Node.js では数値の元の表記を保てないため、変換しません。");
    }
  }
  return value;
}

const sortKeys = (value) => {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (value === null || typeof value !== "object" || JSON.isRawJSON?.(value)) return value;
  return Object.fromEntries(Object.keys(value).sort().map((key) => [key, sortKeys(value[key])]));
};

async function indent() {
  const setting = await rustcode.config.get("indent");
  return setting === "tab" ? "\t" : Number(setting);
}

// 非同期処理の間に表示中の文書や選択は変わり得るため、変換結果だけを新しいタブへ。
async function convert(context, change) {
  const selected = context.selection !== "";
  if (selected && context.selectionTruncated !== false) {
    await rustcode.window.notify("選択内容が省略されたため、変換しません");
    return;
  }
  if (!selected && !context.path) {
    await rustcode.window.notify("無題の文書は選択範囲を指定するか、保存してから変換してください");
    return;
  }
  const current = selected ? null : await rustcode.editor.get();
  if (current && current.path !== context.path) {
    await rustcode.window.notify("表示中の文書が変わったため、変換しません");
    return;
  }
  const source = selected ? context.selection : current.text;
  let value;
  try {
    value = parse(source);
  } catch (error) {
    await rustcode.window.notify(`JSON として読めません: ${error.message}`);
    return;
  }
  let result = await change(value);
  if (!selected && source.endsWith("\n")) result += "\n";
  await rustcode.editor.newDocument(result, "json");
}

const pretty = async (value) => JSON.stringify(value, null, await indent());

rustcode.command("format", (context) => convert(context, pretty));

rustcode.command("minify", (context) => convert(context, (value) => JSON.stringify(value)));

rustcode.command("choose", async (context) => {
  const choice = await rustcode.window.quickPick(
    [
      { label: "整形", value: "format" },
      { label: "キーを並べ替えて整形", value: "sort" },
      { label: "1 行に圧縮", value: "minify" },
    ],
    { title: "JSON の変換" },
  );
  if (choice === null) return;
  const changes = {
    format: pretty,
    sort: (value) => pretty(sortKeys(value)),
    minify: (value) => JSON.stringify(value),
  };
  await convert(context, changes[choice]);
});

// 開いたときと保存したときに、壊れた場所を知らせる。
async function check(context) {
  if (!context.path.toLowerCase().endsWith(".json")) return;
  // 依頼が届くまでに別のタブへ切り替わっていたら、別のファイルの中身なので何もしない。
  const current = await rustcode.editor.get();
  if (current.path !== context.path) return;
  const text = current.text;
  const found = [];
  try {
    if (text.trim()) JSON.parse(text);
  } catch (error) {
    // Node.js の版と誤りの種類で、位置の書き方が違う。
    const offset = / at position (\d+)(?: \(line \d+ column \d+\))?$/.exec(error.message);
    const at = /\(line (\d+) column (\d+)\)$/.exec(error.message);
    let position = offset ? Number(offset[1]) : null;
    if (position === null && at) {
      const rows = text.split("\n");
      const row = Number(at[1]) - 1;
      const col = Number(at[2]) - 1;
      if (row >= 0 && row < rows.length && col >= 0 && col <= rows[row].length) {
        position = rows.slice(0, row).reduce((sum, line) => sum + line.length + 1, 0) + col;
      }
    }
    const known = Number.isSafeInteger(position) && position >= 0 && position <= text.length;
    const lines = text.slice(0, known ? position : 0).split("\n");
    found.push({
      line: lines.length,
      col: [...lines.at(-1)].length + 1,
      severity: "error",
      message: `JSON の書き方が正しくありません: ${error.message}${known ? "" : "（エラー位置は不明です）"}`,
    });
  }
  await rustcode.editor.setDiagnostics(found, context.path);
}

rustcode.on("open", check);
rustcode.on("save", check);

rustcode.run();
