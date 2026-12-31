use crate::{code::model::File, scan::Lang};

pub const KEYWORDS: &[&str] = &[
    "as",
    "break",
    "class",
    "continue",
    "do",
    "else",
    "false",
    "for",
    "fun",
    "if",
    "in",
    "interface",
    "is",
    "null",
    "object",
    "package",
    "return",
    "super",
    "this",
    "throw",
    "true",
    "try",
    "typealias",
    "typeof",
    "val",
    "var",
    "when",
    "while",
];
pub const BUILTINS: &[&str] = &[
    "Any",
    "Unit",
    "Nothing",
    "Int",
    "Long",
    "Short",
    "Byte",
    "UInt",
    "Float",
    "Double",
    "Boolean",
    "Char",
    "String",
    "Array",
    "List",
    "MutableList",
    "Map",
    "MutableMap",
    "Set",
    "MutableSet",
    "Sequence",
    "Pair",
    "Triple",
    "Result",
    "Throwable",
    "Exception",
    "print",
    "println",
    "listOf",
    "mapOf",
    "setOf",
    "mutableListOf",
    "arrayOf",
    "require",
    "check",
    "error",
    "TODO",
    "lazy",
    "run",
    "with",
    "repeat",
];
pub fn parse(src: &str) -> File {
    super::modern::parse(src, Lang::Kotlin, KEYWORDS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, sound, Project};
    use serde_json::json;
    const SAMPLE: &str = r####"
package sample
import sample.util.Helper as H
interface Shape { fun area(scale: Double): Double }
data class Circle(val radius: Double) : Shape {
    override fun area(scale: Double): Double { val result = radius * scale; return result }
}
fun Circle.describe(): String = "radius $radius"
enum class Status { PENDING, DONE; }
typealias Number = Double
fun echo(value: String): String = value
fun main() {
    val thing: Circle = Circle(radius = 2.0)
    val (a, b) = Pair(1, 2)
    val text = "hello ${thing.radius} $a"
    val rx = """[(){}]+ ${thing.radius}""".toRegex()
    val values = listOf(a, b).map { x -> x * 2 }
    for (item in values) { println(item) }
    try { println(thing.area(scale = 1.0)) } catch (e: Exception) { println(e) }
}
"####;
    #[test]
    fn direct_typed_local_copy_navigation_and_completion() {
        let prefix = "data class User(val name: String)\ndata class Other(val name: String, val count: Int)\n";
        let ordinary =
            format!("{prefix}fun f(source: User) {{ val copy = source; println(copy.name) }}");
        assert!(outline(Lang::Kotlin, &ordinary).contains(&"Constant copy: User".into()));
        goto(&[("A.kt", "data class User(val ¤name: String)\ndata class Other(val name: String)\nfun f(source: User) { val copy = source; println(copy.§name) }")]);
        let content = format!("{prefix}fun f(source: User) {{ val copy = source; copy.§ }}");
        let p = Project::new(&[("A.kt", &content)]);
        assert!(p.labels().contains(&"name".into()));
        assert!(!p.labels().contains(&"count".into()));
        for suffix in [
            "fun f(source: User) { val copy = source.name; println(copy) }",
            "fun create():User=User(\"test\")\nfun f(){ val copy=create().name; println(copy) }",
            "fun f(source: User) { val copy = (source); println(copy) }",
            "fun <User> f(source: User) { val copy = source; println(copy) }",
        ] {
            assert!(
                outline(Lang::Kotlin, &format!("{prefix}{suffix}"))
                    .contains(&"Constant copy".into()),
                "{suffix}"
            );
        }
        let invalid_receiver = format!(
            "{prefix}fun f(source: User) {{ val copy = source.name; println(copy.§name) }}"
        );
        let p = Project::new(&[("A.kt", &invalid_receiver)]);
        assert!(p.rename("changed").is_err());
    }
    #[test]
    fn declarations_and_lexing() {
        no_errors(Lang::Kotlin, SAMPLE);
        robust(Lang::Kotlin, SAMPLE);
        let decl = outline(Lang::Kotlin, SAMPLE);
        eprintln!("{}", decl.join("\n"));
        for want in [
            "Import H",
            "Interface Shape",
            "Method Shape.area: Double",
            "Class Circle",
            "Field Circle.radius: Double",
            "Method Circle.describe: String",
            "Enum Status",
            "EnumMember Status.PENDING: Status",
            "EnumMember Status.DONE: Status",
            "TypeAlias Number: Double",
            "Function echo: String",
            "Parameter value: String",
            "Constant thing: Circle",
            "Constant a",
            "Constant b",
            "Parameter x",
            "Variable item",
            "Variable e: Exception",
        ] {
            assert!(decl.iter().any(|s| s == want), "missing {want}: {decl:?}");
        }
    }
    #[test]
    fn resolution_and_features() {
        goto(&[("A.kt","data class Circle(val ¤radius: Double)\nfun main() { val x: Circle = Circle(radius = 1.0); println(x.§radius) }")]);
        goto(&[
            (
                "sample/Circle.kt",
                "package sample\ndata class Circle(val ¤radius: Double)",
            ),
            (
                "sample/B.kt",
                "package sample\nfun f(c: Circle) { println(c.§radius) }",
            ),
        ]);
        goto(&[(
            "A.kt",
            "fun f(x: Int) { val x = x+1; run { val ¤x = 5; println(§x) } }",
        )]);
        refs(&[(
            "A.kt",
            r#"fun f(¤value: String) { println(¤value); println("$§¤value") }"#,
        )]);
        let p = Project::new(&[(
            "A.kt",
            r#"fun f(§value: String) { println(value); println("$value ${value}") }"#,
        )]);
        assert_eq!(
            p.rename("name").unwrap(),
            [r#"fun f(name: String) { println(name); println("$name ${name}") }"#]
        );
        let p = Project::new(&[(
            "A.kt",
            "data class Circle(val radius: Double)\nfun f(c: Circle) { c.§ }",
        )]);
        assert!(p.labels().contains(&"radius".into()));
        goto(&[(
            "A.kt",
            "fun echo(¤value: String): String = value\nfun f() { echo(§value = \"x\") }",
        )]);
        let p = Project::new(&[(
            "A.kt",
            "fun echo(value: String): String = value\nfun f() { §echo(\"x\") }",
        )]);
        assert!(!p.ask("hover", json!({})).unwrap().is_null());
    }
    #[test]
    fn deep_nesting() {
        for (a, b) in [("{", "}"), ("(", ")"), ("/*", "*/")] {
            let s = format!("{}{}", a.repeat(100_000), b.repeat(100_000));
            let now = std::time::Instant::now();
            sound(Lang::Kotlin, &s);
            eprintln!("Kotlin {a}: {:?}", now.elapsed());
        }
    }

    #[test]
    fn explicit_primary_constructor_members_are_indexed() {
        for visibility in ["", "private ", "protected ", "public ", "internal "] {
            let source = format!("class Box<T> {visibility}constructor(val item: T, plain: Int) {{ fun get(): T = item }}");
            let decl = outline(Lang::Kotlin, &source);
            assert!(decl.iter().any(|s| s == "Field Box.item: T"), "{decl:?}");
            assert!(decl.iter().any(|s| s == "Parameter plain: Int"), "{decl:?}");
            assert!(
                !decl.iter().any(|s| s == "Field Box.plain: Int"),
                "{decl:?}"
            );
        }
        goto(&[("A.kt", "class Box private constructor(val ¤item: Int) { fun get(): Int = item }\nfun f(b: Box){ println(b.§item) }")]);
        goto(&[(
            "A.kt",
            "class Box internal constructor(val ¤item: Int)\nfun f(b: Box){ println(b.§item) }",
        )]);
        goto(&[(
            "A.kt",
            "class Box<T> public constructor(val ¤item: T)\nfun f(b: Box<Int>){ println(b.§item) }",
        )]);
        goto(&[(
            "A.kt",
            "class Cell<T>(val ¤item: T)\nfun f(b: Cell<String>){ println(b.§item) }",
        )]);
        let p = Project::new(&[(
            "A.kt",
            "class Box private constructor(val item: Int)\nfun f(b: Box){b.§}",
        )]);
        assert!(p.labels().contains(&"item".into()));
    }
}

#[cfg(test)]
mod safety_tests {
    use crate::code::testing::{goto, no_errors, robust, Project};
    use crate::scan::Lang;
    use serde_json::json;
    #[test]
    fn explicit_packages_and_label_rename() {
        goto(&[
            ("weird/A.kt", "package util\nclass ¤Thing"),
            (
                "looks/right/B.kt",
                "package app\nimport util.Thing as T\nfun f(t: §T) {}",
            ),
        ]);
        goto(&[
            ("same/A.kt", "package util\nclass Thing"),
            ("same/B.kt", "package other\nfun f(t: §Thing) {}"),
        ]);
        goto(&[
            ("different/A.kt", "package util\nclass ¤Thing"),
            ("same/B.kt", "package util\nfun f(t: §Thing) {}"),
        ]);
        let p = Project::new(&[
            (
                "A.kt",
                "package app\nfun echo(§value: String): String = value",
            ),
            ("B.kt", "package app\nfun f() { echo(value = \"hello\") }"),
        ]);
        assert!(p.rename("message").is_err());
        let p = Project::new(&[(
            "A.kt",
            "fun echo(§value: String): String = value\nfun f() { echo(value = \"hello\") }",
        )]);
        assert_eq!(p.rename("message").unwrap(),["fun echo(message: String): String = message\nfun f() { echo(message = \"hello\") }"]);
        goto(&[("A.kt", "fun f() { val `¤hello` = 1; println(`§hello`) }")]);
    }
    #[test]
    fn signature_folds_diagnostics() {
        let p = Project::new(&[(
            "A.kt",
            "fun echo(value: String): String {\n  return value\n}\nfun f() { echo(§\"world\") }",
        )]);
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
        assert!(!super::parse("fun f() { if (true) {").errors.is_empty());
        let text = r#"class X(val a: Int, plain: Int) { companion object { fun make(): X = X(1, 2) } fun f() { val c = "${a + (1)}" } }"#;
        no_errors(Lang::Kotlin, text);
        robust(Lang::Kotlin, text);
    }
}
