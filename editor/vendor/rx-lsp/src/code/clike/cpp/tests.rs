use crate::code::testing::{goto, no_errors, outline, refs, robust, sound, Project};
use crate::scan::Lang;

const C_SAMPLE: &str = r#"/* A ring buffer. */
#include <stdio.h>
#include "ring.h"

#define RING_MAX 16
#define MIN(a, b) ((a) < (b) ? (a) : (b))
#define BEGIN {

typedef unsigned char u8;
typedef struct ring ring;
typedef int (*visit_fn)(void *user, u8 byte);

struct ring {
	u8 *data, tail[4];
	size_t len : 7;
	struct { int x, y; } pos;
	union { int i; float f; };
	int (*on_full)(struct ring *self, int code);
};

typedef struct {
	const char *name;
	enum { OFF, ON = 1 } state;
} option_t, *option_p;

enum color { RED, GREEN = RED + 1, };

extern int counter;
int counter = 0;
static const struct option_table opts[] = {
	{ .name = "a", .state = ON },
	[RED] = { .name = "b" },
};

static int helper(ring *r, int n);

static inline __attribute__((unused)) unsigned long
hash(const char *s, size_t n)
{
	unsigned long h = 5381UL, i;
	for (i = 0; i < n; i++)
		h = h * 33 + s[i];
	for (int k = 0; k < 3; ++k) { h ^= k; }
	return h;
}

int old_style(a, b)
	int a;
	struct ring *b;
{
	return a + b->len;
}

static int helper(ring *r, int n)
{
	struct point { int x; } p = { .x = n };
	ring *q = r, **qq = &q;
	int m = MIN(n, RING_MAX);
	r->pos.x = p.x * m;
	switch (n) {
	case RED: goto done;
	case 'x': { int inner = 1; return inner; }
	default: break;
	}
	r->on_full(r, 1);
	n < m, m > n;
done:
	return printf("%d {\n", counter), (*qq)->len;
}

int main(void) { return helper(NULL, 1'0' > 2); }
"#;

#[test]
fn c_declarations() {
    no_errors(Lang::C, C_SAMPLE);
    robust(Lang::C, C_SAMPLE);
    assert_eq!(
        outline(Lang::C, C_SAMPLE),
        [
            "Macro RING_MAX",
            "Macro MIN",
            "Parameter a",
            "Parameter b",
            "Macro BEGIN",
            "TypeAlias u8: unsigned",
            "TypeAlias ring: ring",
            "TypeAlias visit_fn",
            "Parameter user",
            "Parameter byte: u8",
            "Struct ring",
            "Field ring.data: u8",
            "Field ring.tail: u8",
            "Field ring.len: size_t",
            "Field ring.pos.x: int",
            "Field ring.pos.y: int",
            "Field ring.pos: ring.pos",
            "Field ring.i: int",
            "Field ring.f: float",
            "Field ring.on_full",
            "Parameter self: ring",
            "Parameter code: int",
            "Field option_t.name: char",
            "EnumMember OFF",
            "EnumMember ON",
            "Field option_t.state",
            "Struct option_t",
            "TypeAlias option_p: option_t",
            "Enum color",
            "EnumMember RED: color",
            "EnumMember GREEN: color",
            "Variable counter: int",
            "Variable counter: int",
            "Constant opts: option_table",
            "Function helper: int",
            "Parameter r: ring",
            "Parameter n: int",
            "Function hash: unsigned",
            "Parameter s: char",
            "Parameter n: size_t",
            "Variable h: unsigned",
            "Variable i: unsigned",
            "Variable k: int",
            "Function old_style: int",
            "Parameter a: int",
            "Parameter b: ring",
            "Function helper: int",
            "Parameter r: ring",
            "Parameter n: int",
            "Struct point",
            "Field point.x: int",
            "Variable p: point",
            "Variable q: ring",
            "Variable qq: ring",
            "Variable m: int",
            "Variable inner: int",
            "Function main: int",
        ]
    );
}

const CPP_SAMPLE: &str = r##"#pragma once
#include <vector>

#ifdef __cplusplus
extern "C" {
#endif
int c_api(int x);
#ifdef __cplusplus
}
#endif

namespace geo::detail {
inline constexpr int kMax = 1'000'000;
}

namespace geo {

enum class Color : unsigned char { Red, Green = 2 };
enum Plain { PLAIN_A };
class Forward;

template <typename T, int N = 3, class... Rest>
struct Vec {
	using value_type = T;
	T items[N]{};
	static constexpr int size() { return N; }
	T& operator[](int i) { return items[i]; }
	template <class U> Vec<U, N> cast() const;
	explicit operator bool() const noexcept { return size() > 0; }
	friend bool operator==(const Vec& a, const Vec& b) { return &a == &b; }
	friend class Forward;
};

/// A shape.
class EXPORT Shape : public Base, private virtual detail::Mixin<int> {
public:
	Shape() = default;
	explicit Shape(double w, Color c = Color::Red) : Base(w), width_(w), color_{c} {}
	Shape(const Shape&) = delete;
	virtual ~Shape();
	[[nodiscard]] virtual double area() const = 0;
	std::unique_ptr<Shape> clone() const;
	auto name() const -> std::string { return R"x(a "quoted" )" {)x"; }
	static int count;
	struct Nested { int deep; };
	bool operator<(const Shape& o) const { return width_ < o.width_; }
protected:
	double width_ = 0, height_{1.5};
	Color color_ : 3;
	std::map<std::string, std::vector<int>> table_;
	void (Shape::*handler_)(int) = nullptr;
};

template <class T> concept Sized = requires(T t) { t.size(); };

template <typename T>
	requires Sized<T> && (sizeof(T) > 1)
T max_of(const std::vector<T>& xs, T init = T{});

}  // namespace geo

#define DECLARE(Name) class Name##Impl; int get_##Name()
DECLARE(Foo);

using Callback = std::function<void(int)>;
using namespace geo;
using geo::Shape;
namespace fs = std::filesystem;

int geo::Shape::count = 0;
geo::Shape::~Shape() {}
std::unique_ptr<Shape> geo::Shape::clone() const { return nullptr; }

template <typename T>
T geo::max_of(const std::vector<T>& xs, T init)
{
	for (const auto& x : xs) if (init < x) init = x;
	for (auto& [key, value] : table) { use(key, value); }
	return init;
}

namespace {
int hidden() { return 1; }
}

int main(int argc, char* argv[])
{
	Shape shape(1.0);
	Shape* p = new Shape(2.0), copy = shape;
	auto q = std::make_unique<Shape>(3);
	auto r = Vec<int, 3>{};
	std::vector<int> v{1, 2, 3};
	int total = 0;
	auto add = [&total, scale = 2, this](int n, auto... rest) mutable -> int {
		int local = n * scale;
		return total += local;
	};
	if (auto it = find(v, 1); it != v.end()) add(*it);
	else if (Shape* s = p) s->area();
	try { throw 1; } catch (const std::exception& e) { log(e.what()); }
	p->area() < 2 && copy.area() > 1;
	total < argc, argc > total;
	v[0] = argc * total;
	delete p;
	foo(argc) * total;
label:
	return static_cast<int>(q->area());
}
"##;

#[test]
fn cpp_declarations() {
    no_errors(Lang::Cpp, CPP_SAMPLE);
    robust(Lang::Cpp, CPP_SAMPLE);
    assert_eq!(
        outline(Lang::Cpp, CPP_SAMPLE),
        [
            "Function c_api: int",
            "Parameter x: int",
            "Module geo",
            "Module geo.detail",
            "Constant detail.kMax: int",
            "Module geo",
            "Enum geo.Color",
            "EnumMember Color.Red: Color",
            "EnumMember Color.Green: Color",
            "Enum geo.Plain",
            "EnumMember geo.PLAIN_A: Plain",
            "TypeParam Vec.T",
            "TypeParam Vec.N",
            "TypeParam Vec.Rest",
            "Struct geo.Vec",
            "TypeAlias Vec.value_type: T",
            "Field Vec.items: T",
            "Method Vec.size: int",
            "Method Vec.operator[]: T",
            "Parameter i: int",
            "TypeParam U",
            "Method Vec.cast: Vec",
            "Method Vec.operator bool",
            "Function geo.operator==: bool",
            "Parameter a: Vec",
            "Parameter b: Vec",
            "Class geo.Shape",
            "Constructor Shape.Shape: Shape",
            "Constructor Shape.Shape: Shape",
            "Parameter w: double",
            "Parameter c: Color",
            "Constructor Shape.Shape: Shape",
            "Method Shape.~Shape",
            "Method Shape.area: double",
            "Method Shape.clone: Shape",
            "Method Shape.name: string",
            "Field Shape.count: int",
            "Struct Shape.Nested",
            "Field Nested.deep: int",
            "Method Shape.operator<: bool",
            "Parameter o: Shape",
            "Field Shape.width_: double",
            "Field Shape.height_: double",
            "Field Shape.color_: Color",
            "Field Shape.table_: map",
            "Field Shape.handler_",
            "TypeParam T",
            "TypeAlias geo.Sized",
            "Parameter t: T",
            "TypeParam T",
            "Function geo.max_of: T",
            "Parameter xs: vector",
            "Parameter init: T",
            "Macro DECLARE",
            "Parameter Name",
            "TypeAlias Callback: function",
            "Import Shape",
            "Import fs",
            "Field Shape.count: int",
            "Method Shape.~Shape",
            "Method Shape.clone: Shape",
            "TypeParam T",
            "Function geo.max_of: T",
            "Parameter xs: vector",
            "Parameter init: T",
            "Variable x",
            "Variable key",
            "Variable value",
            "Function hidden: int",
            "Function main: int",
            "Parameter argc: int",
            "Parameter argv: char",
            "Variable shape: Shape",
            "Variable p: Shape",
            "Variable copy: Shape",
            "Variable q: Shape",
            "Variable r: Vec",
            "Variable v: vector",
            "Variable total: int",
            "Variable add",
            "Variable scale",
            "Parameter n: int",
            "Parameter rest",
            "Variable local: int",
            "Variable it: find()",
            "Variable s: Shape",
            "Parameter e: exception",
        ]
    );
}

#[test]
fn c_navigation() {
    // Prototype and definition are one.
    goto(&[
        ("a.h", "int ¤area(int w);"),
        ("a.c", "#include \"a.h\"\nint ¤area(int w) { return w; }"),
        ("b.c", "int main(void) { return §area(1); }"),
    ]);
    goto(&[
        ("inc/util.h", "¤"),
        ("inc/util.c", ""),
        ("other/my_util.h", ""),
        ("a.c", "#include \"§util.h\""),
    ]);
    // Static functions stay in their file.
    refs(&[
        (
            "a.c",
            "static int ¤help(int);\nstatic int §¤help(int n) { return n; }\nint a(void) { return ¤help(1); }",
        ),
        ("b.c", "static int help(void) { return 1; }\nint b(void) { return help(); }"),
    ]);
    // Tags and variables of the same name.
    goto(&[(
        "a.c",
        "struct ¤node { int v; };\nint f(int node) { struct §node *n; return n->v + node; }",
    )]);
    goto(&[(
        "a.c",
        "struct node { int v; };\nint f(int ¤node) { struct node *n; return n->v + §node; }",
    )]);
    goto(&[(
        "a.c",
        "struct p { int ¤x; }; struct q { int x; };\nint f(struct p *a) { return a->§x; }",
    )]);
    goto(&[(
        "a.c",
        "typedef struct { struct { int ¤x; } pos; int x; } p;\nint f(p *a) { return a->pos.§x; }",
    )]);
    goto(&[(
        "a.c",
        "typedef struct { int ¤x; } P; struct Q { int x; };\nint f(P a[4]) { return a[2].§x; }",
    )]);
    goto(&[(
        "a.c",
        "struct P { int ¤x; }; struct Q { int x; };\nint f(void *a) { return ((struct P *)a)->§x; }",
    )]);
    // Designated initializers.
    goto(&[(
        "a.c",
        "struct P { int ¤x; }; struct Q { int x; };\nstatic struct P p = { .§x = 1 };",
    )]);
    goto(&[(
        "a.c",
        "struct Q { int ¤x; }; struct P { int x; struct Q q; };\nstruct P p[] = { { .q = { .§x = 1 } } };",
    )]);
    goto(&[(
        "a.c",
        "struct Q { int x; }; struct P { int ¤x; };\nvoid g(void) { f((struct P){ .§x = 1 }); }",
    )]);
    // Macros and their parameters.
    goto(&[(
        "a.c",
        "int ¤x;\n#define ADD(a, b) ((a) + (b) + §x)\nint y = ADD(1, 2);",
    )]);
    goto(&[("a.c", "int a;\n#define ADD(¤a, b) \\\n  ((§a) + (b))")]);
    goto(&[("a.h", "#define ¤ADD(a) a"), ("a.c", "int y = §ADD(1);")]);
    goto(&[("a.c", "#define ¤ON 1\n#if §ON\nint x;\n#endif")]);
    // An enumerator is visible everywhere.
    goto(&[
        ("a.h", "enum color { ¤RED };"),
        ("a.c", "int f(void) { return §RED; }"),
    ]);
    // Shadowing, and the scope of a loop.
    goto(&[(
        "a.c",
        "void f(int i) { for (int ¤i = 0; i < 3; §i++) g(i); g(i); }",
    )]);
    goto(&[(
        "a.c",
        "void f(int ¤i) { for (int i = 0; i < 3; i++) g(i); g(§i); }",
    )]);
    goto(&[("a.c", "int f(¤n) int n; { return §n; }")]);
}

#[test]
fn conditions_do_not_break_brackets() {
    let split = r#"
#ifdef WIDE
int f(int a, int b) {
#else
int f(int a) {
#endif
	int x = a;
#if defined(A) && \
	!defined(B)
	if (x) {
#elif C
	if (a) {
#else
	{
#endif
		x++;
	}
	return x;
}
int g(void) { return f(1); }
#if 0
it's not } code (
#endif
#error Don't parse this {
int h(void) { return 2; }
"#;
    no_errors(Lang::C, split);
    robust(Lang::C, split);
    assert_eq!(
        outline(Lang::C, split),
        [
            "Function f: int",
            "Parameter a: int",
            "Parameter b: int",
            "Variable x: int",
            "Function g: int",
            "Function h: int",
        ]
    );
    // Both alternatives are known if each is whole.
    let whole = "#if A\nint f(int a) { return a; }\n#else\nint f(long b) { return b; }\n#endif\n";
    assert_eq!(outline(Lang::C, whole).len(), 4);
    // Names in the branch that was set aside still count.
    refs(&[(
        "a.c",
        "int §¤n;\nint f(void) {\n#if A\n\tif (¤n) {\n#else\n\tif (!¤n) {\n#endif\n\t}\n}\n#define N (¤n + 1)\n",
    )]);
    let f = crate::code::analyze(Lang::C, "int f(void) { return (1; }").unwrap();
    assert_eq!(f.errors.len(), 1);
}

#[test]
fn cpp_navigation() {
    goto(&[
        (
            "shape.h",
            "namespace geo { class Shape { public: double ¤area() const; int id; }; }",
        ),
        (
            "shape.cpp",
            "#include \"shape.h\"\nnamespace geo {\ndouble Shape::¤area() const { return id; }\n}",
        ),
        (
            "main.cpp",
            "#include \"shape.h\"\nint main() { geo::Shape s; return s.§area(); }",
        ),
    ]);
    // Members named without a receiver, in the class and outside of it.
    goto(&[
        ("a.h", "struct B { int ¤id; }; struct A : B { int f(); };"),
        ("a.cpp", "int A::f() { return §id; }"),
    ]);
    // `x` the member and `x` the parameter.
    goto(&[("a.cpp", "struct A { int ¤x; A(int x) : §x(x) {} };")]);
    goto(&[("a.cpp", "struct A { int x; A(int ¤x) : x(§x) {} };")]);
    goto(&[(
        "a.cpp",
        "struct ¤B { B(int); }; struct A : B { A() : §B(1) {} };",
    )]);
    // Smart pointers, `auto` and lambdas.
    goto(&[(
        "a.cpp",
        "struct A { void ¤go(); }; struct C { void go(); };\nvoid f() { auto p = std::make_unique<A>(); [&] { p->§go(); }(); }",
    )]);
    goto(&[(
        "a.cpp",
        "struct A { A& ¤with(int); A& two(); }; struct C { void with(); };\nvoid f(A a) { a.two().§with(1); }",
    )]);
    goto(&[(
        "a.cpp",
        "void f() { int ¤n = 1; auto g = [n = §n + 1](int m) { return n + m; }; }",
    )]);
    goto(&[(
        "a.cpp",
        "void f() { int n = 1; auto g = [¤n = n + 1](int m) { return §n + m; }; }",
    )]);
    // Enumerators, scoped and not.
    goto(&[(
        "a.cpp",
        "enum class C { ¤Red }; enum D { Red };\nauto c = C::§Red;",
    )]);
    goto(&[(
        "a.cpp",
        "enum D { ¤Red };\nstruct S { int f() { return Red + D::§Red; } };",
    )]);
    // Namespaces: own, imported, and by path.
    goto(&[
        (
            "u.h",
            "namespace util { int ¤clamp(int); }\nint clamp(long);",
        ),
        (
            "a.cpp",
            "using namespace util;\nint f() { return §clamp(1); }",
        ),
    ]);
    goto(&[
        (
            "u.h",
            "namespace a::util { int ¤clamp(int); }\nnamespace b { int clamp(int); }",
        ),
        ("a.cpp", "int f() { return a::util::§clamp(1); }"),
    ]);
    goto(&[
        ("u.h", "namespace util { int ¤clamp(int); }"),
        ("a.cpp", "using util::clamp;\nint f() { return §clamp(1); }"),
    ]);
    goto(&[
        ("u.h", "namespace util { int ¤clamp(int); }"),
        (
            "a.cpp",
            "namespace util { struct S { int f() { return §clamp(1); } }; }",
        ),
    ]);
    // Template parameters, also as types.
    goto(&[(
        "a.cpp",
        "template <class ¤T> struct Box { T v; template <class U> U as(§T t); };",
    )]);
    // `if` with a declaration and range `for`.
    goto(&[(
        "a.cpp",
        "struct A { int ¤x; };\nvoid f(A* q) { if (A* p = q) p->§x = 1; }",
    )]);
    goto(&[(
        "a.cpp",
        "struct A { int ¤x; }; struct B { int x; };\nvoid f() { for (const A& a : all) { a.§x; } }",
    )]);
    goto(&[("a.cpp", "void f() { auto [a, ¤b] = g(); return §b; }")]);
}

#[test]
fn cpp_rename() {
    // A class is renamed with its constructors and destructor.
    let p = Project::new(&[
        (
            "a.h",
            "class §Foo { public: Foo(); explicit Foo(int); ~Foo(); static Foo* make(); };",
        ),
        (
            "a.cpp",
            "#include \"a.h\"\nFoo::Foo() {}\nFoo::~Foo() {}\nFoo* Foo::make() { return new Foo(1); }",
        ),
    ]);
    assert_eq!(
        p.rename("Bar").unwrap(),
        [
            "class Bar { public: Bar(); explicit Bar(int); ~Bar(); static Bar* make(); };",
            "#include \"a.h\"\nBar::Bar() {}\nBar::~Bar() {}\nBar* Bar::make() { return new Bar(1); }",
        ]
    );
    // From the constructor, too.
    let p = Project::new(&[("a.cpp", "struct A { §A(); A* next; };")]);
    assert_eq!(p.rename("B").unwrap(), ["struct B { B(); B* next; };"]);
    // Unscoped enumerators are used both ways.
    let p = Project::new(&[
        ("a.h", "enum Color { §RED };"),
        ("a.cpp", "#include \"a.h\"\nColor c = RED, d = Color::RED;"),
    ]);
    assert_eq!(
        p.rename("BLUE").unwrap(),
        [
            "enum Color { BLUE };",
            "#include \"a.h\"\nColor c = BLUE, d = Color::BLUE;"
        ]
    );
    let p = Project::new(&[(
        "a.c",
        "struct P { int §x; };\n#define X(p) ((p)->y)\nint f(struct P *p) { struct P q = { .x = 1 }; return p->x + q.x; }",
    )]);
    assert_eq!(
        p.rename("w").unwrap(),
        ["struct P { int w; };\n#define X(p) ((p)->y)\nint f(struct P *p) { struct P q = { .w = 1 }; return p->w + q.w; }"]
    );
    // A label is not the variable of that name.
    let p = Project::new(&[(
        "a.c",
        "void f(void) { int §out = 0; if (out) goto out; out: g(out); }",
    )]);
    assert_eq!(
        p.rename("res").unwrap(),
        ["void f(void) { int res = 0; if (res) goto out; out: g(res); }"]
    );
    // Uncertain: `y` may belong to anything.
    let p = Project::new(&[("a.c", "struct P { int §y; };\n#define Y(p) ((p)->y)\n")]);
    assert!(p.rename("z").is_err());
}

#[test]
fn cpp_completion() {
    let p = Project::new(&[
        (
            "a.h",
            "struct B { int id; }; struct A : B { void go(); A(); };",
        ),
        ("a.cpp", "void f(A* a) { a->§ }"),
    ]);
    let mut labels = p.labels();
    labels.sort();
    assert_eq!(labels, ["A", "go", "id"]);
    let p = Project::new(&[(
        "a.cpp",
        "enum class Color { Red, Green };\nauto c = Color::§;",
    )]);
    assert_eq!(p.labels(), ["Red", "Green"]);
    let p = Project::new(&[
        ("a.c", "static int hidden_a(void); int shared_a(void);"),
        ("b.c", "int f(int alpha) { int beta = 1; § ; int gamma; }"),
    ]);
    let labels = p.labels();
    let has = |n: &str| labels.iter().any(|l| l == n);
    assert!(has("alpha") && has("beta") && has("shared_a") && has("return"));
    assert!(!has("gamma") && !has("hidden_a"));
}

#[test]
fn hover_and_signature() {
    let p = Project::new(&[(
        "a.c",
        "/* Adds. */\nstatic int add(int a, int b)\n{\n\treturn a + b;\n}\nint x = §add(1, 2);",
    )]);
    let hover = p.ask("hover", serde_json::json!({})).unwrap();
    let text = hover["contents"]["value"].as_str().unwrap();
    assert!(text.contains("static int add(int a, int b)\n") && text.contains("Adds."));
    let p = Project::new(&[(
        "a.cpp",
        "struct A { A(int width, std::map<int, int> m); };\nA* a = new A(1, §x);",
    )]);
    let answer = p.ask("signatureHelp", serde_json::json!({})).unwrap();
    assert_eq!(answer["activeParameter"], 1);
    assert_eq!(
        answer["signatures"][0]["label"],
        "A(int width, std::map<int, int> m)"
    );
}

#[test]
fn deep_nesting_and_long_lines() {
    let n = 100_000;
    for unit in [
        "(",
        "{",
        "[",
        "[](){",
        "if (x) ",
        "if (int a = 1) ",
        "a<",
        "f(",
        "struct a {",
        "namespace a {",
        "#if A\n",
        "template <",
        "for (;;) ",
        "::",
        "*",
        "x ",
        "x x(",
        "enum {",
        "[a=",
        "{.a=",
        "(*",
        "else ",
        "case ",
        "~",
        "operator",
        "#define A(",
        "x = {",
        "a::",
        "do ",
        "requires ",
        "int a[",
        "typedef struct {",
        "a b, ",
        "= ",
    ] {
        let n = n / unit.len();
        sound(Lang::Cpp, &unit.repeat(n));
        sound(Lang::C, &unit.repeat(n));
        sound(Lang::Cpp, &format!("void f() {{ {}", unit.repeat(n)));
    }
    let nested = format!("void f() {{ {}{} }}", "{".repeat(n), "}".repeat(n));
    no_errors(Lang::Cpp, &nested);
}

#[test]
fn cpp_leading_global_qualifier_refuses_partial_rename() {
    let p = Project::new(&[(
        "main.cpp",
        "int §x=1; int f(){int a[2]={1,2};auto [x,y]=a;return x+y+::x;}",
    )]);
    assert!(p.rename("renamed").is_err());
    goto(&[("main.cpp", "int x=1; int f(){return ::§x;}")]);
    goto(&[(
        "main.cpp",
        "namespace A{int x=1;} namespace B{int ¤x=2;} int f(){return B::§x;}",
    )]);
}
