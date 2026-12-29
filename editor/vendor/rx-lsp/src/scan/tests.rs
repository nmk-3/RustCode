use super::*;

fn patterns(lang: Lang, src: &str) -> Vec<(&str, bool, &str)> {
    let mut scanner = Scanner::default();
    let mut found = Vec::new();
    for line in src.lines() {
        scanner.line(lang, line, |p| {
            assert_eq!(&line[p.start..p.start + p.body.len()], p.body);
            assert_eq!(&line[p.flags_start..p.flags_start + p.flags.len()], p.flags);
            assert_eq!(p.flags_start == 0, p.flags.is_empty());
            found.push((p.body, p.escaped, p.flags))
        });
    }
    found
}

#[test]
fn js_expressions() {
    assert_eq!(patterns(JS, "const x = /[abc/g;"), [("[abc", false, "g")]);
    let src = r#"const 月 = a / b / c; x++ / 2; /* /oops/ */
            const r = /* regex */ /[/]a\/b/gi; // /oops/
            function f(){return /ok/.test(" /oops/ ")}
            const r2 = new RegExp("abc");"#;
    assert_eq!(
        patterns(JS, src),
        [
            (r"[/]a\/b", false, "gi"),
            ("ok", false, ""),
            ("abc", true, "")
        ]
    );
}

#[test]
fn rust_literals() {
    let src = r###"let q = '"'; Regex::new(r##"a"#b"##);
        let text = r#"
        Regex::new("ignored")
        "#; Regex::new("\\d");"###;
    assert_eq!(
        patterns(Rust, src),
        [(r##"a"#b"##, false, ""), (r"\\d", true, "")]
    );
}

#[test]
fn python_prefixes_and_concat() {
    let src = r#"re.match(Br'\s', s); re.search(u"猫", s)
        re.compile(r"(" r")"); re.compile(f"{var}"); # re.match("ignore")
        re.compile(r'"')"#;
    assert_eq!(
        patterns(Python, src),
        [(r"\s", false, ""), ("猫", true, ""), ("\"", false, "")]
    );
}

#[test]
fn go_java_calls() {
    assert_eq!(patterns(Go, "regexp.MustCompile(`a`)"), [("a", false, "")]);
    assert_eq!(
        patterns(Java, r#"x.matches("foo"); Pattern.compile("abc" + x);"#),
        [("foo", true, "")]
    );
}
#[test]
fn js_static_flags() {
    let src = r#"const 月 = new RegExp("猫", /* flags */ 'gi'); RegExp('x', "gg");
        RegExp("x", "g" + y); new RegExp("z", unknown); RegExp("x".slice(1));
        RegExp("ab" + x); RegExp("x", "\x67");"#;
    assert_eq!(
        patterns(JS, src),
        [
            ("猫", true, "gi"),
            ("x", true, "gg"),
            ("x", true, ""),
            ("z", true, ""),
            ("x", true, "")
        ]
    );
}

#[test]
fn js_division_and_comments() {
    let src = r#"const x = obj.return /* skip */ / n / 2;
        const y = numerator
           / denominator / 2;
        if (check(a)) /a/.test(s);
        /* test */ const r = /[/]/g; // /ignored/
        x = x / /abc/.exec(s).length;"#;
    assert_eq!(
        patterns(JS, src),
        [("a", false, ""), ("[/]", false, "g"), ("abc", false, "")]
    );
}

#[test]
fn calls_after_multiline_comments() {
    let rust = r#"/* /* nested */ Regex::new("ignored");
            */ Regex::new( // pattern
                /* first */ r"abc",
            );"#;
    assert_eq!(patterns(Rust, rust), [("abc", false, "")]);
    assert_eq!(patterns(JS, "RegExp(\n  'a', 'g')"), [("a", true, "g")]);
    assert_eq!(
        patterns(Python, "re.compile(\n # comment\n r'abc')"),
        [("abc", false, "")]
    );
    assert_eq!(
        patterns(Go, r#"if c=='"' { regexp.MustCompile("(") }"#),
        [("(", true, "")]
    );
}

#[test]
fn java_text_and_replacement() {
    let java = r#"String s = """
            Pattern.compile("(")
            """;
            Pattern.compile("(", Pattern.LITERAL | Pattern.CASE_INSENSITIVE);
            matcher.replaceFirst("("); matcher.replaceAll("("); s.replaceAll("ok", "x");
            "#;
    assert_eq!(patterns(Java, java), [("ok", true, "")]);
}

#[test]
fn explicit_modes() {
    for (lang, src, expected) in [
        (Python, r#"re.compile("x",re.X | re.I)"#, true),
        (Python, r#"re.search("x", "re.X")"#, false),
        (Python, r#"re.search("x", text, flags=re.VERBOSE)"#, true),
        (Java, r#"Pattern.compile("x",Pattern.COMMENTS)"#, true),
    ] {
        let mut result = None;
        Scanner::default().line(lang, src, |p| result = Some(p.verbose));
        assert_eq!(result, Some(expected));
    }
}
#[test]
fn c_extended_posix() {
    let src = r#"regcomp(&r, "a(", REG_EXTENDED | REG_ICASE);
        regcomp(&r,"(",0); // valid BRE
        regcomp(&r,dynamic,REG_EXTENDED);
        /* regcomp(&r,"ignored",REG_EXTENDED); */"#;
    assert_eq!(patterns(C, src), [("a(", true, ""), ("(", true, "")])
}

#[test]
fn cpp_declarations() {
    let src = r#"std::regex r(R"(\d+[)");
        std::regex other{"("}; auto value=std::regex("ok");
        const char* s="std::regex(\"ignored\")";
        std::regex var("a" + expr); // std::regex("x")"#;
    assert_eq!(
        patterns(Cpp, src),
        [(r"\d+[", false, ""), ("(", true, ""), ("ok", true, "")]
    );
}

#[test]
fn csharp_verbatim_and_second_argument() {
    let src = r#"new Regex(@"^\d+$");
    Regex.IsMatch(get(a,b), @"(""x""");
    Regex.Replace("str,", "(", "replacement");
    Regex.Match("(", variable); Regex.IsMatch(x, $"prefix{user}");
    // new Regex("ignored")"#;
    assert_eq!(
        patterns(CSharp, src),
        [
            (r"^\d+$", false, ""),
            (r#"(""x"""#, false, ""),
            ("(", true, "")
        ]
    );
}

#[test]
fn php_delimiters() {
    let src = r##"preg_match('/日本語\//iu', $s);
    preg_replace('{a{1,4}}x', '(', $s);
    preg_split("#(#i", $s); preg_grep('/[/', $s);
    preg_match("/$pattern/", $s); preg_replace('~x~' . $flag, '', $s);
    # preg_match('/ignored/', $s)"##;
    assert_eq!(
        patterns(Php, src),
        [
            (r"日本語\/", false, "iu"),
            ("a{1,4}", false, "x"),
            ("(", true, "i"),
            ("[", false, "")
        ]
    );
}

#[test]
fn ruby_literals_and_constructor() {
    let src = r#"x = /foo\/bar/ix; if s =~ /[/m
    Regexp.new('('); Regexp.compile("x")
    x = a / b / c; # /ignored/
    interpolated = /#{source}/"#;
    assert_eq!(
        patterns(Ruby, src),
        [
            (r"foo\/bar", false, "ix"),
            ("[", false, "m"),
            ("(", false, ""),
            ("x", true, "")
        ]
    );
}

#[test]
fn swift_patterns() {
    let src = r##"let pattern = try NSRegularExpression(pattern: #"(\d+"#, options: [])
    let r = try Regex("[")
    let s = #/a/b/#
    let t = /x+/
    let y = a / b / c; // /ignored/
    let z=try Regex("\(source)")"##;
    assert_eq!(
        patterns(Swift, src),
        [
            (r"(\d+", false, ""),
            ("[", true, ""),
            ("a/b", false, ""),
            ("x+", false, "")
        ]
    )
}

#[test]
fn kotlin_regex_and_extension() {
    let src = r#"val a=Regex("""\d+"""); val b="(".toRegex()
    val d=Regex("["); val c=Regex("(", RegexOption.LITERAL)
    val ignored=Regex("$prefix("); val plain="abc"; // "x".toRegex()"#;
    assert_eq!(
        patterns(Kotlin, src),
        [(r"\d+", false, ""), ("(", true, ""), ("[", true, "")]
    )
}

#[test]
fn bash_static_expressions() {
    let src = r#"if [[ "$s" =~ ^[[:digit:]]+$ ]]; then
    [[ x =~ a\ b( ]] || [[ x =~ $re ]]
    [[ x =~ "(" ]]
    echo '[[ x =~ ignored ]]' # [[ x =~ ignored ]]"#;
    assert_eq!(
        patterns(Bash, src),
        [("^[[:digit:]]+$", false, ""), (r"a\ b(", false, "")]
    )
}

#[test]
fn bash_groups_may_contain_blanks() {
    let src = r#"[[ x =~ ^(a b|(c d))+$ && y =~ (\) e) ]]
    [[ x =~ ( ]] || [[ y =~ ok ]]
    [[ x =~ "a (b" || y =~ [z ]]
    [[ x =~ ($(cmd "a b") c) || y =~ $(cmd "( d") || z =~ last ]]"#;
    assert_eq!(
        patterns(Bash, src),
        [
            ("^(a b|(c d))+$", false, ""),
            (r"(\) e)", false, ""),
            ("(", false, ""),
            ("ok", false, ""),
            ("[z", false, ""),
            ("last", false, "")
        ]
    )
}

#[test]
fn bash_operand_ends_with_its_condition() {
    let src = r#"[[ ($x =~ (a b)) ]] || [[ ( a == b || ($x =~ ab) ) ]]
    v=$([[ $a =~ ^(foo ]] && echo 1)
    case $1 in a) [[ $y =~ (a ]] ;; b) echo ;; esac
    [[ x =~ a) ]]
    [[ x =~ (a || y =~ (b"#;
    assert_eq!(
        patterns(Bash, src),
        [
            ("(a b)", false, ""),
            ("ab", false, ""),
            ("^(foo", false, ""),
            ("(a", false, ""),
            ("a)", false, ""),
            ("(a", false, ""),
            ("(b", false, "")
        ]
    );
    // One failed search per line, or this takes minutes.
    let line = format!("[[ {}", "x =~ (a ".repeat(100_000));
    assert_eq!(patterns(Bash, &line).len(), 100_000);
}

#[test]
fn shebang_is_not_a_regex() {
    for lang in [JS, Jsx, Swift] {
        for line in [
            "#!/usr/bin/env node",
            "#!/usr/bin/env -S npx tsx",
            "\u{feff}#!/usr/bin/env node",
        ] {
            assert_eq!(
                patterns(lang, &format!("{line}\nlet r = /ok/")),
                [("ok", false, "")],
                "{lang:?} {line}"
            );
        }
    }
}

#[test]
fn lua_function_and_method_calls() {
    let src = r#"string.match("subject","%d+"); text:match('%(')
    string.find(text,'(',1,true); text:find("abc")
    string.gsub(text, '(', 'x'); string.gmatch(text,[[%w+]])
    -- string.find(text,"ignored")
    text:match("(" --[[ c ]] .. suffix); text:match("%a" --[=[ c ]] ]=])
    --[[ text:match('ignored') ]]
    text:match(name); string.match('(', prefix..suffix)"#;
    assert_eq!(
        patterns(Lua, src),
        [
            ("%d+", true, ""),
            ("%(", true, ""),
            ("abc", true, ""),
            ("(", true, ""),
            ("%w+", false, ""),
            ("%a", true, "")
        ]
    );
}

#[test]
fn editor_aliases() {
    for (id, lang) in [
        ("shellscript", Bash),
        ("C++", Cpp),
        ("csharp", CSharp),
        ("C#", CSharp),
        ("tsx", Jsx),
        ("jsx", Jsx),
        ("jsonc", Json),
        ("html", Html),
        ("css", Css),
    ] {
        assert_eq!(Lang::parse(id), Some(lang));
    }
}

#[test]
fn dialect_markers() {
    for (lang, src, want) in [
        (C, r#"regcomp(&r, "(", 0)"#, Flavor::PosixBre),
        (
            C,
            r#"regcomp(&r,"(",REG_ICASE | REG_EXTENDED)"#,
            Flavor::PosixEre,
        ),
        (
            Cpp,
            r#"std::regex r("(", std::regex_constants::basic)"#,
            Flavor::PosixBre,
        ),
        (
            Cpp,
            r#"std::regex r("(",std::regex::extended)"#,
            Flavor::PosixEre,
        ),
        (Php, "preg_match('/abc', $s)", Flavor::MissingDelimiter),
        (Php, "preg_match('abc', $s)", Flavor::MissingDelimiter),
        (Php, "preg_match('/a/', $s)", Flavor::SingleQuoted),
        (Ruby, "Regexp.new('x')", Flavor::SingleQuoted),
    ] {
        let mut got = None;
        Scanner::default().line(lang, src, |p| got = Some(p.flavor));
        assert_eq!(got, Some(want), "{src}");
    }
}

#[test]
fn named_and_escaped_patterns() {
    assert_eq!(
        patterns(
            Swift,
            r##"Regex(#"\("#); NSRegularExpression(pattern:"\\("); Regex("\(user)")"##
        ),
        [(r"\(", false, ""), (r"\\(", true, "")]
    );
    assert_eq!(
        patterns(Ruby, r"r=%r{a{1,5}}im; x=%r!(!"),
        [("a{1,5}", false, "im"), ("(", false, "")]
    );
    assert_eq!(
        patterns(Php, r"PREG_MATCH(pattern: '/a\\/b/i', subject: $s);"),
        [(r"a\\/b", true, "i")]
    );
    assert_eq!(
        patterns(Cpp, r#"std::regex re(R"abc(()abc"); std::wregex(L"(");"#),
        [("(", false, ""), ("(", true, "")]
    );
    assert_eq!(
        patterns(
            CSharp,
            r#"Regex.IsMatch(Regex.Replace(s,"foo","("),@"("); Regex.Match(pattern: @"(",input:s);"#
        ),
        [("foo", true, ""), ("(", false, ""), ("(", false, "")]
    );
    assert_eq!(
        patterns(Lua, r#"string.match([[s]], [=[(]=])"#),
        [("(", false, "")]
    );
}

#[test]
fn split_and_verbose() {
    assert_eq!(
        patterns(Java, r#"Pattern.compile("foo").split("("); s.split("x");"#),
        [("foo", true, ""), ("x", true, "")]
    );
    let mut mode = false;
    Scanner::default().line(
        Python,
        r#"re.compile("abc # [", flags=(re.VERBOSE|re.I))"#,
        |p| mode = p.verbose,
    );
    assert!(mode)
}

#[test]
fn multiline_documents_end_at_their_own_delimiter() {
    for (lang, text) in [
        (
            Cpp,
            "R\"doc(\nstd::regex re(\"(\");\n)doc\"; std::regex re(\"ok\");",
        ),
        (
            Php,
            "$doc=<<<'TXT'\npreg_match('/(/', $s);\nTXT;\npreg_match('/ok/', $s);",
        ),
        (
            Lua,
            "--[=[\ns:match('(')\n]=]\nlocal s=[==[\ns:match('(')\n]==]; s:match('ok')",
        ),
        (
            CSharp,
            "var doc=@\"\nRegex.Match(s, \"\"(\"\")\n\"; new Regex(\"ok\");",
        ),
    ] {
        let all = patterns(lang, text);
        assert_eq!(all.len(), 1, "{lang:?}");
        assert_eq!(all[0].0, "ok");
    }
}

#[test]
fn wrapped_options() {
    for (lang, text) in [
        (
            Kotlin,
            r#"Regex("(", setOf(RegexOption.LITERAL)); "(".toRegex(RegexOption.LITERAL)"#,
        ),
        (
            Java,
            r#"Pattern.compile("(", (Pattern.LITERAL | Pattern.CASE_INSENSITIVE))"#,
        ),
        (
            Lua,
            r#"s:find("(", getpos(1,2), true); string.find(s, "(", f(), true -- plain"#,
        ),
    ] {
        assert!(patterns(lang, text).is_empty(), "{lang:?}");
    }
    for (lang, text) in [
        (Java, r#"Pattern.compile("(", (Pattern.COMMENTS))"#),
        (Kotlin, r#""(".toRegex(setOf(RegexOption.COMMENTS))"#),
        (
            CSharp,
            r#"Regex.Match(s, "(", (RegexOptions.IgnorePatternWhitespace | RegexOptions.Multiline))"#,
        ),
    ] {
        let mut verbose = false;
        Scanner::default().line(lang, text, |p| verbose = p.verbose);
        assert!(verbose, "{lang:?}");
    }
    let mut flavor = Flavor::Default;
    Scanner::default().line(
        Cpp,
        r#"std::regex re("(", (std::regex::basic | std::regex::icase));"#,
        |p| flavor = p.flavor,
    );
    assert_eq!(flavor, Flavor::PosixBre);
}

#[test]
fn static_template_and_triple_quotes() {
    assert_eq!(
        patterns(
            Python,
            r#"re.compile(pattern=r'''('''); re.match("""x""",s)"#
        ),
        [("(", false, ""), ("x", true, "")]
    );
    assert_eq!(
        patterns(
            JS,
            r#"RegExp(`x`,"gi"); RegExp(String.raw`\(`); RegExp(`${user}`);"#
        ),
        [("x", true, "gi"), (r"\(", false, "")]
    );
    assert_eq!(
        patterns(Rust, r#"let ch='\"'; Regex::new("(");"#),
        [("(", true, "")]
    );
}

#[test]
fn jsx_text_and_embedded_code() {
    let src = r#"const Help = () => <>
        <code>/api/v1/users</code>
        <a href="/docs/start">/docs/start</a>
        <p>{foo / bar / baz}</p>
        <Foo expr={/(/.test(x)} />
        {items.map(item => <code>{/ab/.test(item) ? 'x' : '/y/'}</code>)}
    </>;
    const check = <T,>(x: T) => /ok/.test(String(x));"#;
    assert_eq!(
        patterns(Jsx, src),
        [("(", false, ""), ("ab", false, ""), ("ok", false, "")]
    );
}

#[test]
fn tsx_generic_component_does_not_swallow_following_code() {
    let src = r#"const X = () => <Table<Array<Row>> test={/ok/} />;
    const after = /later/;
    const check = <T = string,>(x: T) => /test/.test(String(x));"#;
    assert_eq!(
        patterns(Jsx, src),
        [("ok", false, ""), ("later", false, ""), ("test", false, "")]
    );
}
