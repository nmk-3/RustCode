use super::managed;
use crate::{code::model::File, scan::Lang};

#[rustfmt::skip]
pub const KEYWORDS: &[&str] = &[
    "abstract", "assert", "boolean", "break", "byte", "case", "catch", "char", "class", "const",
    "continue", "default", "do", "double", "else", "enum", "extends", "final", "finally", "float",
    "for", "goto", "if", "implements", "import", "instanceof", "int", "interface", "long",
    "native", "new", "package", "private", "protected", "public", "return", "short", "static",
    "strictfp", "super", "switch", "synchronized", "this", "throw", "throws", "transient", "try",
    "void", "volatile", "while", "true", "false", "null", "_",
];
#[rustfmt::skip]
pub const BUILTINS: &[&str] = &[
    "Object", "String", "StringBuilder", "Class", "System", "Math", "Integer", "Long", "Double",
    "Boolean", "Character", "Byte", "Short", "Float", "Number", "Void", "Throwable", "Exception",
    "RuntimeException", "IllegalArgumentException", "Iterable", "Comparable", "AutoCloseable",
    "List", "Set", "Map", "ArrayList", "HashMap", "HashSet", "Optional", "Collections", "Arrays",
    "Stream", "Override", "Deprecated", "FunctionalInterface", "SuppressWarnings",
];
pub fn parse(src: &str) -> File {
    managed::parse(src, Lang::Java, KEYWORDS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, Project};
    use serde_json::json;

    const SAMPLE: &str = r#"
package app;
import java.util.List;
public class Store<T> extends Base implements Service {
    private final int capacity = 20;
    public Store(int size) { int count = size; }
    /** Find a value. */
    @Override
    public T find(final int index) throws Exception {
        var name = new String("value");
        for (int i = 0; i < index; i++) { int count = i; }
        try { return cache(name); }
        catch (Exception error) { throw error; }
    }
    public enum Mode { FAST, SAFE }
    public record Entry(String name, int count) {}
    String note = """
        braces not code { [ ")
        """;
    void work() {
        java.util.function.Function<Integer,Integer> f = x -> x + 1;
    }
}
"#;

    #[test]
    fn java_outline_and_incomplete() {
        no_errors(Lang::Java, SAMPLE);
        robust(Lang::Java, SAMPLE);
        let got = outline(Lang::Java, SAMPLE);
        for item in [
            "Class Store",
            "TypeParam Store.T",
            "Constant Store.capacity: int",
            "Constructor Store.Store: Store",
            "Parameter size: int",
            "Variable count: int",
            "Method Store.find: T",
            "Parameter index: int",
            "Variable name: String",
            "Variable i: int",
            "Parameter error: Exception",
            "Enum Store.Mode",
            "EnumMember Mode.FAST: Mode",
            "Class Store.Entry",
            "Field Entry.name: String",
            "Field Store.note: String",
            "Method Store.work: void",
            "Parameter x",
        ] {
            assert!(got.iter().any(|s| s == item), "missing {item}: {got:#?}");
        }
    }

    #[test]
    fn unresolved_qualified_type_or_static_qualifier_blocks_partial_rename() {
        for use_body in [
            "lib.Point p;",
            "lib.Point[] p;",
            "lib.Point p = new lib.Point(1);",
            "int f(lib.Point p){return 1;}",
            "int f(){return lib.Point.answer();}",
            "int f(){return lib.Point.VALUE;}",
            "Class<?> f(){return lib.Point.class;}",
            "java.util.function.IntFunction<lib.Point> f(){return lib.Point::new;}",
        ] {
            let target = "package lib; public class §Point {public Point(int n){} public static int answer(){return 1;} public static final int VALUE=1;}";
            let caller = format!("package use; class Use {{ {use_body} }}");
            let p = Project::new(&[("lib/Point.java", target), ("use/Use.java", &caller)]);
            assert!(p.rename("Renamed").is_err(), "{use_body}");
        }
        let p = Project::new(&[
            ("lib/Point.java", "package lib; public class Point {}"),
            ("use/Use.java", "package use; class Use { lib.§Point p; }"),
        ]);
        assert!(p.rename("Renamed").is_err());
    }

    #[test]
    fn qualified_type_completeness_veto_preserves_other_proven_renames() {
        let p = Project::new(&[
            ("lib/Point.java", "package lib; public class §Point {}"),
            ("other/Point.java", "package other; public class Point {}"),
            (
                "use/OtherUse.java",
                "package use; class OtherUse { other.Point p; }",
            ),
            (
                "use/Use.java",
                "package use; import lib.Point; class Use { Point p; }",
            ),
        ]);
        let renamed = p.rename("Renamed").unwrap();
        assert_eq!(renamed[1], "package other; public class Point {}");
        assert_eq!(renamed[2], "package use; class OtherUse { other.Point p; }");
        assert_eq!(
            renamed[3],
            "package use; import lib.Renamed; class Use { Renamed p; }"
        );

        let p = Project::new(&[
            ("lib/Point.java", "package lib; public class §Point {}"),
            ("use/Use.java", "package use; class Use { static class lib { static class Point {} } lib.Point p; }"),
        ]);
        let renamed = p.rename("Renamed").unwrap();
        assert_eq!(
            renamed[1],
            "package use; class Use { static class lib { static class Point {} } lib.Point p; }"
        );

        let p = Project::new(&[
            ("lib/Point.java", "package lib; public class Point {}"),
            (
                "use/Use.java",
                "package use; class Use { lib.Point p; int §value; int f(){return value;} }",
            ),
        ]);
        let renamed = p.rename("count").unwrap();
        assert_eq!(
            renamed[1],
            "package use; class Use { lib.Point p; int count; int f(){return count;} }"
        );
    }

    #[test]
    fn java_navigation_and_rename() {
        goto(&[(
            "Demo.java",
            "class Demo { int ¤value; int get(){ return this.§value; } }",
        )]);
        goto(&[(
            "Demo.java",
            "class Demo { int value; int get(int ¤value){ return §value; } }",
        )]);
        goto(&[
            (
                "app/Point.java",
                "package app; public class Point { public int ¤x; }",
            ),
            (
                "use/Use.java",
                "package use; import app.Point; class Use { int read(Point p) { return p.§x; } }",
            ),
        ]);
        goto(&[
            ("app/Point.java", "package app; public class ¤Point {}"),
            (
                "use/Use.java",
                "package use; import app.Point; class Use { §Point p; }",
            ),
        ]);
        refs(&[(
            "Demo.java",
            "class Demo { int f(int ¤§a) { int b = ¤a; return ¤a + b; } }",
        )]);
        let p = Project::new(&[("Demo.java", "class Demo { int f(int §a) { String t = \"a\"; return a; } int g(int a) { return a; } }")]);
        assert_eq!(p.rename("number").unwrap()[0], "class Demo { int f(int number) { String t = \"a\"; return number; } int g(int a) { return a; } }");
        let p = Project::new(&[(
            "Demo.java",
            "class Demo { int f(int n) { int local = n; return §loc; } }",
        )]);
        assert!(p.labels().iter().any(|s| s == "local"));
        let p = Project::new(&[(
            "Demo.java",
            "class Demo { int f(int n) { return n; } int g(){ return §f(1); } }",
        )]);
        assert!(p
            .ask("hover", json!({}))
            .unwrap()
            .to_string()
            .contains("int f(int n)"));
    }
}
