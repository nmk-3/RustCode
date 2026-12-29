use super::managed;
use crate::{code::model::File, scan::Lang};

#[rustfmt::skip]
pub const KEYWORDS: &[&str] = &[
    "abstract", "as", "base", "bool", "break", "byte", "case", "catch", "char", "checked", "class",
    "const", "continue", "decimal", "default", "delegate", "do", "double", "else", "enum", "event",
    "explicit", "extern", "false", "finally", "fixed", "float", "for", "foreach", "goto", "if",
    "implicit", "in", "int", "interface", "internal", "is", "lock", "long", "namespace", "new",
    "null", "object", "operator", "out", "override", "params", "private", "protected", "public",
    "readonly", "ref", "return", "sbyte", "sealed", "short", "sizeof", "stackalloc", "static",
    "string", "struct", "switch", "this", "throw", "true", "try", "typeof", "uint", "ulong",
    "unchecked", "unsafe", "ushort", "using", "virtual", "void", "volatile", "while",
];
#[rustfmt::skip]
pub const BUILTINS: &[&str] = &[
    "System", "Console", "Math", "String", "Object", "Int32", "Int64", "Boolean", "Exception",
    "ArgumentException", "List", "Dictionary", "HashSet", "IEnumerable", "ICollection",
    "Array", "Task", "ValueTask", "CancellationToken", "IDisposable", "DateTime", "TimeSpan",
    "Guid", "Action", "Func", "Span", "ReadOnlySpan", "var", "dynamic",
];
pub fn parse(src: &str) -> File {
    managed::parse(src, Lang::CSharp, KEYWORDS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, Project};

    const SAMPLE: &str = r####"
using System;
using System.Collections.Generic;
namespace App.Core;
public partial class Store<T> : Base, IService {
    public Store(int size) { var initial = size; }
    private readonly int limit = 20;
    public string Label { get; private set; }
    public int Count => limit;
    public T Read(int index) {
        var label = new StringBuilder();
        foreach (var item in items) { Console.WriteLine(item); }
        try { return Retrieve(index); }
        catch (Exception error) { throw error; }
    }
    public enum Mode { Fast = 1, Safe = 2 }
    public record Entry(string Name, int Size);
    string Message(int value) => $@"value={value}, {{literal}}";
    string Raw(int value) => $$"""{{value}} {literal}""";
    Func<int,int> f = x => x + 1;
}
"####;

    #[test]
    fn csharp_outline_and_incomplete() {
        no_errors(Lang::CSharp, SAMPLE);
        robust(Lang::CSharp, SAMPLE);
        let got = outline(Lang::CSharp, SAMPLE);
        for item in [
            "Module Core",
            "Class Core.Store",
            "TypeParam Store.T",
            "Constructor Store.Store: Store",
            "Parameter size: int",
            "Variable initial",
            "Field Store.limit: int",
            "Field Store.Label: string",
            "Field Store.Count: int",
            "Method Store.Read: T",
            "Parameter index: int",
            "Variable label: StringBuilder",
            "Variable item",
            "Parameter error: Exception",
            "Enum Store.Mode",
            "EnumMember Mode.Fast: Mode",
            "Class Store.Entry",
            "Field Entry.Name: string",
            "Method Store.Message: string",
            "Method Store.Raw: string",
            "Field Store.f: Func",
            "Parameter x",
        ] {
            assert!(got.iter().any(|s| s == item), "missing {item}: {got:#?}");
        }
    }

    #[test]
    fn csharp_navigation_interpolation_rename() {
        goto(&[(
            "Demo.cs",
            "class Demo { int ¤Value { get; set; } int Get(){ return this.§Value; } }",
        )]);
        goto(&[(
            "Demo.cs",
            "class Demo { int Value; int Get(int ¤Value){ return §Value; } }",
        )]);
        goto(&[
            (
                "Point.cs",
                "namespace App; public class Point { public int ¤X { get; set; } }",
            ),
            (
                "Use.cs",
                "using App; class Use { int Read(Point p) { return p.§X; } }",
            ),
        ]);
        refs(&[(
            "Demo.cs",
            r##"class Demo { string F(int ¤§value) => $"{¤value}:{¤value:000}"; }"##,
        )]);
        let p = Project::new(&[(
            "Demo.cs",
            r##"class Demo { string F(int §value) => @$"value={value}, {{value}}"; }"##,
        )]);
        assert_eq!(
            p.rename("number").unwrap()[0],
            r##"class Demo { string F(int number) => @$"value={number}, {{value}}"; }"##
        );
        let p = Project::new(&[(
            "Demo.cs",
            r####"class Demo { string F(int §value) => $$"""{{value}} {value}"""; }"####,
        )]);
        assert_eq!(
            p.rename("number").unwrap()[0],
            r####"class Demo { string F(int number) => $$"""{{number}} {value}"""; }"####
        );
        let p = Project::new(&[(
            "Demo.cs",
            "class Demo { int Get(){ int local = 1; return §loc; } }",
        )]);
        assert!(p.labels().iter().any(|s| s == "local"));
    }
}
