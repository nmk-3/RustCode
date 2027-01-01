#[path = "scan/extra.rs"]
mod extra;
mod jsx;
#[path = "scan/literal.rs"]
mod literal;
pub(crate) use extra::BASH_HEREDOC_LOOKAHEAD_LINES;
pub(crate) use literal::RUBY_HEREDOC_LOOKAHEAD_LINES;
use literal::{Block, Token};
use Lang::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lang {
    Rust,
    JS,
    Jsx,
    Python,
    Go,
    Java,
    C,
    Cpp,
    CSharp,
    Php,
    Ruby,
    Swift,
    Kotlin,
    Bash,
    Lua,
    Html,
    Css,
    Json,
    Regex,
}

impl Lang {
    pub fn parse(id: &str) -> Option<Self> {
        Some(match id.to_ascii_lowercase().as_str() {
            "rust" => Rust,
            "javascript" | "typescript" | "js" | "ts" => JS,
            "javascriptreact" | "typescriptreact" | "jsx" | "tsx" | "javascript.jsx"
            | "typescript.tsx" => Jsx,
            "c" | "c-header" => C,
            "cpp" | "c++" | "cxx" | "cpp-header" => Cpp,
            "csharp" | "cs" | "c#" => CSharp,
            "php" | "php-script" => Php,
            "ruby" | "rb" => Ruby,
            "swift" => Swift,
            "kotlin" | "kt" | "kts" => Kotlin,
            "bash" | "shellscript" | "shell" | "sh" => Bash,
            "lua" => Lua,
            "html" | "htm" => Html,
            "css" => Css,
            "json" | "jsonc" | "json5" => Json,
            "python" => Python,
            "go" => Go,
            "java" => Java,
            "regex" | "regexp" => Regex,
            _ => return None,
        })
    }
    fn calls(self) -> &'static [&'static str] {
        match self {
            Rust => &["Regex::new"],
            JS => &["RegExp"],
            Python => &[
                "re.compile",
                "re.match",
                "re.search",
                "re.fullmatch",
                "re.findall",
                "re.finditer",
                "re.split",
                "re.sub",
                "re.subn",
            ],
            Go => &[
                "regexp.Compile",
                "regexp.MustCompile",
                "regexp.Match",
                "regexp.MatchString",
                "regexp.MatchReader",
            ],
            Java => &[
                "Pattern.compile",
                "Pattern.matches",
                ".matches",
                ".replaceAll",
                ".replaceFirst",
                ".split",
            ],
            C => &["regcomp"],
            Cpp => &["std::regex", "std::wregex", "regex", "wregex", "regcomp"],
            CSharp => &[
                "Regex",
                "GeneratedRegex",
                "Regex.IsMatch",
                "Regex.Match",
                "Regex.Matches",
                "Regex.Replace",
                "Regex.Split",
                "Regex.Count",
                "Regex.EnumerateMatches",
            ],
            Php => &[
                "preg_match",
                "preg_match_all",
                "preg_replace",
                "preg_replace_callback",
                "preg_split",
                "preg_grep",
                "preg_filter",
            ],
            Ruby => &["Regexp.new", "Regexp.compile"],
            Swift => &["Regex", "NSRegularExpression"],
            Kotlin => &["Regex"],
            Lua => &[
                "string.match",
                "string.find",
                "string.gmatch",
                "string.gsub",
                ":match",
                ":find",
                ":gmatch",
                ":gsub",
            ],
            Bash | Regex | Html | Css | Json | Jsx => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Default,
    PosixBre,
    PosixEre,
    MissingDelimiter,
    SingleQuoted,
    /// Lua's find, where a later argument can turn off pattern syntax.
    LuaFind,
}

pub struct Pattern<'a> {
    pub flavor: Flavor,
    pub start: usize,
    pub body: &'a str,
    pub escaped: bool,
    pub verbose: bool,
    pub flags: &'a str,
    /// Byte column in the source line. Zero if there are no flags.
    pub flags_start: usize,
}

// When a literal is the final token on a line the following line may turn
// it into a concatenation, or supply an option disabling regex syntax.
// All dialects except Python use one following line. Python implicit string
// concatenation permits intervening comment/blank lines inside calls.
// Document's incremental scanner rewinds across the same bounded window.
pub(crate) const PYTHON_REGEX_LOOKAHEAD_LINES: usize = 8;
const PYTHON_REGEX_LOOKAHEAD_BYTES: usize = 4096;

fn python_regex_following(mut tail: &str) -> Option<&str> {
    let original_len = tail.len();
    for _ in 0..PYTHON_REGEX_LOOKAHEAD_LINES {
        tail = tail
            .strip_prefix("\r\n")
            .or_else(|| tail.strip_prefix(['\n', '\r']))?;
        let used = original_len - tail.len();
        let remaining = PYTHON_REGEX_LOOKAHEAD_BYTES.checked_sub(used)?;
        // Measure a complete physical line without traversing an unbounded
        // suffix. An ambiguous budget exhaustion suppresses diagnostics.
        let bytes = tail.as_bytes();
        let limit = bytes.len().min(remaining);
        let n = bytes[..limit]
            .iter()
            .position(|&b| matches!(b, b'\r' | b'\n'));
        let n = match n {
            Some(n) => n,
            None if bytes.len() <= remaining => bytes.len(),
            None => return None,
        };
        let line = tail.get(..n)?.trim_start();
        if !line.is_empty() && !line.starts_with('#') {
            return Some(line);
        }
        if n == tail.len() {
            return Some("");
        }
        tail = tail.get(n..)?;
    }
    None
}

impl Pattern<'_> {
    pub fn confirmed(&mut self, lang: Lang, line: &str, following: &str) -> bool {
        if !matches!(
            lang,
            Python | Java | JS | Kotlin | CSharp | Php | Cpp | Lua | Swift | Ruby
        ) || self.start == 0
            || following.is_empty()
        {
            return true;
        }
        let Some(tail) = self.after_literal(lang, line) else {
            return true;
        };
        // True if nothing but a comment follows on the line.
        let blank = |s: &str| {
            s.is_empty()
                || match lang {
                    Python | Ruby => s.starts_with('#'),
                    Lua => s.starts_with("--"),
                    Php => s.starts_with("//") || s.starts_with('#'),
                    _ => s.starts_with("//"),
                }
        };
        let mut after = skip_trivia(lang, tail);
        let comma = after.is_ok_and(|s| s.starts_with(','));
        if let (true, Ok(s)) = (comma, after) {
            after = skip_trivia(lang, &s[1..]);
        }
        if after.is_ok_and(|s| !blank(s)) {
            return true;
        }
        let mut next = if lang == Python {
            let Some(next) = python_regex_following(following) else {
                return false;
            };
            next
        } else {
            following
                .strip_prefix("\r\n")
                .or_else(|| following.strip_prefix(['\n', '\r']))
                .unwrap_or(following)
                .split(['\n', '\r'])
                .next()
                .unwrap_or_default()
        };
        if let Err(comment) = after {
            // Resume after a block comment left open on the first line.
            let Some(tail) = comment.end(next) else {
                return true;
            };
            next = tail;
        }
        let next = skip_trivia(lang, next).unwrap_or_default();
        // Only the end of the argument keeps the literal static. An operator,
        // a method call or an adjacent literal would extend it.
        if !comma && !blank(next) && !next.starts_with([',', ')', ']', '}']) {
            return false;
        }
        if comma || next.starts_with(',') {
            let options = next.strip_prefix(',').unwrap_or(next);
            match lang {
                Lua => return self.flavor != Flavor::LuaFind || !extra::lua_plain(options),
                Cpp => {
                    if let Some(flavor) = cpp_flavor(options) {
                        self.flavor = flavor
                    }
                }
                Python | Java | Kotlin | CSharp => {
                    let Some(verbose) = verbose_mode(lang, next) else {
                        return false;
                    };
                    self.verbose |= verbose;
                }
                _ => {}
            }
        }
        true
    }

    // Return the source following the closing quote of a string literal.
    fn after_literal<'a>(&self, lang: Lang, line: &'a str) -> Option<&'a str> {
        let end = &line[self.start + self.body.len()..];
        match lang {
            Php if self.flavor != Flavor::MissingDelimiter => {
                // Skip the PCRE delimiter and modifiers inside the string.
                end.get(1 + self.flags.len()..)?.strip_prefix(['"', '\''])
            }
            // A slash or %r literal is complete, even as %r"...".
            Ruby if !self.escaped && self.flavor == Flavor::Default => None,
            // A raw literal ends with a parenthesis and its delimiter.
            Cpp => end.split_once('"').map(|(_, tail)| tail),
            Lua if end.starts_with(']') => end[1..].split_once(']').map(|(_, tail)| tail),
            Swift => Some(end.strip_prefix('"')?.trim_start_matches('#')),
            _ => {
                let tail = end.strip_prefix(['"', '\'', '\x60'])?;
                // Triple quotes. No adjacent empty literal can follow here.
                Some(
                    tail.strip_prefix("\"\"")
                        .or_else(|| tail.strip_prefix("''"))
                        .unwrap_or(tail),
                )
            }
        }
    }
}

fn call(lang: Lang, prefix: &str) -> Option<&'static str> {
    let name = prefix.trim_end();
    if lang == Java {
        // Pattern.split takes input, whereas String.split takes a regex.
        if let Some(receiver) = name
            .strip_suffix(".split")
            .and_then(|s| s.trim_end().strip_suffix(')'))
        {
            if receiver
                .rsplit([';', '{', '}'])
                .next()?
                .rsplit_once("Pattern.compile(")
                .is_some_and(|(_, args)| !args.contains(".split("))
            {
                return None;
            }
        }
    }
    if lang == Cpp {
        if let Some(api) = extra::cpp_constructor(name) {
            return Some(api);
        }
    }
    lang.calls().iter().copied().find(|&api| {
        let split = name.len().saturating_sub(api.len());
        let Some((before, ending)) = name.split_at_checked(split) else {
            return false;
        };
        (if lang == Php {
            ending.eq_ignore_ascii_case(api)
        } else {
            ending == api
        }) && {
            api.starts_with(['.', ':'])
                || !before.ends_with(|c: char| {
                    c.is_alphanumeric() || c == '_' || (lang == JS && c == '$')
                })
        }
    })
}

// Track whether the previous JS token can be followed by an expression.
// Whitespace and block comments preserve the preceding token's context.
fn js_token(s: &str) -> (usize, bool) {
    let c = s.chars().next().unwrap();
    if c.is_alphanumeric() || matches!(c, '_' | '$') {
        let n = s
            .find(|ch: char| !ch.is_alphanumeric() && !matches!(ch, '_' | '$'))
            .unwrap_or(s.len());
        return (
            n,
            matches!(
                &s[..n],
                "return"
                    | "throw"
                    | "case"
                    | "yield"
                    | "typeof"
                    | "void"
                    | "delete"
                    | "await"
                    | "in"
                    | "instanceof"
                    | "else"
                    | "do"
            ),
        );
    }
    if s.starts_with("++") || s.starts_with("--") {
        return (2, false);
    }
    (c.len_utf8(), "=([{,:;!?>&|+-*%^~/".contains(c))
}

// Prefer the first slash outside a character class. If a class remains
// open, recover at its first slash so the checker can report a missing ].
// Remember the failed search to avoid rescanning the rest of a long line.
fn regex_close(s: &str, no_class_end: &mut bool) -> Option<usize> {
    let mut class = false;
    let mut fallback = None;
    let mut bytes = s.bytes().enumerate();
    while let Some((i, b)) = bytes.next() {
        match b {
            b'\\' => {
                bytes.next();
            }
            b'[' => class = true,
            b']' => {
                class = false;
                fallback = None;
            }
            b'/' if !class || *no_class_end => return Some(i),
            b'/' if fallback.is_none() => fallback = Some(i),
            _ => {}
        }
    }
    *no_class_end = true;
    fallback
}

fn close(s: &str, quote: u8, raw: bool, hashes: usize) -> Option<usize> {
    let mut bytes = s.bytes().enumerate();
    while let Some((i, b)) = bytes.next() {
        if !raw && b == b'\\' {
            bytes.next();
        } else if b == quote
            && s.as_bytes()
                .get(i + 1..i + 1 + hashes)
                .is_some_and(|end| end.iter().all(|&c| c == b'#'))
        {
            return Some(i);
        }
    }
    None
}

// Return the length of a literal prefix and whether the value is raw.
// Consume the prefix with the quote so a pending call survives e.g. br"...".
fn literal_prefix(lang: Lang, s: &str) -> (usize, bool) {
    if lang == Cpp && s.starts_with("L\"") {
        return (1, false);
    }
    if lang == JS && s.starts_with("String.raw`") {
        return ("String.raw".len(), true);
    }
    if lang == CSharp && s.starts_with("@\"") {
        return (1, true);
    }
    if lang == Swift && s.starts_with('#') {
        let n = s.bytes().take_while(|&b| b == b'#').count();
        if s[n..].starts_with(['"', '/']) {
            return (n, true);
        }
    }
    if lang == Rust && s.starts_with('r') {
        let n = 1 + s.as_bytes()[1..].iter().take_while(|&&b| b == b'#').count();
        if s[n..].starts_with('"') {
            return (n, true);
        }
    }
    if lang == Python {
        for tag in ["r", "b", "u", "br", "rb"] {
            let n = tag.len();
            if s.get(..n).is_some_and(|p| p.eq_ignore_ascii_case(tag))
                && s[n..].starts_with(['"', '\''])
            {
                return (n, tag.contains('r'));
            }
        }
    }
    (0, false)
}

#[derive(Clone, Copy)]
enum Comment {
    Slash,
    Lua(usize),
}

impl Comment {
    /// Return the source following the end of the comment.
    fn end(self, s: &str) -> Option<&str> {
        match self {
            Self::Slash => s.split_once("*/").map(|(_, tail)| tail),
            Self::Lua(n) => {
                let (i, len) = Block::Lua(n).end(Lua, s)?;
                Some(&s[i + len..])
            }
        }
    }
}

// Skip blanks and closed block comments. If a comment remains open at the
// end of the line, return its kind instead.
fn skip_trivia(lang: Lang, mut s: &str) -> Result<&str, Comment> {
    loop {
        s = s.trim_start();
        let (comment, body) = if lang == Lua {
            let Some(n) = s.strip_prefix("--").and_then(Block::lua) else {
                return Ok(s);
            };
            (Comment::Lua(n), &s[n + 4..])
        } else if let (false, Some(body)) = (matches!(lang, Python | Ruby), s.strip_prefix("/*")) {
            (Comment::Slash, body)
        } else {
            return Ok(s);
        };
        s = comment.end(body).ok_or(comment)?;
    }
}

fn skip_comments(mut s: &str) -> &str {
    s = s.trim_start();
    while let Some(comment) = s.strip_prefix("/*") {
        let Some((_, rest)) = comment.split_once("*/") else {
            return "";
        };
        s = rest.trim_start();
    }
    s
}

// Recognize explicit flag constants in simple argument lists. Do not
// guess at nested calls or match names inside string literals.
fn verbose_mode(lang: Lang, mut tail: &str) -> Option<bool> {
    let mut verbose = false;
    while !tail.is_empty() {
        let first = tail.as_bytes()[0];
        match first {
            b'(' if [
                "re.",
                "Pattern.",
                "java.util.regex.Pattern.",
                "RegexOption.",
                "RegexOptions.",
            ]
            .iter()
            .any(|prefix| tail[1..].trim_start().starts_with(prefix)) =>
            {
                tail = &tail[1..]
            }
            b'(' | b')' | b'#' => break,
            b'"' | b'\'' => {
                let Some(n) = close(&tail[1..], first, false, 0) else {
                    break;
                };
                tail = &tail[n + 2..]
            }
            b'/' if lang == Java && tail.starts_with("/*") => tail = skip_comments(tail),
            b'/' if lang == Java => break,
            _ => {
                let token = tail
                    .trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '.'));
                if token.len() == tail.len() {
                    tail = &tail[tail.chars().next().unwrap().len_utf8()..];
                    continue;
                }
                match (lang, &tail[..tail.len() - token.len()]) {
                    (Kotlin, "RegexOption.LITERAL") => return None,
                    (CSharp, "RegexOptions.IgnorePatternWhitespace")
                    | (Kotlin, "RegexOption.COMMENTS") => verbose = true,
                    (Java, "Pattern.LITERAL" | "java.util.regex.Pattern.LITERAL") => return None,
                    (Java, "Pattern.COMMENTS" | "java.util.regex.Pattern.COMMENTS")
                    | (Python, "re.VERBOSE" | "re.X") => verbose = true,
                    _ => {}
                }
                tail = token
            }
        }
    }
    Some(verbose)
}

// Only attribute flags to a constructor when its second argument is static.
// Escapes would need decoding and a separate offset map, so decline those.
fn constructor_flags(tail: &str, end: usize) -> Option<(&str, usize)> {
    let arg = skip_comments(tail.strip_prefix(',')?);
    let quote = *arg.as_bytes().first()?;
    if !matches!(quote, b'\'' | b'"') {
        return None;
    }
    let body = &arg[1..];
    let close = close(body, quote, false, 0)?;
    let flags = &body[..close];
    let after = skip_comments(&body[close + 1..]);
    if flags.is_empty()
        || flags.contains('\\')
        || !(after.is_empty() || after.starts_with([',', ')']) || after.starts_with("//"))
    {
        return None;
    }
    Some((flags, end - body.len()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Scanner {
    block: Option<Block>,
    heredoc_skip_lines: usize,
    // Nonzero only on the proven closing line of simple Bash quoted
    // prose when an exact ordinary condition follows that quote.
    bash_quote_resume: usize,
    bash_heredoc_uncertain: bool,
    comments: usize,
    argument: Option<&'static str>,
    // Two pending calls cover nested pattern APIs without a heap stack.
    second: [Option<(&'static str, usize)>; 2],
    js_value: bool,
    js_control: usize,
    jsx: jsx::Jsx,
}

impl Scanner {
    fn js_token(&mut self, prefix: &str, s: &str) -> usize {
        let (n, mut expression) = js_token(s);
        let prev = prefix.trim_end();
        match &s[..n] {
            "(" if self.js_control > 0 => self.js_control += 1,
            "(" if matches!(
                prev.rsplit(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
                    .next(),
                Some("if" | "while" | "for" | "with")
            ) =>
            {
                self.js_control = 1
            }
            ")" if self.js_control > 0 => {
                self.js_control -= 1;
                expression = self.js_control == 0;
            }
            _ if prev.ends_with('.') && s.starts_with(char::is_alphabetic) => expression = false,
            _ => {}
        }
        if &s[..n] == "<" && !s.starts_with("</") {
            expression = true
        }
        self.js_value = !expression;
        n
    }

    pub fn line<'a>(&mut self, lang: Lang, s: &'a str, emit: impl FnMut(Pattern<'a>)) {
        self.line_with_following(lang, s, "", emit);
    }

    pub(super) fn line_with_following<'a>(
        &mut self,
        lang: Lang,
        s: &'a str,
        following: &str,
        mut emit: impl FnMut(Pattern<'a>),
    ) {
        if lang == Bash {
            if self.heredoc_skip_lines > 0 {
                self.heredoc_skip_lines -= 1;
                return;
            }
            let resume = std::mem::take(&mut self.bash_quote_resume);
            if resume != 0 {
                self.bash_heredoc_uncertain = true;
                // Checkpoint rewind normally guarantees this exact span.
                // Never trust an invalid/stale offset or unknown suffix.
                if let Some(tail) = s
                    .get(resume..)
                    .filter(|tail| extra::bash_direct_condition(tail))
                {
                    return extra::bash(tail, false, |mut p| {
                        p.start += resume;
                        emit(p);
                    });
                }
                return extra::bash(s, false, emit);
            }
            // The incoming state, not the state after this line, is the
            // evidence that a leading simple command is top-level.
            let plain_context = !self.bash_heredoc_uncertain;
            if plain_context {
                if let Some(lines) = extra::bash_heredoc_lines(s, following) {
                    self.heredoc_skip_lines = lines;
                    return;
                }
                if let Some((lines, resume)) = extra::bash_quoted_prose(s, following) {
                    self.heredoc_skip_lines = lines;
                    self.bash_quote_resume = resume;
                    return;
                }
                // Do not infer later simple contexts inside unsupported
                // multiline shell syntax. Unproven contexts keep the
                // existing regex scan.
                self.bash_heredoc_uncertain = !extra::bash_plain_line(s);
            }
            return extra::bash(s, plain_context, emit);
        }
        if lang == Regex {
            emit(Pattern {
                flavor: Flavor::Default,
                start: 0,
                body: s,
                escaped: false,
                verbose: false,
                flags: "",
                flags_start: 0,
            });
            return;
        }
        // Ruby heredoc prose is data, not slash/constructor regex syntax.
        if lang == Ruby && self.heredoc_skip_lines > 0 {
            self.heredoc_skip_lines -= 1;
            return;
        }
        let mut ruby_heredocs = literal::RubyHeredocs::new(following);
        let mut ruby_percent_budget = literal::RUBY_PERCENT_BYTES_PER_LINE;
        let mut i = 0;
        let jsx = lang == Jsx;
        let lang = if jsx { JS } else { lang };
        // The path in a shebang is not a slash-delimited regex.
        if matches!(lang, JS | Swift)
            && s.trim_start_matches('\u{feff}').starts_with("#!")
            && *self == Self::default()
        {
            return;
        }
        let mut no_class_end = false;
        while i < s.len() {
            let rest = &s[i..];
            if self.comments > 0 {
                if rest.starts_with("*/") {
                    self.comments -= 1;
                    i += 2;
                } else if matches!(lang, Rust | Swift | Kotlin) && rest.starts_with("/*") {
                    self.comments += 1;
                    i += 2;
                } else {
                    i += rest.chars().next().unwrap().len_utf8();
                }
                continue;
            }
            if let Some(end) = self.block {
                let Some((n, len)) = end.end(lang, rest) else {
                    return;
                };
                i += n + len;
                self.block = None;
                continue;
            }
            if jsx {
                let consumed = self.jsx.consume(rest, &mut self.js_value);
                if consumed > 0 {
                    i += consumed;
                    continue;
                }
            }
            let c = rest.chars().next().unwrap();
            if c.is_whitespace() {
                i += c.len_utf8();
                continue;
            }
            if matches!(lang, Python | Ruby | Php) && c == '#' {
                return;
            }
            if lang == Lua && rest.starts_with("--") {
                if let Some(n) = Block::lua(&rest[2..]) {
                    self.block = Some(Block::Lua(n));
                    i += n + 4;
                    continue;
                }
                return;
            }
            if !matches!(lang, Python | Ruby | Lua) {
                if rest.starts_with("//") {
                    return;
                }
                if rest.starts_with("/*") {
                    self.comments = 1;
                    i += 2;
                    continue;
                }
            }
            let token = if lang == Lua && Block::lua(rest).is_some() {
                '"'
            } else {
                c
            };
            let argument = self.argument(lang, &s[..i], token);
            if lang == CSharp && rest.starts_with("pattern:") && s[..i].trim_end().ends_with('(') {
                if let Some(slot) = self
                    .second
                    .iter_mut()
                    .find(|slot| matches!(slot, Some((_, 0))))
                {
                    self.argument = slot.take().map(|(api, _)| api);
                    i += "pattern:".len();
                    continue;
                }
            }
            if argument.is_some()
                && matches!(lang, Swift | Php | CSharp)
                && rest.starts_with("pattern:")
            {
                self.argument = argument;
                i += "pattern:".len();
                continue;
            }
            if matches!(lang, Kotlin | Python)
                && argument.is_some()
                && rest
                    .strip_prefix("pattern")
                    .is_some_and(|tail| tail.trim_start().starts_with('='))
            {
                self.argument = argument;
                i += rest.find('=').unwrap() + 1;
                continue;
            }
            if lang == Rust && (rest.starts_with("'\"'") || rest.starts_with("'\\\"'")) {
                i += if rest.starts_with("'\\") { 4 } else { 3 };
                continue;
            }
            if matches!(lang, Java | Swift) && rest.starts_with("\"\"\"") {
                self.block = Some(Block::Fixed("\"\"\""));
                i += 3;
                continue;
            }
            if lang == Ruby && rest.starts_with("<<") {
                if let Some(n) = ruby_heredocs.header(&s[..i], rest) {
                    self.heredoc_skip_lines = ruby_heredocs.skipped;
                    // The body starts only after this header line. Continue
                    // scanning the remaining expression for more headers.
                    self.argument = None;
                    self.second = [None; 2];
                    i += n;
                    continue;
                }
            }
            if lang == Ruby {
                if let Some(n) =
                    literal::ruby_nonregex_literal(&s[..i], rest, &mut ruby_percent_budget)
                {
                    self.argument = None;
                    i += n;
                    continue;
                }
            }
            if lang == Php && rest.starts_with("<<<") {
                if let Some(block) = Block::heredoc(rest) {
                    self.block = Some(block);
                    return;
                }
            }
            let lit = match self.literal(lang, s, i, &mut no_class_end) {
                Token::Partial => return,
                Token::Other => {
                    i += if lang == JS {
                        self.js_token(&s[..i], rest)
                    } else if lang == Swift && c == '#' {
                        rest.bytes().take_while(|&b| b == b'#').count()
                    } else {
                        c.len_utf8()
                    };
                    continue;
                }
                Token::Value(lit) => lit,
            };
            i = lit.end;
            let body = &s[lit.start..lit.body_end];
            let slash = lit.quote == b'/';
            let mut p = Pattern {
                flavor: Flavor::Default,
                start: lit.start,
                body,
                escaped: !lit.raw && !slash,
                verbose: false,
                flags: "",
                flags_start: 0,
            };
            if slash {
                if lang != Swift {
                    let len = s[i..]
                        .chars()
                        .take_while(|&c| {
                            c.is_ascii_alphabetic()
                                || (lang == JS && (c.is_alphanumeric() || matches!(c, '_' | '$')))
                        })
                        .map(char::len_utf8)
                        .sum::<usize>();
                    if len > 0 {
                        p.flags_start = i;
                        p.flags = &s[i..i + len];
                        p.verbose = lang == Ruby && p.flags.contains('x');
                        i += len;
                    }
                }
                if !extra::interpolated(lang, body, lit.quote, lit.raw) {
                    emit(p)
                }
            } else if let Some(pattern) = string_pattern(lang, argument, lit.quote, &s[i..], p) {
                emit(pattern)
            }
        }
    }
}

// Recognize a grammar option in the arguments following a C++ pattern.
fn cpp_flavor(options: &str) -> Option<Flavor> {
    options
        .trim_start_matches([',', ' ', '\t', '('])
        .split([')', '}', '('])
        .next()?
        .split('|')
        .filter_map(|flag| match flag.trim().rsplit("::").next()? {
            "basic" | "grep" => Some(Flavor::PosixBre),
            "extended" | "egrep" | "awk" => Some(Flavor::PosixEre),
            _ => None,
        })
        .next_back()
}

fn string_pattern<'a>(
    lang: Lang,
    argument: Option<&'static str>,
    quote: u8,
    suffix: &'a str,
    mut p: Pattern<'a>,
) -> Option<Pattern<'a>> {
    if (quote == b'`' && !matches!(lang, Go | JS))
        || (quote == b'\'' && !matches!(lang, Python | JS | Php | Ruby | Lua))
    {
        return None;
    }
    if argument.is_none() && lang != Kotlin {
        return None;
    }
    if (lang == JS && quote == b'`' && p.body.contains("${"))
        || extra::interpolated(lang, p.body, quote, !p.escaped)
    {
        return None;
    }
    let tail = skip_trivia(lang, suffix).unwrap_or_default();
    if lang == Kotlin {
        if let Some(options) = tail
            .strip_prefix(".toRegex")
            .and_then(|s| s.trim_start().strip_prefix('('))
        {
            p.verbose = verbose_mode(lang, options)?;
            return Some(p);
        }
    }
    let api = argument?;
    let comment = match lang {
        Python | Ruby => "#",
        Lua => "--",
        _ => "//",
    };
    if !(tail.is_empty()
        || tail.starts_with([',', ')'])
        || tail.starts_with(comment)
        || (lang == Cpp && tail.starts_with('}')))
    {
        return None;
    }
    if matches!(api, ".replaceAll" | ".replaceFirst") && !tail.starts_with(',') {
        return None;
    }
    if lang == Python || api == "Pattern.compile" || matches!(lang, CSharp | Kotlin) {
        p.verbose = verbose_mode(lang, tail)?;
    }
    if api == "regcomp" {
        let options = tail.strip_prefix(',')?.split(')').next()?;
        let mut flags = options.split('|').map(str::trim);
        p.flavor = if flags.clone().any(|flag| flag == "REG_EXTENDED") {
            Flavor::PosixEre
        } else if flags.all(|flag| {
            matches!(
                flag,
                "0" | "REG_ICASE" | "REG_NOSUB" | "REG_NEWLINE" | "REG_BASIC"
            )
        }) {
            Flavor::PosixBre
        } else {
            return None;
        }
    } else if lang == Cpp {
        p.flavor = cpp_flavor(tail).unwrap_or(p.flavor);
    }
    if matches!(api, ":find" | "string.find") {
        if tail.strip_prefix(',').is_some_and(extra::lua_plain) {
            return None;
        }
        p.flavor = Flavor::LuaFind;
    }
    if lang == JS {
        let end = p.start + p.body.len() + 1 + suffix.len();
        (p.flags, p.flags_start) = constructor_flags(tail, end).unwrap_or(("", 0));
    }
    if matches!(lang, Php | Ruby) && quote == b'\'' {
        p.flavor = Flavor::SingleQuoted;
        p.escaped = p.body.contains(r"\\") || p.body.contains(r"\'")
    }
    if lang == Php {
        return Some(extra::php_pattern(p));
    }
    Some(p)
}

#[cfg(test)]
#[path = "scan/tests.rs"]
mod tests;
