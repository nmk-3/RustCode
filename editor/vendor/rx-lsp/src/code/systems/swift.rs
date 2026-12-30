use crate::{code::model::File, scan::Lang};

pub const KEYWORDS: &[&str] = &[
    "associatedtype",
    "class",
    "deinit",
    "enum",
    "extension",
    "fileprivate",
    "func",
    "import",
    "init",
    "inout",
    "internal",
    "let",
    "open",
    "operator",
    "private",
    "protocol",
    "public",
    "rethrows",
    "static",
    "struct",
    "subscript",
    "typealias",
    "var",
    "break",
    "case",
    "catch",
    "continue",
    "default",
    "defer",
    "do",
    "else",
    "fallthrough",
    "for",
    "guard",
    "if",
    "in",
    "repeat",
    "return",
    "switch",
    "throw",
    "where",
    "while",
    "as",
    "Any",
    "false",
    "is",
    "nil",
    "self",
    "Self",
    "super",
    "throws",
    "true",
    "try",
    "_",
];
pub const BUILTINS: &[&str] = &[
    "Int",
    "Int8",
    "Int16",
    "Int32",
    "Int64",
    "UInt",
    "Double",
    "Float",
    "Bool",
    "String",
    "Character",
    "Array",
    "Dictionary",
    "Set",
    "Optional",
    "Result",
    "Error",
    "Void",
    "Never",
    "print",
    "debugPrint",
    "assert",
    "fatalError",
    "min",
    "max",
    "zip",
    "stride",
    "Task",
    "MainActor",
    "Codable",
    "Hashable",
    "Equatable",
    "Sequence",
];
pub fn parse(src: &str) -> File {
    super::modern::parse(src, Lang::Swift, KEYWORDS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, sound, Project};
    use serde_json::json;
    const SAMPLE: &str = r####"
import Foundation
protocol Shape { func area(scale: Double) -> Double }
struct Circle: Shape {
    let radius: Double
    init(radius: Double) { self.radius = radius }
    func area(scale: Double) -> Double { let result = radius * scale; return result }
}
extension Circle { func describe() -> String { return "radius \(radius)" } }
enum Status { case pending, done }
typealias Number = Double
func echo(_ value: String) -> String { return value }
func main() {
    let thing: Circle = Circle(radius: 2)
    let (a, b) = (1, 2)
    let text = #"raw \#(thing.radius) { }"#
    let rx = #/[(){}]+/#
    let values = [a, b].map { x in x * 2 }
    for item in values { print(item) }
    if let item = maybe { print(item) }
    print(thing.area(scale: 1))
}
"####;
    #[test]
    fn declarations_and_lexing() {
        no_errors(Lang::Swift, SAMPLE);
        robust(Lang::Swift, SAMPLE);
        let decl = outline(Lang::Swift, SAMPLE);
        eprintln!("{}", decl.join("\n"));
        for want in [
            "Interface Shape",
            "Method Shape.area: Double",
            "Struct Circle",
            "Field Circle.radius: Double",
            "Constructor Circle.init: Circle",
            "Parameter radius: Double",
            "Method Circle.describe: String",
            "Enum Status",
            "EnumMember Status.pending: Status",
            "EnumMember Status.done: Status",
            "TypeAlias Number: Double",
            "Function echo: String",
            "Parameter value: String",
            "Constant thing: Circle",
            "Constant a",
            "Constant b",
            "Parameter x",
            "Variable item",
        ] {
            assert!(decl.iter().any(|s| s == want), "missing {want}: {decl:?}");
        }
    }
    #[test]
    fn resolution_and_features() {
        goto(&[("A.swift","struct Circle { let ¤radius: Double }\nfunc main() { let x: Circle = Circle(radius: 1); print(x.§radius) }")]);
        goto(&[
            ("A.swift", "struct Circle { let ¤radius: Double }"),
            ("B.swift", "func f(c: Circle) { print(c.§radius) }"),
        ]);
        goto(&[(
            "A.swift",
            "func f(_ x: Int) { let x = x+1; { let ¤x = 5; print(§x) } } ",
        )]);
        goto(&[("A.swift","func f(_ x: Int) { let ¤x = x+1; print(x); if let item = maybe { print(item); }; print(§x) }")]);
        refs(&[(
            "A.swift",
            r#"func f(_ ¤value: String) { print(¤value); print("\(§¤value)") }"#,
        )]);
        let p = Project::new(&[(
            "A.swift",
            r#"func f(_ §value: String) { print(value); print("\(value)") }"#,
        )]);
        assert_eq!(
            p.rename("name").unwrap(),
            [r#"func f(_ name: String) { print(name); print("\(name)") }"#]
        );
        let p = Project::new(&[(
            "A.swift",
            "struct Circle { let radius: Double }\nfunc f(c: Circle) { c.§ }",
        )]);
        assert!(p.labels().contains(&"radius".into()));
        let p = Project::new(&[(
            "A.swift",
            "func echo(_ value: String) -> String { return value }\nfunc f() { §echo(\"x\") }",
        )]);
        assert!(!p.ask("hover", json!({})).unwrap().is_null());
    }
    #[test]
    fn deep_nesting() {
        for (a, b) in [("{", "}"), ("(", ")"), ("/*", "*/")] {
            let s = format!("{}{}", a.repeat(100_000), b.repeat(100_000));
            let now = std::time::Instant::now();
            sound(Lang::Swift, &s);
            eprintln!("Swift {a}: {:?}", now.elapsed());
        }
    }

    #[test]
    fn failable_initializers_and_captured_closure_parameters() {
        let decl = outline(
            Lang::Swift,
            "struct Box { let value: Int\n init?(value: Int) { self.value = value }\n init!(_ value: Int) { self.value = value } }",
        );
        assert_eq!(
            decl.iter()
                .filter(|d| *d == "Constructor Box.init: Box")
                .count(),
            2
        );
        goto(&[(
            "A.swift",
            "struct Box { let value: Int\n init?(¤value: Int) { self.value = §value } }",
        )]);
        goto(&[(
            "A.swift",
            "func f() { let captured = 1; let fnc = { [captured] ¤item in §item + captured } }",
        )]);
        goto(&[("A.swift", "func f() { let captured = 1; let fnc = { [captured] (¤item: Int) in §item + captured } }")]);
        let p = Project::new(&[(
            "A.swift",
            "func f() { let captured = 1; let fnc = { [captured] §item in item + captured } }",
        )]);
        assert_eq!(
            p.rename("num").unwrap(),
            ["func f() { let captured = 1; let fnc = { [captured] num in num + captured } }"]
        );
    }

    #[test]
    fn nominal_generics_keep_their_own_members() {
        goto(&[(
            "A.swift",
            "struct Box<T> { let ¤value: T }\nfunc f(_ b: Box<Int>) { print(b.§value) }",
        )]);
        goto(&[(
            "A.swift",
            "struct Cell<T> { let ¤value: T }\nfunc f(_ b: inout Cell<Int>) { print(b.§value) }",
        )]);
        goto(&[(
            "A.swift",
            "struct Box<T> { let ¤value: T }\nfunc f(_ b: Box<Int>?) { print(b?.§value) }",
        )]);
    }
}

#[cfg(test)]
mod safety_tests {
    use crate::code::testing::{goto, no_errors, robust, Project};
    use crate::scan::Lang;
    use serde_json::json;
    #[test]
    fn label_rename_and_regex() {
        let p = Project::new(&[
            ("A.swift", "func echo(§value: String) -> String { value }"),
            ("B.swift", "func f() { echo(value: \"hello\") }"),
        ]);
        assert!(p.rename("message").is_err());
        let p = Project::new(&[
            ("A.swift", "func echo(_ §value: String) -> String { value }"),
            ("B.swift", "func f() { echo(\"hello\") }"),
        ]);
        assert_eq!(
            p.rename("message").unwrap(),
            [
                "func echo(_ message: String) -> String { message }",
                "func f() { echo(\"hello\") }"
            ]
        );
        goto(&[("A.swift", "func f() { let `¤hello` = 1; print(`§hello`) }")]);
        no_errors(Lang::Swift, r#"let r = /\([a-z]+\)/; let p = #/[{}]/#"#);
    }
    #[test]
    fn signature_folds_diagnostics() {
        let p=Project::new(&[("A.swift","func echo(_ value: String) -> String {\n  return value\n}\nfunc f() { echo(§\"world\") }")]);
        let sig = p.ask("signatureHelp", json!({})).unwrap();
        assert!(sig["signatures"][0]["label"]
            .as_str()
            .unwrap()
            .contains("value: String"));
        assert!(!p
            .ask("documentSymbol", json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
        assert!(!p
            .ask("foldingRange", json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
        assert!(!super::parse("func f() { if true {").errors.is_empty());
        let text = r####"func f() { let msg = #"hello \#(1 + (2))"#; let ml = """
        { [ ] } \(msg)
        """; if let some = perhaps { print(some) } }"####;
        no_errors(Lang::Swift, text);
        robust(Lang::Swift, text);
    }
}
