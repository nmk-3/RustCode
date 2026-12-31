use super::*;

fn patterns(lang: Lang, src: &str) -> Vec<(&str, bool, &str)> {
    let mut scanner = Scanner::default();
    let mut found = Vec::new();
    let mut offset = 0;
    for chunk in src.split_inclusive('\n') {
        let line = chunk.trim_end_matches(['\r', '\n']);
        scanner.line_with_following(lang, line, &src[offset + line.len()..], |p| {
            assert_eq!(&line[p.start..p.start + p.body.len()], p.body);
            assert_eq!(&line[p.flags_start..p.flags_start + p.flags.len()], p.flags);
            assert_eq!(p.flags_start == 0, p.flags.is_empty());
            found.push((p.body, p.escaped, p.flags))
        });
        offset += chunk.len();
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
fn ruby_slash_char_and_plain_percent_literals_are_not_regexes() {
    // These spellings are valid Ruby (including the first two real
    // standard-library shapes). Neither slash characters nor path arrays
    // should produce regex diagnostics or regex hover candidates.
    let src = r#"url.start_with?(?/.freeze) ? url : ?/ + url
ENV_PATHS = %w[/usr/bin/env /bin/env].freeze
letters = %i[/usr/bin /bin/env]
raw = %q{/[ prose}
symbol = %s[/usr/bin /bin/env]
words = %W[/usr/bin /bin/env]
text = %Q[/usr/bin /bin/env]
nested = %w[a [b /foo/bar] /baz]
escaped = %w[a \] /foo/bar]
one = %w|/foo /bar|
x = ?/; real = /[/
y = %w[/foo /bar]; real = /(/m"#;
    assert_eq!(patterns(Ruby, src), [("[", false, ""), ("(", false, "m")]);
}

#[test]
fn ruby_ambiguous_operators_do_not_hide_actual_slash_regex() {
    // Native Ruby parses both of the following as ordinary operator
    // expressions with a genuine invalid regex. They are not char or
    // percent literals at these positions.
    for (src, body) in [
        ("x = true ?/[/ : nil", "["),
        ("x = true ? /[/ : nil", "["),
        ("x = a%w[(/(/)]", "("),
        ("x = a % w[(/(/)]", "("),
    ] {
        assert_eq!(patterns(Ruby, src), [(body, false, "")], "{src}");
    }
}

#[test]
fn ruby_percent_probe_budget_and_unicode_boundaries() {
    let mut budget = 5;
    // The probe stops before the closing delimiter, including when its
    // cutoff would bisect a UTF-8 scalar. No suffix is hidden as a result.
    assert_eq!(
        literal::ruby_nonregex_literal("x = ", "%w[界語 /path]", &mut budget),
        None
    );
    assert!(budget < 4);
    let mut budget = 24;
    let src = "%w[/a /b]";
    assert_eq!(
        literal::ruby_nonregex_literal("x = ", src, &mut budget),
        Some(src.len())
    );
    assert_eq!(budget, 24 - (src.len() - 2));
    assert_eq!(
        literal::ruby_nonregex_literal("x = a", "%w[(/[/)]", &mut budget),
        None
    );
    assert_eq!(
        literal::ruby_nonregex_literal("x = ", "%Q[#{call()} /a]", &mut budget),
        None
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
fn bash_exact_heredoc_prose_preserves_following_real_conditions() {
    for header in ["cat <<'EOF'", "cat <<\"EOF\"", "cat <<EOF", "cat << EOF"] {
        let src = format!("prefix=ok\n{header}\n[[ x =~ [prose ]]\nEOF\n[[ x =~ [actual ]]\n");
        assert_eq!(patterns(Bash, &src), [("[actual", false, "")], "{src}");
    }
    let src = "cat <<-'ONE' <<\"TWO\"\n\t[[ x =~ [prose ]]\n\tONE\n[[ y =~ [more ]]\nTWO\n[[ x =~ [actual ]]\n";
    assert_eq!(patterns(Bash, src), [("[actual", false, "")]);
    assert!(patterns(Bash, "cat <<'EOF'\n[[ x =~ [prose ]]\nEOF").is_empty());
    assert!(patterns(Bash, "cat <<'EOF' # data\n[[ x =~ [prose ]]\nEOF\n").is_empty());
}

#[test]
fn bash_heredoc_refuses_unproven_headers_bodies_and_bounds() {
    for src in [
        "cat <<'EOF'\n[[ x =~ [prose ]]\n",
        "cat <<-EOF\n[[ x =~ [prose ]]\n  EOF\n",
        "cat <<EOF\n$variable\n[[ x =~ [prose ]]\nEOF\n",
        "cat <<EOF\nexample \\\n[[ x =~ [prose ]]\nEOF\n",
        "cat <<EOF\n`example`\n[[ x =~ [prose ]]\nEOF\n",
        "cat <<'EOF' <<'TWO'\n[[ x =~ [prose ]]\nEOF\n",
        "cat arg <<'EOF'\n[[ x =~ [prose ]]\nEOF\n",
        "cat <<'EO'F\n[[ x =~ [prose ]]\nEOF\n",
        "cat <<'EOF'\r\n[[ x =~ [prose ]]\r\nEOF\r\n",
        "printf '%s' '\ncat <<EOF\n'\n[[ x =~ [prose ]]\nEOF\n",
    ] {
        assert_eq!(patterns(Bash, src), [("[prose", false, "")], "{src}");
    }
    let near = format!(
        "cat <<'EOF'\n[[ x =~ [prose ]]\n{}EOF\n",
        "\n".repeat(BASH_HEREDOC_LOOKAHEAD_LINES - 2)
    );
    assert!(patterns(Bash, &near).is_empty());
    let over = format!(
        "cat <<'EOF'\n[[ x =~ [prose ]]\n{}EOF\n",
        "\n".repeat(BASH_HEREDOC_LOOKAHEAD_LINES - 1)
    );
    assert_eq!(patterns(Bash, &over), [("[prose", false, "")]);
    let long = format!(
        "cat <<'EOF'\n[[ x =~ [prose ]]\n{}\nEOF\n",
        "a".repeat(128 * 1024)
    );
    assert_eq!(patterns(Bash, &long), [("[prose", false, "")]);
    let many = format!(
        "cat {}\n[[ x =~ [prose ]]\n{}",
        "<<'EOF' ".repeat(9),
        "EOF\n".repeat(9)
    );
    assert_eq!(patterns(Bash, &many), [("[prose", false, "")]);
}

#[test]
fn bash_plain_command_arguments_are_not_regex_conditions() {
    for src in [
        "echo [[ x =~ [prose ]]",
        "  echo then [[ x =~ [prose ]]",
        "printf '%s\\n' [[ x =~ [prose ]]",
        "name=ok\nprintf '%s' 'ordinary;literal' [[ x =~ [prose ]]",
    ] {
        assert!(patterns(Bash, src).is_empty(), "{src}");
    }
    for delimiter in [";", "&&", "||", "|"] {
        let src = format!("echo [[ x =~ [prose ]] {delimiter} [[ x =~ [actual ]]");
        assert_eq!(patterns(Bash, &src), [("[actual", false, "")], "{src}");
    }
    let near = format!("echo {} [[ x =~ [prose ]]", "a".repeat(250));
    let over = format!("echo {} [[ x =~ [prose ]]", "a".repeat(251));
    assert!(patterns(Bash, &near).is_empty());
    assert_eq!(patterns(Bash, &over), [("[prose", false, "")]);
}

#[test]
fn bash_argument_proof_does_not_hide_real_conditions_or_guess_context() {
    for src in [
        "if [[ x =~ [actual ]]; then :; fi",
        "while [[ x =~ [actual ]]; do :; done",
        "if true; then :; elif [[ x =~ [actual ]]; then :; fi",
        "echo foo; [[ x =~ [actual ]]",
        "echo foo && [[ x =~ [actual ]]",
        "echo foo || [[ x =~ [actual ]]",
        "echo foo | [[ x =~ [actual ]]",
        "(:; [[ x =~ [actual ]])",
        "f() { [[ x =~ [actual ]]; }; f",
        "value=$([[ x =~ [actual ]]; printf x)",
    ] {
        assert_eq!(patterns(Bash, src), [("[actual", false, "")], "{src}");
    }
    for src in [
        "echo $value [[ x =~ [prose ]]",
        "printf \"$fmt\" [[ x =~ [prose ]]",
        "other [[ x =~ [prose ]]",
        "echo [word] [[ x =~ [prose ]]",
        "name=$value\necho [[ x =~ [prose ]]",
        "echo [[ x =~ [ignored ]]\necho [[ x =~ [prose ]]",
    ] {
        assert_eq!(patterns(Bash, src), [("[prose", false, "")], "{src}");
    }
}

#[test]
fn bash_proven_multiline_quoted_prose_and_exact_condition_resume() {
    for src in [
        "printf '%s' 'example\necho [[ x =~ [prose ]]\n'",
        "printf '%s' 'example\n[[ x =~ [prose ]]\n'\n",
        "printf '%s' \"example\n[[ x =~ [prose ]]\n\"\n",
        "echo 'example\n$literal `literal` \\\n[[ x =~ [prose ]]\n'",
        "echo 'example\n[[ x =~ [prose ]]\n' # comment\n",
        "cat <<'EOF'\n[[ x =~ [heredoc ]]\nEOF\nprint=ok\necho 'example\n[[ x =~ [prose ]]\n'\n",
    ] {
        assert!(patterns(Bash, src).is_empty(), "{src}");
    }
    for (quote, delimiter) in [("'", ";"), ("'", "&&"), ("\"", ";"), ("\"", "&&")] {
        let src = format!("printf '%s' {quote}example\n[[ x =~ [prose ]]\n🌱終わり{quote}{delimiter} [[ x =~ [actual ]]\n");
        assert_eq!(patterns(Bash, &src), [("[actual", false, "")], "{src}");
    }
    let src = "echo 'prose\n[[ x =~ [ignored ]]\n' ; [[ $name =~ ^x+$ ]] # comment\n";
    assert_eq!(patterns(Bash, src), [("^x+$", false, "")]);
    let src = "echo 'prose\n[[ x =~ [ignored ]]\n'\n[[ x =~ [actual ]]\n";
    assert_eq!(patterns(Bash, src), [("[actual", false, "")]);
}

#[test]
fn bash_multiline_prose_refuses_unproven_closers_contexts_and_suffixes() {
    for src in [
        "echo 'prose\n[[ x =~ [prose ]]\n",
        "echo 'prose\n[[ x =~ [prose ]]\n' ; echo other\n",
        "echo 'prose\n[[ x =~ [prose ]]\n' ; [[ x =~ [actual ]] ; echo other\n",
        "echo 'prose\n[[ x =~ [prose ]]\n' || [[ x =~ [actual ]]\n",
        "echo 'prose\n[[ x =~ [prose ]]\n' ; [[ x =~ $pattern ]]\n",
        "echo 'prose\n[[ x =~ [prose ]]\n' ; [[ \"$x\" =~ [actual ]]\n",
        "echo \"$value\n[[ x =~ [prose ]]\n\"\n",
        "echo \"prose\n$value\n[[ x =~ [prose ]]\n\"\n",
        "echo \"prose\n`literal`\n[[ x =~ [prose ]]\n\"\n",
        "echo \"prose\nline \\\n[[ x =~ [prose ]]\n\"\n",
        "other 'prose\n[[ x =~ [prose ]]\n'\n",
        "echo $value 'prose\n[[ x =~ [prose ]]\n'\n",
        "name=$value\necho 'prose\n[[ x =~ [prose ]]\n'\n",
        "echo 'prose\r\n[[ x =~ [prose ]]\r\n'\r\n",
        "echo # 'fake\n[[ x =~ [prose ]]\n'\n",
    ] {
        assert_eq!(patterns(Bash, src), [("[prose", false, "")], "{src}");
    }
    let near = format!(
        "echo 'prose\n[[ x =~ [prose ]]\n{}'\n",
        "\n".repeat(BASH_HEREDOC_LOOKAHEAD_LINES - 2)
    );
    assert!(patterns(Bash, &near).is_empty());
    let over = format!(
        "echo 'prose\n[[ x =~ [prose ]]\n{}'\n",
        "\n".repeat(BASH_HEREDOC_LOOKAHEAD_LINES - 1)
    );
    assert_eq!(patterns(Bash, &over), [("[prose", false, "")]);
    let long = format!(
        "echo 'prose\n[[ x =~ [prose ]]\n{}\n'\n",
        "a".repeat(128 * 1024)
    );
    assert_eq!(patterns(Bash, &long), [("[prose", false, "")]);
    let prefix_over = format!("echo {} 'prose\n[[ x =~ [prose ]]\n'\n", "a".repeat(251));
    assert_eq!(patterns(Bash, &prefix_over), [("[prose", false, "")]);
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

#[test]
fn ruby_heredoc_bodies_are_not_regex_literals() {
    let src = r#"
text = <<~EOS
  /[bundler.io/
  Regexp.new('[')
  EOS_suffix
  /[still prose/
  EOS
actual = /[/
text = <<'TAG'
  TAG
  /[still prose/
TAG
another = /ok/
text = <<- "spaced shift"
real = /outside/
text = <<-"WITH SPACE"
  /[not a regex/
  WITH SPACE
next_value = Regexp.new("[")
"#;
    assert_eq!(
        patterns(Ruby, src),
        [
            ("[", false, ""),
            ("ok", false, ""),
            ("outside", false, ""),
            ("[", true, ""),
        ]
    );
}

#[test]
fn ruby_heredocs_queue_multiple_headers_and_keep_header_regex() {
    let src = r#"
items = [<<~FIRST, <<-'SECOND', /header/, <<`THIRD`]
  /[prose one/
  FIRST
  /[prose two/
  SECOND
/[prose three/
THIRD
tail = %r{real}
emit <<END
/[prose/
END
Regexp.compile('ok')
"#;
    assert_eq!(
        patterns(Ruby, src),
        [
            ("header", false, ""),
            ("real", false, ""),
            ("ok", false, ""),
        ]
    );
}

#[test]
fn ruby_heredoc_does_not_hide_normal_shifts_or_append() {
    let src = r#"
a = n << 2
b = n<<name
list << "text"
# <<~END
text = "<<~END"
real = /real/
"#;
    assert_eq!(patterns(Ruby, src), [("real", false, "")]);
}

#[test]
fn ruby_heredoc_state_is_bounded_and_keeps_unclosed_prose_opaque() {
    let long = "X".repeat(65);
    let src = format!("text = <<~{long}\n/[prose/\n");
    assert!(patterns(Ruby, &src).is_empty());
    assert!(patterns(Ruby, "text = <<~NO_END\n/[prose/\n").is_empty());
}

#[test]
fn ruby_heredoc_evidence_preserves_ambiguous_append_regex() {
    for source in [
        "CONST=1\nlist=[]\nlist <<CONST\nreal = /[/\n",
        "list=[]\nlist <<\"text\"\nreal = /[/\n",
        "list=[]\nvalue=1\nlist <<-value\nreal = /[/\n",
    ] {
        assert_eq!(patterns(Ruby, source), [("[", false, "")], "{source}");
    }
    assert_eq!(
        patterns(Ruby, "emit <<label\n/[prose/\nlabel\nreal = /[/\n"),
        [("[", false, "")]
    );
}

#[test]
fn ruby_heredoc_evidence_handles_long_and_many_markers() {
    let long = "X".repeat(65);
    let source = format!("text = <<~{long}\n/[prose/\n{long}\nreal = /[/\n");
    assert_eq!(patterns(Ruby, &source), [("[", false, "")]);
    let src = concat!(
        "items = [<<A, <<B, <<C, <<D, <<E]\n",
        "/[prose/\nA\n/[prose/\nB\n/[prose/\nC\n",
        "/[prose/\nD\n/[prose/\nE\nactual = /[/\n",
    );
    assert_eq!(patterns(Ruby, src), [("[", false, "")]);
}

#[test]
fn ruby_heredoc_unsupported_evidence_never_masks_remainder() {
    let text = format!("emit <<END\n{}\nEND\nreal = /[/\n", "x".repeat(4096));
    assert_eq!(patterns(Ruby, &text), [("[", false, "")]);
    let text = format!(
        "text = <<~END\n{}END\nreal = /[/\n",
        "blank\n".repeat(RUBY_HEREDOC_LOOKAHEAD_LINES + 1),
    );
    assert_eq!(patterns(Ruby, &text), [("[", false, "")]);
}
