use crate::code::{
    language_of,
    testing::{goto, no_errors, outline, refs, robust, Project},
};
use crate::scan::Lang;

const TS: &str = r#"#!/usr/bin/env node
import React, { useState, type FC as Component } from 'react';
import * as path from "path";
import type { Service } from './service';
const { a, b: c, ...rest } = require('./m');

/** Properties. */
export interface Props<T = {}> extends Base<T>, Other.Thing {
  title: string;
  onClick?: (e: Event) => void;
  readonly items: Item[];
  nested: { deep: number };
  [key: string]: any;
  new (x: number): Props;
  method<U>(a: U, b?: string): Promise<Foo>
}

export abstract class Foo<T> extends Bar<T> implements Baz, Qux<T> {
  static #count = 0;
  private readonly name: string = "x";
  handler = (e: Event): void => { this.name; }
  constructor(private readonly svc: Service, public x = 5, plain?: number) {
    super();
    this.extra = new Map<string, Array<number>>();
  }
  get value(): Foo { return this }
  set value(v) { }
  static { let q = 1; }
  async *gen<T>(this: Foo, { a, b: [c1] }: Opts = {}): AsyncGenerator<T> { yield* a; }
  abstract doIt(): void;
  @dec({ a: 1 }) prop!: string;
  [Symbol.iterator]() {}
}

export const enum Color { Red = 1, Green = Red << 1, 'quoted' }
export type Union = | 'a' | { kind: 'b', val: number };
type Fn<T> = T extends (infer U)[] ? U : never;
type Mapped = { readonly [K in keyof Props]?: Props[K] };
namespace A.B { export function f(x: number) { return x } }
declare module 'foo/bar' { export const z: number; }

function over(a: string): string;
function over(a: any) {
  var hoisted = 1;
  if (a) { let inner = /[/'"{]/.test(a); }
  return a ? (hoisted) : 4 / 2 / 1;
}
export const obj = {
  x: 1, y: { z: 2 }, m() { return this.x }, get g() { return 1 },
  arrow: async () => 1, 'str-key': 2, fn: function named() {},
};
const v = <T,>(x: T) => x, w = async <T>(x: T): Promise<Foo<T>> => { return x };
for (const [k, val] of Object.entries(obj)) console.log(`a${`b ${k} ${{ a: 1 }.a}`} {`);
try { v() } catch ({ message }) { label: for (;;) break label }
export default function main() {}
"#;

#[test]
fn typescript_outline() {
    no_errors(Lang::JS, TS);
    robust(Lang::JS, TS);
    assert_eq!(
        outline(Lang::JS, TS),
        [
            "Import React",
            "Import useState",
            "Import Component",
            "Import path",
            "Import Service",
            "Import a",
            "Import c",
            "Constant rest",
            "Interface Props",
            "TypeParam T",
            "Field Props.title: string",
            "Field Props.onClick",
            "Parameter e: Event",
            "Field Props.items: Array",
            "Field Props.nested: Props.nested",
            "Field Props.nested.deep: number",
            "Parameter x: number",
            "Method Props.method: Foo",
            "TypeParam U",
            "Parameter a: U",
            "Parameter b: string",
            "Class Foo",
            "TypeParam Foo.T",
            "Field Foo.#count",
            "Field Foo.name: string",
            "Method Foo.handler",
            "Parameter e: Event",
            "Constructor Foo.constructor",
            "Parameter svc: Service",
            "Field Foo.svc: Service",
            "Parameter x",
            "Field Foo.x",
            "Parameter plain: number",
            "Field Foo.extra: Map",
            "Field Foo.value: Foo",
            "Field Foo.value",
            "Parameter v",
            "Variable q",
            "Method Foo.gen: AsyncGenerator",
            "TypeParam T",
            "Parameter a",
            "Parameter c1",
            "Method Foo.doIt",
            "Field Foo.prop: string",
            "Enum Color",
            "EnumMember Color.Red",
            "EnumMember Color.Green",
            "EnumMember Color.'quoted'",
            "TypeAlias Union",
            "Field Union.kind",
            "Field Union.val: number",
            "TypeAlias Fn",
            "TypeParam T",
            "TypeParam U",
            "TypeAlias Mapped",
            "TypeParam K",
            "Module A",
            "Module A.B",
            "Function B.f",
            "Parameter x: number",
            "Module foo/bar",
            "Constant bar.z: number",
            "Function over: string",
            "Parameter a: string",
            "Function over",
            "Parameter a: any",
            "Variable hoisted",
            "Variable inner",
            "Constant obj: obj",
            "Field obj.x",
            "Field obj.y: obj.y",
            "Field obj.y.z",
            "Method obj.m",
            "Field obj.g",
            "Method obj.arrow",
            "Field obj.'str-key'",
            "Method obj.fn",
            "Variable named",
            "Function v",
            "TypeParam T",
            "Parameter x: T",
            "Function w: Foo",
            "TypeParam T",
            "Parameter x: T",
            "Constant k",
            "Constant val",
            "Parameter message",
            "Function main",
        ]
    );
}

const COMMONJS: &str = r#"'use strict';
var util = require('util');
const { EventEmitter } = require('events');
var defaults = { retries: 3, log: function (m) { console.log(m) } };

function Queue(size) {
  if (!(this instanceof Queue)) return new Queue(size);
  this.items = [];
  this.size = size || defaults.retries;
  var self = this;
  setTimeout(function () { this.notMine = 1; self.items.push(1) }, 10);
}
util.inherits(Queue, EventEmitter);
Queue.prototype.push = function push(item) { return this.items.push(item) };
Queue.prototype = Object.assign(Queue.prototype, { });
Queue.create = (n) => new Queue(n);
Array.prototype.last = function () { return this[this.length - 1] };

exports.version = '1.0';
exports.Queue = Queue;
module.exports.helper = function helper(a, b) {
  return a > b ? a / b : -a++ / 2;
};
class Point { constructor(x) { this.x = x; this.go = this.go.bind(this) } go() {} }
if (a) /re'/.exec(b)
else if (c) for (var i = 0, n = 5; i < n; i++) { let t = i }
var f = async x => { await x }, g = (a, { b, c: [d = 1] }, ...e) => ({ a, b: d });
"#;

#[test]
fn commonjs_outline() {
    no_errors(Lang::JS, COMMONJS);
    robust(Lang::JS, COMMONJS);
    assert_eq!(
        outline(Lang::JS, COMMONJS),
        [
            "Import util",
            "Import EventEmitter",
            "Variable defaults: defaults",
            "Field defaults.retries",
            "Method defaults.log",
            "Parameter m",
            "Class Queue",
            "Parameter size",
            "Field Queue.items",
            "Field Queue.size",
            "Variable self: Queue",
            "Method Queue.push",
            "Variable push",
            "Parameter item",
            "Method Queue.create",
            "Parameter n",
            "Method Array.last",
            "Constant version: string",
            "Import Queue",
            "Function helper",
            "Variable helper",
            "Parameter a",
            "Parameter b",
            "Class Point",
            "Constructor Point.constructor",
            "Parameter x",
            "Field Point.x",
            "Method Point.go",
            "Variable i",
            "Variable n",
            "Variable t",
            "Function f",
            "Parameter x",
            "Function g",
            "Parameter a",
            "Parameter b",
            "Parameter d",
            "Parameter e",
        ]
    );
}

const JSX: &str = r#"import { Button } from './button';
type Props = { title: string; count?: number; onPick(id: string): void };
const Row = ({ title, count = 1 }: Props) => (
  <li className="row" onClick={() => alert(`it's ${title}`)}>
    Don't panic! {/* a { comment */} <b>{count > 1 ? <i>many</i> : 'one'}</b> &amp; so (on
    <Button.Icon {...{ title }} label='a "quoted" one' render={<em>x</em>} />
    <></>
  </li>
);
export function List<T extends object>({ items }: { items: T[] }) {
  const [open, setOpen] = useState<boolean>(false);
  const id = <T,>(x: T) => x;
  if (items.length < 1 && open) return <p>No items / nothing: {}</p>;
  return (
    <ul>
      {items.map((item, i) => <Row key={i} title={item.name} onPick={setOpen} />)}
      <Generic<string> a="b">text</Generic>
    </ul>
  );
}
"#;

#[test]
fn jsx_outline() {
    for lang in [Lang::Jsx, Lang::JS] {
        no_errors(lang, JSX);
        assert_eq!(
            outline(lang, JSX),
            [
                "Import Button",
                "TypeAlias Props",
                "Field Props.title: string",
                "Field Props.count: number",
                "Method Props.onPick",
                "Parameter id: string",
                "Function Row",
                "Parameter title",
                "Parameter count",
                "Function List",
                "TypeParam T",
                "Parameter items",
                "Constant open",
                "Constant setOpen",
                "Function id",
                "TypeParam T",
                "Parameter x: T",
                "Parameter item",
                "Parameter i",
            ]
        );
    }
    robust(Lang::Jsx, JSX);
    robust(Lang::JS, JSX);
}

#[test]
fn scopes() {
    for src in [
        // `var` belongs to the function, `let` to the block.
        "function f() { if (1) { var ¤x = 1 } return §x }",
        "let ¤x = 1; { let x = 2 } §x",
        "let x = 1; { let ¤x = 2; §x }",
        "for (let ¤i = 0; i < 9; i++) §i; let i;",
        "for (const ¤x of xs) if (x) { y(§x) } else z(x)",
        "let ¤x; for (const y of §x) { let x }",
        "§f(); function ¤f() {}",
        "function f(x) { return x } var ¤x; §x",
        "const ¤x = 1; const f = (x) => x; §x",
        "const f = ¤x => g(y => §x + y)",
        "const f = async (¤x, y = §x) => x",
        "try {} catch (¤e) { §e }",
        "var ¤e; try {} catch (e) { e } §e",
        "function f({ a: { b: ¤c } }, [d, ...e]) { §c }",
        "const { a = 1, b: ¤x = 2 } = o; `${`${§x}`}`",
        "const g = function ¤fact(n) { return §fact(n - 1) }",
        "function ¤fact() {} const g = function fact() {}; §fact",
        "class A { x = 1; m(¤x) { return §x } }",
        "const ¤x = 1; class A { x = §x }",
        "const ¤x = 1; const o = { x: 2, y: §x }",
        "const ¤x = 1; const o = { x() { return §x } }",
        "function f(¤a: string, b: typeof a): a is string { return §a }",
        "type ¤A = 1; function f<A>() {} let x: §A",
        "function f<¤A>(x: A): §A {}",
        "type F<T> = T extends Array<infer ¤U> ? §U : T",
        "type M = { [¤K in 'a']: G<§K> }",
        "enum E { ¤A = 1, B = §A }",
        "namespace N { const ¤x = 1; function f() { return §x } }",
        "const a = c ? (x) : y => ¤z => §z",
        "let ¤x = 1; const y = c ? (§x) : z => z",
        "switch (1) { case 1: let ¤y; default: §y }",
        "class ¤A {} class B extends §A<string> { }",
        "const ¤x = 1; x\n/re/.exec(§x)",
        "let ¤a, b; a = b\n(function () { §a })()",
        "const ¤n = 1; const s = `</b>` + (<any>§n)",
    ] {
        goto(&[("a.ts", src)]);
    }
    for src in [
        "const ¤x = 1; const a = <A b={§x}>it's</A>",
        "const ¤X = 1; const a = <div>'<§X /></div>",
        "const ¤X = 1; const a = <X>{'}'}</§X>",
        "const x = <T,>(¤a: T) => <p>{§a}</p>",
        "const ¤x = 1; const p = <p>a / b</p> / §x",
    ] {
        goto(&[("a.tsx", src)]);
        goto(&[("a.js", src)]);
    }
    // Not variables: labels, tags, keys.
    for src in [
        "let a; §a: for (;;) {}",
        "let a; x = { b: 1, §a: 2 }",
        "let div; <§div />",
        "let a; type T = [§a: string]",
        "let a; ({}).§a",
    ] {
        goto(&[("a.tsx", src)]);
    }
}

#[test]
fn members() {
    for src in [
        "class A { ¤x = 1; m() { return this.§x } }",
        "class A { constructor() { this.¤x = 1 } m() { return () => this.§x } }",
        "class A { #¤x; m() { this.§#x } }".replace("#¤x", "¤#x").as_str(),
        "class A { m() {} } class B extends A { ¤m() {} n() { this.§m() } }",
        "class A { ¤m() {} } class B extends A { m() { super.§m() } }",
        "class A { ¤m() {} } class B extends A {} const b = new B(); b.§m()",
        "class A { ¤m() {} } class B { m() {} } function f(a: A) { a.§m() }",
        "class A { ¤m() {} } class B { m() {} } function f(a?: A | null) { a?.§m() }",
        "class A { ¤m() {} } class B { m() {} } const f = async (a: Promise<A>) => (await a, a).x, g = (a: Readonly<A>) => a.§m()",
        "class A { ¤m() {} m2() { const self = this; f(function () { self.§m() }) } }",
        "class A { ¤m() {} } function make(): A {} class B { m() {} } const a = make(); a.§m()",
        "class A { ¤m() {} } class B { m() {} } const a = f() as A; a.§m()",
        "const o = { ¤a: 1, b: { a: 2 } }; o.§a",
        "const o = { a: 1, b: { ¤a: 2 } }; o.b.§a",
        "const o = { ¤a() {}, b() { this.§a() } }",
        "const o = Object.freeze({ ¤a: 1 }); const p = { a: 1 }; o.§a",
        "function f() { const o = { ¤a: 1 }; o.§a } function g() { const o = { a: 2 }; o.a }",
        "function F() { this.¤x = 1 } F.prototype.m = function () { return this.§x }",
        "function F() {} F.prototype.¤m = function () {}; class G { m() {} } const f = new F; f.§m()",
        "class A { static ¤make() {} make() {} } class B { static make() {} }; ({}).x",
        "enum E { ¤A, B } E.§A",
        "interface P { ¤x: number } interface Q extends P {} let q: Q; q.§x",
        "type P = { ¤x: number } & R; let q: P; q.§x",
        "type R = { ¤x: 1 }; type P = { y: number } & R; let q: P; q.§x",
        "class A { constructor(private ¤x: number) {} m() { this.§x } }",
        "namespace N { export const ¤x = 1 } N.§x",
        "declare const o: { ¤a: { b: 1 } }; o.§a",
        "function f(o: { a: { ¤b: 1 } }) { o.a.§b }",
        "exports.¤a = function () {}; exports.§a()",
        "class A { get ¤w() {} set ¤w(v) {} m() { this.§w } }",
    ] {
        if src.contains('§') {
            goto(&[("a.ts", src)]);
        }
    }
    // The receiver is something else.
    for src in [
        "class A { x = 1; m() { f(function () { return this }).§x } }",
        "const s: string = ''; class A { length = 1 } s.§length",
        "class A { m() {} } const a: A[] = []; a.§m",
        "import x from 'pkg'; class A { m() {} } x.§m",
    ] {
        let p = Project::new(&[("a.ts", src)]);
        let answer = p.ask("prepareRename", serde_json::json!({})).unwrap();
        assert!(answer.is_null() || src.contains("return this"), "{src}");
    }
}

/// Print the outline of a real file: `RX_FILE=path cargo test show`.
#[test]
#[ignore]
fn show() {
    let path = std::env::var("RX_FILE").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let lang = language_of(std::path::Path::new(&path)).unwrap_or(crate::scan::Lang::Json);
    let f = crate::code::analyze(lang, &text).unwrap();
    for (s, m) in &f.errors {
        println!(
            "ERROR {} {m}",
            text[..s.0 as usize].matches('\n').count() + 1
        );
    }
    for line in outline(lang, &text) {
        println!("{line}");
    }
}

/// Like `corpus`, for any language and with a time limit, naming the file.
#[test]
#[ignore]
fn trace() {
    let roots = std::env::var("RX_CORPUS").unwrap();
    let mut dirs: Vec<_> = roots.split(';').map(std::path::PathBuf::from).collect();
    let wanted = std::env::var("RX_EXT").unwrap();
    let mut n = 0;
    while let Some(dir) = dirs.pop() {
        for item in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = item.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !wanted.split(',').any(|w| w == ext) {
                continue;
            }
            let lang = language_of(&path).unwrap_or(crate::scan::Lang::Json);
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if text.len() > crate::code::index::MAX_CODE {
                continue;
            }
            n += 1;
            let (tx, rx) = std::sync::mpsc::channel();
            let start = std::time::Instant::now();
            let len = text.len();
            std::thread::spawn(move || {
                let f = crate::code::analyze(lang, &text).unwrap();
                let error = f
                    .errors
                    .first()
                    .map(|(s, m)| (text[..s.0 as usize].matches('\n').count() + 1, m.clone()));
                crate::code::testing::sound(lang, &text);
                let _ = tx.send(error);
            });
            match rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(Some((l, m))) => println!("BRACKETS {}:{l} {m}", path.display()),
                Ok(None) => {}
                Err(e) => println!("STUCK {e:?} {} {len}", path.display()),
            }
            if start.elapsed().as_millis() > 50 + len as u128 / 5000 {
                println!("SLOW {:?} {len} {}", start.elapsed(), path.display());
            }
        }
    }
    println!("{n} files");
}

/// For comparison with a real parser: tokens and where plain names lead.
#[test]
#[ignore]
fn dump() {
    use crate::code::model::{Role, Tk};
    let list = std::fs::read_to_string(std::env::var("RX_LIST").unwrap()).unwrap();
    let mut out = String::new();
    for path in list.lines() {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        if text.len() > 400_000 || super::minified(&text) {
            continue;
        }
        let lang = language_of(std::path::Path::new(path)).unwrap();
        let f = crate::code::analyze(lang, &text).unwrap();
        out.push_str(&format!("F {path}\n"));
        // Of the declarations of one name in one scope, the first.
        let first = |d: usize| {
            let s = &f.symbols[d];
            let same = f.named(&s.name).filter(|&o| f.symbols[o].scope == s.scope);
            same.map(|o| f.symbols[o].at.0).min().unwrap() as i64
        };
        for (i, t) in f.tokens.iter().enumerate() {
            let s = f.text(&text, i);
            let kind = match t.kind {
                Tk::Str => 'S',
                Tk::Ident => 'I',
                Tk::Number => 'N',
                _ => 'O',
            };
            let member = i > 0 && matches!(f.text(&text, i - 1), "." | "?.");
            let mut to = -1i64;
            if t.kind == Tk::Ident {
                if let Some(d) = f.declaration(i) {
                    to = first(d);
                } else if member
                    || matches!(f.roles.get(&(i as u32)), Some(Role::Member | Role::Ignore))
                    || f.aliased.contains_key(&(i as u32))
                {
                    to = -2;
                } else if let Some(d) = f.lookup(s, f.scope_of[i], t.start, |_| true) {
                    to = first(d);
                }
            }
            out.push_str(&format!("{kind} {} {} {to}\n", t.start, t.end));
        }
    }
    std::fs::write(std::env::var("RX_OUT").unwrap(), out).unwrap();
}

#[test]
fn modules() {
    let util = (
        "lib/util.ts",
        "export function ¤add() {}\nexport class Point { x = 1 }",
    );
    for user in [
        "import { add } from './lib/util'; §add()",
        "import { §add } from './lib/util.js'",
        "import { add as plus } from './lib/util'; §plus()",
        "import { §add as plus } from './lib/util'",
        "import * as u from './lib/util'; u.§add()",
        "const { add: p } = require('./lib/util'); §p()",
        "const u = require('./lib/util'); u.§add()",
        "const p = require('./lib/util').add; §p()",
        "const { add } = await import('./lib/util'); §add()",
        "import u = require('./lib/util'); u.§add()",
        "import { add } from '@/lib/util'; §add()",
        "import { add } from './lib'; §add()",
        "import { sum } from './lib'; §sum()",
        "import * as all from './lib'; all.§add()",
        "export { §add } from './lib/util'",
        "export { §add as plus } from './lib/util'",
    ] {
        goto(&[
            util,
            ("lib/util.test.ts", "function add() {}"),
            (
                "lib/index.ts",
                "export * from './util'; export { add as sum } from './util'",
            ),
            ("other.ts", "export function add() {}"),
            ("a.ts", user),
        ]);
    }
    // Default exports of every form.
    for (module, user) in [
        (
            "export default function ¤f() {}",
            "import x from './m'; §x()",
        ),
        (
            "function ¤f() {} export default f",
            "import x from './m'; §x()",
        ),
        (
            "function ¤f() {} export { f as default }",
            "import x from './m'; §x()",
        ),
        ("export ¤default () => 1", "import x from './m'; §x()"),
        ("export ¤default { a: 1 }", "import x from './m'; §x"),
        ("export default { ¤a: 1 }", "import x from './m'; x.§a"),
        (
            "class ¤A {} module.exports = A",
            "const B = require('./m'); new §B()",
        ),
        (
            "module.exports = class ¤A {}",
            "const B = require('./m'); new §B()",
        ),
        (
            "module.exports = class A { ¤go() {} }",
            "const B = require('./m'); new B().x; const b = new B(); b.§go()",
        ),
        (
            "function ¤f() {} module.exports = { f }",
            "const { §f } = require('./m')",
        ),
        (
            "function ¤f() {} module.exports = { g: f }",
            "const { g } = require('./m'); §g()",
        ),
        (
            "function ¤f() {} exports.g = f",
            "const m = require('./m'); m.§g()",
        ),
        (
            "module.exports = { ¤f() {}, g: 1 }",
            "const m = require('./m'); m.§f()",
        ),
        (
            "exports.¤f = function () {}",
            "const { f } = require('./m'); §f()",
        ),
        ("module.exports.¤f = 1", "import { f } from './m'; §f"),
        (
            "const o = { ¤a: 1 }; export { o as p }",
            "import { p } from './m'; p.§a",
        ),
        (
            "export type ¤T = 1",
            "import type { T } from './m'; let x: §T",
        ),
        ("export enum E { ¤A }", "import { E } from './m'; E.§A"),
        (
            "export namespace N { export const ¤a = 1 }",
            "import { N } from './m'; N.§a",
        ),
    ] {
        goto(&[("m.ts", module), ("a.ts", user)]);
    }
    // The nearest of several types with one name.
    goto(&[
        ("b.ts", "export class Item { id = 1 }"),
        ("c.ts", "export class Item { ¤id = 1 }"),
        (
            "a.ts",
            "import { Item } from './c'; const i = new Item(); i.§id",
        ),
    ]);
    goto(&[("¤util.js", ""), ("a.js", "import './§util'")]);
    goto(&[("util.js", ""), ("a.js", "const u = require('§util')")]);
    goto(&[("¤theme.css", ""), ("a.js", "import './§theme.css'")]);
    // An external module of the same name as a file.
    let p = Project::new(&[
        ("path.js", "exports.join = 1"),
        ("a.js", "const path = require('path'); path.§join()"),
    ]);
    let answer = p.ask("definition", serde_json::json!({})).unwrap();
    assert_eq!(answer, serde_json::json!([]));
}

#[test]
fn references() {
    refs(&[
        ("m.ts", "export function ¤f() {}\n¤f()"),
        ("i.ts", "export { ¤f } from './m'"),
        (
            "a.ts",
            "import { §¤f } from './i'; ¤f(); x = { ¤f }; { let f; f }",
        ),
        ("b.ts", "import * as m from './m'; m.¤f(); function f() {}"),
    ]);
    refs(&[(
        "a.ts",
        "class A { constructor(private §¤x: number) { ¤x; this.¤x } m() { this.¤x; let x; x } }",
    )]);
    refs(&[(
        "a.ts",
        "class A { get ¤w() {} set §¤w(v) {} m() { this.¤w } } class B { w = 1 }",
    )]);
    refs(&[(
        "a.jsx",
        "const §¤A = () => <p>A</p>; const b = <¤A A={¤A}>A</¤A>",
    )]);
    refs(&[("a.js", "const $x = 1, §¤x = 2; f(`${¤x} $x x ${$x}`, ¤x)")]);
    refs(&[("a.js", "module.exports = function §¤f() { return ¤f }; f()")]);
}

#[test]
fn renaming() {
    let rename = |src: &str, new: &str| {
        let p = Project::new(&[("a.tsx", src)]);
        p.rename(new).map(|f| f[0].clone())
    };
    for (src, new, want) in [
        (
            "const §a = 1; const o = { a, b: a }; f(`${a}${o.a}`)",
            "z",
            "const z = 1; const o = { a: z, b: z }; f(`${z}${o.a}`)",
        ),
        (
            "function f({ §a, b }) { return a + b }",
            "z",
            "function f({ a: z, b }) { return z + b }",
        ),
        (
            "const { a: §b = 1 } = o; g(b)",
            "z",
            "const { a: z = 1 } = o; g(z)",
        ),
        (
            "class A { #§p = 1; m() { this.#p } }",
            "z",
            "class A { #z = 1; m() { this.#z } }",
        ),
        (
            "class A { §m() { this.m() } }",
            "$z",
            "class A { $z() { this.$z() } }",
        ),
        (
            "const f = (§a?: string) => <A a={a} b={() => a} />",
            "z",
            "const f = (z?: string) => <A a={z} b={() => z} />",
        ),
        (
            "function §f() {} module.exports = { f, g: f }",
            "z",
            "function z() {} module.exports = { z, g: z }",
        ),
        (
            "type §T = 1; let x: Array<T>; class A<T> { y: T }",
            "Z",
            "type Z = 1; let x: Array<Z>; class A<T> { y: T }",
        ),
    ] {
        let src = src.replace("#§p", "§#p");
        assert_eq!(rename(&src, new).as_deref(), Ok(want), "{src}");
    }
    for (src, new) in [
        ("const §a = 1; let b; f(a, b)", "b"),
        ("const §a = 1", "class"),
        ("const §a = 1", "1a"),
        ("export §default { a: 1 }", "b"),
        ("import { §a } from 'pkg'", "b"),
        ("class A { §m() {} } x.m()", "n"),
        ("let a; ({}).§a", "b"),
    ] {
        assert!(rename(src, new).is_err(), "{src}");
    }
    // An import under another name is renamed by itself.
    let files = [
        ("m.ts", "export const a = 1; export default a"),
        (
            "a.ts",
            "import d, { a as §b } from './m'; f(b, { b }, d); { let b; b }",
        ),
    ];
    let p = Project::new(&files);
    assert_eq!(
        p.rename("c").unwrap(),
        [
            files[0].1,
            "import d, { a as c } from './m'; f(c, { b: c }, d); { let b; b }"
        ]
    );
    let p = Project::new(&[
        ("m.ts", "export const §a = 1; export default a"),
        (
            "a.ts",
            "import d, { a as b, a } from './m'; f(a, b, d, { a })",
        ),
    ]);
    assert_eq!(
        p.rename("z").unwrap(),
        [
            "export const z = 1; export default z",
            "import d, { z as b, z } from './m'; f(z, b, d, { a: z })"
        ]
    );
}

#[test]
fn completion_and_signature() {
    let labels = |src: &str| Project::new(&[("a.ts", src)]).labels();
    let l = labels("class A { x = 1; #p; go() { this.§ } }");
    assert_eq!(l, ["x", "#p", "go"]);
    let l = labels("const conf = { host: 1, port: 2 }; conf.§");
    assert_eq!(l, ["host", "port"]);
    let l = labels("function f(alpha) { const beta = 1; § } function g() { let gamma }");
    assert!(["alpha", "beta", "f", "g", "const"]
        .iter()
        .all(|n| l.contains(&n.to_string())));
    assert!(!l.contains(&"gamma".into()) && !l.contains(&"default ".into()));
    assert!(labels("const s = 'a§b'").is_empty());
    let p = Project::new(&[(
        "a.ts",
        "/** Adds. */\nexport const add = (a: number, b = 2): number => a + b;\nadd(1, §)",
    )]);
    let s = p.ask("signatureHelp", serde_json::json!({})).unwrap();
    assert_eq!(s["signatures"][0]["label"], "add(a: number, b = 2)");
    assert_eq!(s["activeParameter"], 1);
    let p = Project::new(&[(
        "a.ts",
        "/** Adds. */\nexport const add = (a: number): number => a;\n§add(1)",
    )]);
    let hover = p.ask("hover", serde_json::json!({})).unwrap();
    let text = hover["contents"]["value"].as_str().unwrap();
    assert!(text.contains("export const add = (a: number): number =>\n") && text.contains("Adds."));
}

/// Neither deep nesting nor length may exhaust the stack or take long.
#[test]
fn extremes() {
    for (open, close) in [
        ("(", ")"),
        ("[", "]"),
        ("{", "}"),
        ("{a:", "}"),
        ("a(", ")"),
        ("()=>{", "}"),
        ("x=>", ""),
        ("function f(){", "}"),
        ("class A{m(){", "}}"),
        ("class extends (", "){}"),
        ("`${", "}`"),
        ("<a>", "</a>"),
        ("<a b={", "}/>"),
        ("if(a)", ""),
        ("if(a){}else ", ""),
        ("a?", ":b"),
        ("a?b:", ""),
        ("a=", ""),
        ("this.a=", ""),
        ("new ", ""),
        ("!", ""),
        ("a.", ""),
        ("a<", ""),
        ("for(;;)", ""),
        ("l:", ""),
        ("try{", "}catch{}"),
        ("let {a:", "}=1"),
        ("let [", "]=1"),
        ("({a=", "}=1)"),
        ("@a(", ") class A{}"),
        ("type A=", ""),
        ("let a:(", ")"),
        ("let a:{b:", "}"),
        ("let a:A<", ">"),
        ("let a:()=>", ""),
        ("let a:b extends c?", ""),
        ("let a:[", "]"),
        ("namespace A{", "}"),
        ("import {", "} from 'a'"),
        ("export default ", ""),
        ("module.exports=", ""),
    ] {
        nest(Lang::Jsx, open, close);
    }
    for (open, close) in [
        ("a{", "}"),
        ("@media x{", "}"),
        ("a(", ")"),
        ("#{", "}"),
        ("a", ","),
    ] {
        nest(Lang::Css, open, close);
    }
    for (open, close) in [("{\"a\":", "}"), ("[", "]")] {
        nest(Lang::Json, open, close);
    }
    for (open, close) in [
        ("<b id=a>", "</b>"),
        ("<b>", "</i>"),
        ("<b a=", "'"),
        ("<a", ""),
    ] {
        nest(Lang::Html, open, close);
    }
}

#[track_caller]
fn nest(lang: Lang, open: &str, close: &str) {
    let what = format!("{lang:?} {open}");
    let (open, close) = (open.to_owned(), close.to_owned());
    let run = move || {
        let start = std::time::Instant::now();
        for (n, tail) in [(100_000, true), (5_000, false)] {
            let tail = if tail { close.repeat(n) } else { String::new() };
            crate::code::analyze(lang, &(open.repeat(n) + &tail)).unwrap();
        }
        start.elapsed()
    };
    // The main thread has no more than this on Windows.
    let thread = std::thread::Builder::new().stack_size(1 << 20);
    let took = thread.spawn(run).unwrap().join().unwrap();
    assert!(took.as_secs() < 8, "{what} took {took:?}");
}

const CSS: &str = r#"@charset "utf-8";
@import url(//fonts.example.com/css?family=A{B);
@import "base.css" screen;
:root, .dark { --main: #fff; --gap: calc(var(--main) * 2); }
.card { color: var(--main); animation: 1s ease-in slide infinite; }
.card:hover > .title, #main .title::before { content: "}{"; background: url(a;b.png) }
@media (max-width: 600px) {
  .card { padding: .5em -1px }
  a[href^='x'] .only { filter: progid:DX.Microsoft.gradient(startColorstr='#80'); }
}
@keyframes slide { from { left: 0 } 50.5% { left: 1px } to { left: var(--gap, 1px) } }
.sm\:flex, .w-1\/2 { *zoom: 1; color: red !important; }
#main { & .nested { color: #main; } &:hover { top: 0 } }
@font-face { font-family: X; src: url( 'a.woff' ) format("woff"), url(b.woff) }
/* .gone { */
"#;

#[test]
fn css() {
    no_errors(Lang::Css, CSS);
    robust(Lang::Css, CSS);
    assert_eq!(
        outline(Lang::Css, CSS),
        [
            "Key rule.:root, .dark",
            "Style .dark",
            "Style --main",
            "Style --gap",
            "Style .card",
            "Key rule..card:hover > .title, #main .title::before",
            "Style .title",
            "Key rule.@media (max-width: 600px)",
            "Style .card",
            "Key rule.a[href^='x'] .only",
            "Style .only",
            "Style slide",
            "Style .sm\\:flex",
            "Key rule..sm\\:flex, .w-1\\/2",
            "Style .w-1\\/2",
            "Style #main",
            "Key rule.& .nested",
            "Style .nested",
            "Key rule.&:hover",
            "Key rule.@font-face",
        ]
    );
    refs(&[
        (
            "a.css",
            ".§¤x { } .¤x:hover, a.¤x, #x { x: x }"
                .replace(".§¤", "§¤.")
                .replace(".¤", "¤.")
                .as_str(),
        ),
        ("b.css", ".y ¤.x { } .xx {}"),
    ]);
    refs(&[(
        "a.css",
        ":root { ¤--a: 1; --ab: 2 } .d { ¤--a: 2 } p { x: var(§¤--a); y: calc(1px - var( ¤--a, 1)) }",
    )]);
    goto(&[
        ("a.css", "p { animation: fade 1s linear, §spin 2s }"),
        ("b.css", "@keyframes ¤spin { } .spin { } #spin { }"),
    ]);
    goto(&[("a.css", "p { color: §red } .red { }")]);
    goto(&[("¤b.css", ""), ("a.css", "@import '§b.css';")]);
    goto(&[("¤b.css", ""), ("a.css", "@import url(§b.css);")]);
    let p = Project::new(&[
        ("a.css", "§.card { --card: 1 } .card.on { } #card { }"),
        ("b.css", "@media x { .card { } }"),
    ]);
    assert!(p.rename("box").is_err() && p.rename(".box").is_err());
    let p = Project::new(&[("a.css", "§.card { --card: 1 } .card.on { } #card { }")]);
    let want = [".box { --card: 1 } .box.on { } #card { }"];
    assert_eq!(p.rename("box").unwrap(), want);
    assert_eq!(p.rename(".box").unwrap(), want);
    assert!(p.rename("#box").is_err() && p.rename("on").is_err());
    let p = Project::new(&[("a.css", "a { §--x: 1; y: var(--x) }")]);
    assert_eq!(p.rename("--z").unwrap(), ["a { --z: 1; y: var(--z) }"]);
    assert!(p.rename("z").is_err());
    let labels = |src: &str| Project::new(&[("a.css", src), ("b.css", ".cone{} a .c{}")]).labels();
    let l = labels(":root { --main: 1 } .a, .b { color: var(--m§) }");
    assert_eq!(l, ["--main"]);
    assert_eq!(labels(".cold { } .co§"), [".cold", ".cone"]);
    assert!(labels("a { colo§ }").contains(&"color".into()));
}

#[test]
fn css_empty_ordinary_properties() {
    let src = ".a { color:; WIDTH:/**/; opacity: }";
    let file = crate::code::analyze(Lang::Css, src).unwrap();
    assert_eq!(file.errors.len(), 3);
    for (span, message) in file.errors {
        assert_eq!(&src[span.0 as usize..span.1 as usize], ":");
        assert_eq!(message, "Expected a CSS property value.");
    }
    for src in [
        ".a { --empty: ; color:red; }",
        ".a { font-size: var(--x); width:calc(0px + 1px) }",
        ".a { content: ''; color:#{red} }",
        ".a { margin: { top:1px; } }",
        ".a { unknown:; }",
    ] {
        no_errors(Lang::Css, src);
    }
}

#[test]
fn scss() {
    let src = "// it's }\n$gap: 4px;\n@mixin box($a, $b: $gap) { width: $a; &__x { height: $b } }\n\
               .c { @include box(1px); #{$gap}-x: 1; .d & { margin: { top: 1px; } } &.e { @extend .c; } }\n\
               $map: (a: 1, b: (c: 2)); @function f($q) { @return $q * 2; }\n";
    no_errors(Lang::Css, src);
    robust(Lang::Css, src);
    goto(&[("a.css", "¤$x: 1; a { b: §$x }".replace("¤$", "$¤").as_str())]);
    goto(&[("a.css", "@mixin ¤box { } .c { @include §box; }")]);
}

const HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
  <title>It's (a <b> title</title>
  <link rel="stylesheet" href="css/app.css?v=1">
  <script src="js/app.js"></script>
  <style>
    .card { color: red }
    @keyframes start { from { } }
    #main { animation: start 1s; }
  </style>
</head>
<body class="card" onload="start({ a: 1 })">
  <!-- <div id="no"> { -->
  <p>Don't ( worry { about ] this
  <div id="main" data-x='{"a": [1'>
    <img src=a.png id=logo>
    <ul><li>one<li id="two">two</ul>
    <button onclick='stop("x", &quot;)' disabled>x</button>
  </div>
  <script type="application/json">{"a": [}</script>
  <script>
    // </b> isn't the end
    function start(o) { const el = `<p id="${o.a}">`; return el < 1 }
    var count = 0;
  </script>
  <script type="module">count++; start(count / 2 / 1)</script>
</body>
</html>
"##;

#[test]
fn html() {
    no_errors(Lang::Html, HTML);
    robust(Lang::Html, HTML);
    assert_eq!(
        outline(Lang::Html, HTML),
        [
            "Style .card",
            "Style start",
            "Style #main",
            "Key main",
            "Key logo",
            "Key two",
            "Function start",
            "Parameter o",
            "Constant el: string",
            "Variable count",
        ]
    );
    for src in [
        "<script>function ¤go() {}</script><a onclick='§go()'>x</a>",
        "<script>var ¤go = 1</script><script>§go</script>",
        "<style>@keyframes ¤go {} a { animation: §go }</style><script>var go = 1</script>",
        "<style>@keyframes go {}</style><script>var ¤go; §go</script>",
        "<b id=x></b><script>const ¤x = 1; §x</script>",
        "<script>class A { ¤m() {} } const a = new A; a.§m()</script>",
        "<a §go=1>x</a><script>var go</script>",
    ] {
        goto(&[("a.html", src)]);
    }
    let app = ("js/app.js", "function ¤boot() {} const api = { boot: 1 }");
    let page = "<script src='js/app.js?v=2'></script><script>§boot()</script>";
    goto(&[app, ("js/other.js", "function boot() {}"), ("a.html", page)]);
    refs(&[
        ("js/app.js", "function §¤boot() {} ¤boot()"),
        (
            "a.html",
            "<script src=js/app.js></script><i onclick='¤boot()'>boot</i>",
        ),
        ("b.html", "<script>boot()</script>"),
    ]);
    goto(&[
        ("¤js/app.js", ""),
        ("a.html", "<script src='§js/app.js'></script>"),
    ]);
    goto(&[
        ("¤x.css", ""),
        ("a.html", "<link rel=stylesheet href=§x.css>"),
    ]);
    goto(&[("¤b.html", ""), ("a.html", "<a href='§b.html#top'>b</a>")]);
    let labels = |src: &str| Project::new(&[("a.html", src)]).labels();
    assert!(labels("<p>an§</p><script>var ant</script>").is_empty());
    assert!(labels("<bu§").contains(&"button".into()));
    assert_eq!(labels("<script>const o = { ab: 1 }; o.a§</script>"), ["ab"]);
    // A base href can redirect fragment-only URLs to another document.
    goto(&[(
        "a.html",
        "<base href='other.html'><h1 id='top'>Title</h1><a href='#§top'>Jump</a>",
    )]);
    goto(&[("a.html", "<h1 id='¤top'>Title</h1><a href='#§top'>Jump</a>")]);
    goto(&[(
        "a.html",
        "<h1 id='top'>Title</h1><h2 id='top'>Duplicate</h2><a href='#§top'>Jump</a>",
    )]);
    // Templates put anything into scripts.
    let f = crate::code::analyze(
        Lang::Html,
        "<script>{% if x %} if (a) { {% endif %}</script>",
    );
    assert!(f.unwrap().errors.is_empty());
    let f = crate::code::analyze(Lang::Html, "<script>f(</script><p>)</p>").unwrap();
    assert_eq!(f.errors.len(), 1);
}

#[test]
fn ordinary_js_first_throw_requires_an_expression_without_line_terminator() {
    for src in [
        "function f(){throw;}",
        "function f(){throw}",
        "function f(){throw\n1;}",
        "function f(){throw\r\nnew Error();}",
        "function f(){throw\u{2028}1;}",
        "function f(){throw/*\n*/ 1;}",
    ] {
        let f = crate::code::analyze(Lang::JS, src).unwrap();
        assert_eq!(f.errors.len(), 1, "{src:?}: {:?}", f.errors);
        let ((a, b), msg) = &f.errors[0];
        assert_eq!(&src[*a as usize..*b as usize], "throw");
        assert_eq!(
            msg,
            "A throw statement requires an expression on the same line."
        );
    }
    for src in [
        "function f(){throw 1;}",
        "function f(){throw /*comment*/ new Error();}",
        "function f(){throw (\nnew Error());}",
        "function f(){return\n1;}",
        "function f(){const obj={throw: 1};}",
        "const obj={throw(){return 1;}};",
        "class C{throw(){return 1;}}",
    ] {
        no_errors(Lang::JS, src);
    }
}

#[test]
fn html_literal_idref_navigation() {
    for src in [
        "<label for='§email'>Mail</label><input id='¤email'>",
        "<input id=email><p id='¤help'></p><input aria-describedby='email  §help'>",
        "<h1 id='¤heading'></h1><div aria-labelledby='§heading  other'></div>",
        "<output for='other §total'></output><input id='¤total'>",
        "<table><tr><th id='¤h'>Header</th><td headers='§h'>Data</td></tr></table>",
        "<div aria-controls='§panel'></div><div id='¤panel'></div>",
        "<div aria-activedescendant='§項目'></div><div id='¤項目'></div>",
        "<form id='¤signup'></form><button form='§signup'>Register</button>",
        "<input list='§fruit'><datalist id='¤fruit'></datalist>",
        "<button popovertarget='§menu'>Open</button><div popover id='¤menu'></div>",
        "<input type=button popovertarget='§menu'><div popover id='¤menu'></div>",
        "<button commandfor='§confirm' command='show-modal'>Open</button><dialog id='¤confirm'></dialog>",
        "<div commandfor='§confirm'></div><dialog id=confirm></dialog>",
        "<button commandfor='§confirm'></button><dialog id=confirm></dialog><dialog id=confirm></dialog>",
        "<button commandfor='§confirm'></button><template><dialog id=confirm></dialog></template>",
        "<input aria-errormessage='§err'><p id='¤err'>Invalid</p>",
        "<div aria-details='§information'></div><p id='¤information'></p>",
        "<div form='§a'></div><form id=a></form>",
        "<div list='§a'></div><datalist id=a></datalist>",
        "<input type=text popovertarget='§a'><div popover id=a></div>",
        "<input list='§a b'><datalist id=a></datalist>",
        "<input form=' §a '><form id=a></form>",
        "<button popovertarget='§a'><div id=a></div><div id=a></div>",
        "<div aria-describedby='§left'></div><div id='left'></div><p id='left'></p>",
        "<label for='§a b'></label><input id=a><input id=b>",
        "<label for=' §a '></label><input id=a>",
        "<div aria-describedby='§a&amp;b'></div><p id=a></p>",
        "<template><div aria-labelledby='§a'></div></template><h1 id=a></h1>",
        "<div aria-describedby='§a'></div><p id='&#x61;'></p><p id=a></p>",
        "<div aria-describedby='§a'></div><template><p id=a></p></template>",
        "<div aria-describedby='§a'></div><p id=a></p>{{unknown}}",
        "<div for='§a'></div><input id=a>",
    ] {
        goto(&[("a.html", src)]);
    }
}

#[test]
fn json() {
    let src = r#"// comment
{
  "name": "a:{b", "列": { "x": [ { "y": 1.5e-3 }, -2, null, ], },
  /* { */ "empty": {}, "": 1, unquoted: 'single', "é\"": true,
}
"#;
    no_errors(Lang::Json, src);
    robust(Lang::Json, src);
    assert_eq!(
        outline(Lang::Json, src),
        [
            "Key name",
            "Key 列",
            "Key x",
            "Key y",
            "Key empty",
            "Key unquoted",
            "Key é\\\""
        ]
    );
    let f = crate::code::analyze(Lang::Json, "{\"a\": [1, 2}").unwrap();
    assert_eq!(f.errors.len(), 1);
    let big = format!("[{}]", "{\"key\": 1},".repeat(90_000));
    let start = std::time::Instant::now();
    assert!(
        crate::code::analyze(Lang::Json, &big)
            .unwrap()
            .symbols
            .len()
            < 6000
    );
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn merged_declarations() {
    refs(&[(
        "a.ts",
        "export const §¤A = z.object(); export type ¤A = z.infer<typeof ¤A>; let x: ¤A = ¤A",
    )]);
    refs(&[(
        "a.ts",
        "() => { type ¤A = 1; const §¤A = 2; let x: ¤A = ¤A; { type A = 3; let y: A } }",
    )]);
    refs(&[(
        "a.ts",
        "function f(a: 1); function ¤f(a: 2); function ¤f(a) { §¤f(a) }"
            .replacen("function f", "function ¤f", 1)
            .as_str(),
    )]);
    refs(&[
        ("a.ts", "export const ¤A = 1; export type ¤A = typeof ¤A"),
        ("b.ts", "import { ¤A } from './a'; let x: §¤A = ¤A"),
    ]);
    refs(&[(
        "a.js",
        "function f(¤a) { var ¤a = ¤a || 1; for (var ¤a in b) §¤a }",
    )]);
    goto(&[(
        "a.ts",
        "const f = (x): ((...args: any[]) => any) => { let ¤y; return §y }",
    )]);
    goto(&[("a.ts", "const f = (x): (A | B) => { let ¤y; return §y }")]);
    goto(&[("a.ts", "type F = ({ a }: A, ¤b?: B) => typeof §b")]);
}

#[test]
fn html_static_anchor_safety() {
    let missing = [
        "<base href='/elsewhere/'><a href='page.html#§top'>go</a>",
        "<a href='/page.html#§top'>go</a>",
        "<a href='page.html.#§top'>go</a>",
        "<a href='sub%2fpage.html#§top'>go</a>",
        "<a href='page.html #§top'>go</a>",
        "<a href='page.html#top' href='page.html#§top'>go</a>",
        "<template><h1 id='top'>hidden</h1></template><a href='#§top'>go</a>",
        "<template><template><h1 id='top'>hidden</h1></template></template><a href='#§top'>go</a>",
        r#"<script>let x = "</scriptx><h1 id='top'>";</script><a href='#§top'>go</a>"#,
        "<plaintext><h1 id='top'>hidden</h1></plaintext><a href='#§top'>go</a>",
    ];
    for src in missing {
        goto(&[
            ("a.html", src),
            ("page.html", "<h1 id='top'>Top</h1>"),
            ("sub/page.html", "<p id='top'>Top</p>"),
        ]);
    }
    for tag in [
        "xmp", "iframe", "noembed", "noframes", "textarea", "noscript",
    ] {
        let src = format!("<{tag}><h1 id='top'>Hidden</h1></{tag}><a href='#§top'>go</a>");
        goto(&[("a.html", &src)]);
        let src = format!(
            "<{tag}>literal</{tag}x><h1 id='top'>Hidden</h1></{tag}><a href='#§top'>go</a>"
        );
        goto(&[("a.html", &src)]);
        let src = format!(
            "<{tag}><h1 id='top'>Hidden</h1></{tag}><h1 id='¤top'>Real</h1><a href='#§top'>go</a>"
        );
        goto(&[("a.html", &src)]);
    }
    goto(&[(
        "a.html",
        "<template id='¤top'><p>Inert</p></template><a href='#§top'>go</a>",
    )]);
    goto(&[(
        "a.html",
        "<div id='top'>A</div><div id='¤top '>B</div><a href='#§top '>go</a>",
    )]);
    goto(&[(
        "a.html",
        "<h1 id='¤top'>A</h1><a href='#§top' href='#other'>go</a>",
    )]);
    goto(&[("a.html", "<h1 id='top'>A</h1><a href href='#§top'>go</a>")]);
    goto(&[("a.html", "<div id id='top'>A</div><a href='#§top'>go</a>")]);
    goto(&[
        (
            "docs/a.html",
            "<a href='../%E6%97%A5%E6%9C%AC.html#§%E8%8B%97'>go</a>",
        ),
        ("日本.html", "<h1 id='¤苗'>Top</h1>"),
    ]);
    let sample = r#"<template><script>let x = "</scriptx><input id='bad'>";</script><template><div id='top'>Inert</div></template></template><h1 id='top'>Real</h1><a href='#top' href='#bad'>go</a>"#;
    robust(Lang::Html, sample);
}

#[test]
fn css_selector_rename_proof() {
    for files in [
        vec![
            ("a.css", "§.card {}"),
            ("a.html", "<div class='card'></div>"),
        ],
        vec![
            ("a.css", "§.card {}"),
            ("b.js", "document.querySelector('.card')"),
        ],
        vec![("a.css", "§.card {}"), ("b.css", ".unrelated {}")],
        vec![("a.css", "§.card {} [class~='card'] {}")],
        vec![("a.css", r"§.card {} .c\61rd {}")],
        vec![("a.css", "§#card {} @import 'x.css';")],
    ] {
        assert!(Project::new(&files).rename("fresh").is_err(), "{files:?}");
    }
    let p = Project::new(&[("a.css", "§.card {} .card:hover {} .card-other {}")]);
    assert_eq!(
        p.rename("fresh").unwrap(),
        [".fresh {} .fresh:hover {} .card-other {}"]
    );
}

#[test]
fn html_stack_ids_bounded() {
    let text = "<main id='parent'><div id='child'></main><p></p>";
    let f = crate::code::analyze(Lang::Html, text).unwrap();
    let parent = f
        .symbols
        .iter()
        .find(|s| s.name.as_ref() == "parent")
        .unwrap();
    let child = f
        .symbols
        .iter()
        .find(|s| s.name.as_ref() == "child")
        .unwrap();
    assert_eq!(
        &text[parent.full.0 as usize..parent.full.1 as usize],
        "<main id='parent'><div id='child'></main>"
    );
    assert_eq!(
        &text[child.full.0 as usize..child.full.1 as usize],
        "<div id='child'>"
    );
    for n in [2_000, 20_000] {
        let text = format!("{}{}", "<div id='x'></div>".repeat(n), "<p></p>".repeat(n));
        let start = std::time::Instant::now();
        let f = crate::code::analyze(Lang::Html, &text).unwrap();
        assert_eq!(f.symbols.len(), n);
        eprintln!(
            "HTML stress n={n} bytes={} elapsed={:?}",
            text.len(),
            start.elapsed()
        );
        assert!(start.elapsed().as_secs() < 10);
    }
}

#[test]
fn html_malformed_raw_boundaries() {
    for src in [
        r##"<script>const x=1;</script x="><h1 id='fake'>"> <a href="#§fake">go</a>"##,
        "<div title=\"unterminated>\n<h1 id='fake'>text</h1><a href='#§fake'>go</a>",
        r##"<script><!--<script> </script><h1 id='fake'> </script><a href="#§fake">go</a>"##,
    ] {
        goto(&[("a.html", src)]);
        robust(Lang::Html, src);
    }
}

#[test]
fn html_unknown_runtime_bindings_are_not_global() {
    for page in [
        "<h1 id='t&#111;p'>first</h1><p id='top'>second</p><a href='#§top'>go</a>",
        "<h1 id='t\0p'>first</h1><p id='t�p'>second</p><a href='#§t�p'>go</a>",
        "<h1 id='foo:~:text=bar'>literal</h1><a href='#§foo:~:text=bar'>go</a>",
        "{{ '<h1 id=top>escaped</h1>' }}<a href='#§top'>go</a>",
        "<script type='application/notjavascript'>function bogus(){}</script><script>§bogus()</script>",
        "<script language='vbscript'>function bogus(){}</script><script>§bogus()</script>",
        "<script type='module'>function bogus(){}</script><script>§bogus()</script>",
        "<script src>function bogus(){}</script><script>§bogus()</script>",
        "<script src='app.js'>function bogus(){}</script><script>§bogus()</script>",
        "<script>{% raw %} function bogus(){} {% endraw %}</script><script>§bogus()</script>",
    ] {
        goto(&[("a.html", page)]);
    }
    goto(&[
        ("a.html", "<a href='b.html#§top'>go</a>"),
        ("b.html", "<p id='t&#111;p'>first</p><p id='top'>second</p>"),
    ]);
    for page in [
        "<script src='app'></script><script>§boot()</script>",
        "<script type='application/json' src='app.js'></script><script>§boot()</script>",
        "<script type='module' src='app.js'></script><script>§boot()</script>",
    ] {
        goto(&[("a.html", page), ("app.js", "function boot(){}")]);
    }
    goto(&[
        (
            "a.html",
            "<script src='app.js'></script><script>§boot()</script>",
        ),
        ("app.js", "function ¤boot(){}"),
        ("app.ts", "function boot(){}"),
        ("app.js.ts", "function boot(){}"),
    ]);
    goto(&[(
        "a.html",
        "<script type='application/javascript'>function ¤yes(){}</script><script>§yes()</script>",
    )]);
}

#[test]
fn css_runtime_names_require_proven_rename() {
    for files in [
        vec![("a.module.css", "§.card{} :global(.card){}")],
        vec![("a.css", "§.card{} .other{composes: card;}")],
        vec![
            ("a.css", ":root{§--tone:red}"),
            ("a.html", "<div style='--tone:blue'>"),
        ],
        vec![
            ("a.css", ":root{§--tone:red}"),
            ("a.js", "document.body.style.setProperty('--tone','blue')"),
        ],
        vec![("a.css", "@keyframes §spin{} .a{animation-name:'spin'}")],
        vec![
            ("a.css", "@keyframes §spin{}"),
            ("other.css", "@keyframes spin{}"),
        ],
    ] {
        let name = if files[0].1.contains("§--") {
            "--fresh"
        } else {
            "fresh"
        };
        assert!(Project::new(&files).rename(name).is_err(), "{files:?}");
    }
    assert_eq!(
        Project::new(&[("a.css", ":root{§--tone:red} .a{color:var(--tone)}")])
            .rename("--fresh")
            .unwrap(),
        [":root{--fresh:red} .a{color:var(--fresh)}"]
    );
    assert_eq!(
        Project::new(&[("a.css", "@keyframes §spin{} .a{animation-name:spin}")])
            .rename("fresh")
            .unwrap(),
        ["@keyframes fresh{} .a{animation-name:fresh}"]
    );
}

#[test]
fn dynamic_script_rename_refuses_unproven_identity() {
    for files in [
        vec![("a.py", "§value=1\nprint(globals()['value'])")],
        vec![
            ("a.py", "def §run(): pass"),
            ("b.py", "from a import *\nexec('run()')"),
        ],
        vec![("a.js", "let §value=1; eval('value')")],
        vec![
            ("a.js", "export function §run(){}"),
            ("b.js", "import('./a.js').then(m=>m['run']())"),
        ],
        vec![(
            "a.ts",
            "type §Foo={x:number}; const Foo=2; let a:Foo; console.log(Foo)",
        )],
        vec![(
            "a.ts",
            "interface A { §value:number } const a={value:1}; let v:A=a; console.log(v.value)",
        )],
        vec![(
            "a.ts",
            "class A { §value=1 } const a=new A(); console.log(a['value'])",
        )],
        vec![("a.php", "<?php $§value=1; $name='value'; echo $$name;")],
        vec![(
            "a.php",
            "<?php function f(){ $§value=1; extract(['value'=>2]); echo $value; }",
        )],
        vec![("a.php", "<?php function §run(){} call_user_func('run');")],
        vec![(
            "a.php",
            "<?php $§value=1; $data=compact('value'); echo $data['value'];",
        )],
        vec![("a.lua", "§value=1; print(_G['value'])")],
        vec![("a.lua", "local t={}; function t.§run() end; t['run']()")],
        vec![(
            "a.lua",
            "local §value=1; local n,v=debug.getlocal(1,1); if n=='value' then print(v) end",
        )],
    ] {
        assert!(Project::new(&files).rename("fresh").is_err(), "{files:?}");
    }
    assert_eq!(
        Project::new(&[("a.ts", "class A { §value=1; f(){return this.value} }")])
            .rename("fresh")
            .unwrap(),
        ["class A { fresh=1; f(){return this.fresh} }"]
    );
    assert_eq!(
        Project::new(&[(
            "a.js",
            "let §value=1; const o={value}; console.log(o.value)"
        )])
        .rename("fresh")
        .unwrap(),
        ["let fresh=1; const o={value: fresh}; console.log(o.value)"]
    );
}
