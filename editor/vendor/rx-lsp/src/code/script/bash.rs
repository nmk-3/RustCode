use crate::{
    code::{
        lex::{ident_start, Lexer},
        model::{Builder, File, Kind, Role, ScopeKind, Tk},
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

pub const KEYWORDS: &[&str] = &[
    "!", "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if",
    "in", "select", "then", "time", "until", "while",
];
pub const BUILTINS: &[&str] = &[
    "alias",
    "bg",
    "bind",
    "break",
    "builtin",
    "cd",
    "command",
    "compgen",
    "complete",
    "continue",
    "declare",
    "dirs",
    "disown",
    "echo",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    "test",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "wait",
];
const OPS: &[&str] = &[
    "<<-", "<<<", ";;&", ";;", ";&", "&&", "||", "<<", ">>", "<&", ">&", "<>", ">|", "|&", "[[",
    "]]", "((", "))", "$(", "${",
];
/// A command may begin after these.
const BEFORE_COMMAND: &[&str] = &[
    ";", ";;", ";&", ";;&", "&&", "||", "|", "|&", "&", "{", "(", "$(", "!", "then", "do", "else",
    "elif", "if", "while", "until", "time",
];
const DECLARATORS: &[&str] = &["local", "declare", "typeset", "readonly", "export"];
/// Commands that take the names of variables.
const NAMING: &[&str] = &[
    "read",
    "mapfile",
    "readarray",
    "unset",
    "getopts",
    "printf",
    "wait",
];
const COMPARISONS: &[&str] = &["-eq", "-ne", "-lt", "-le", "-gt", "-ge"];
const MAX_DEPTH: usize = 96;
/// How far to look for the end of `((…))` or of a subscript.
const LOOKAHEAD: usize = 1000;
fn name_start(c: char) -> bool {
    ident_start(c) && c.is_ascii()
}
fn name_part(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric()
}

/// A narrow complete conditional: an ordinary command's [[ opener, only
/// grouping parentheses, optional separated negation, and one literal or
/// simple variable left operand, =~ with separators, a
/// bounded literal regex, and all expected ) followed by standalone ]].
/// Return the byte offset of the first conditional close in the RHS.
fn grouped_regex_close(prefix: &str, rhs: &str, groups: usize) -> Option<usize> {
    if groups == 0 || groups > MAX_DEPTH || prefix.len() > LOOKAHEAD {
        return None;
    }
    let after = prefix.strip_prefix("[[")?;
    let mut left = after.trim_start_matches([' ', '\t']);
    if left.len() == after.len() {
        return None;
    }
    // A separated ! is a conditional negation, not an extglob opener
    // or a suffix of the operand. Bound the number of operators as well.
    let mut negations = 0;
    for group in 0..=groups {
        while let Some(rest) = left.strip_prefix('!') {
            left = rest.trim_start_matches([' ', '\t']);
            negations += 1;
            if negations > MAX_DEPTH || left.len() == rest.len() {
                return None;
            }
        }
        if group < groups {
            left = left.strip_prefix('(')?.trim_start_matches([' ', '\t']);
        }
    }
    let operand = left.trim_end_matches([' ', '\t']);
    let simple_variable = |word: &str| {
        word.strip_prefix('$').is_some_and(|raw| {
            let braced = raw.strip_prefix('{').and_then(|n| n.strip_suffix('}'));
            let name = braced.unwrap_or(raw);
            (name.chars().next().is_some_and(name_start) && name.chars().all(name_part))
                || (name.len() <= if braced.is_some() { 10 } else { 1 }
                    && !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_digit()))
                || matches!(name, "?" | "#" | "$" | "!" | "-")
        })
    };
    let plain = if operand.starts_with('$') {
        simple_variable(operand)
    } else if let Some(quote) = operand
        .as_bytes()
        .first()
        .copied()
        .filter(|b| matches!(b, b'\'' | b'"'))
    {
        // Exact one quoted shell word: either a static printable literal
        // or a double-quoted simple variable (bare or braced). A single
        // quote protects expansion characters; double quotes protect only
        // static text with no escapes/expansion. Leave RHS rules unchanged.
        operand.len() >= 2 && operand.as_bytes().last() == Some(&quote) && {
            let interior = &operand[1..operand.len() - 1];
            (quote == b'"' && simple_variable(interior))
                || interior.chars().all(|c| {
                    !c.is_control()
                        && c != char::from(quote)
                        && (quote == b'\'' || !matches!(c, '\\' | '$' | '`'))
                })
        }
    } else {
        operand
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            && operand
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
    };
    if left.len() == operand.len() || !plain {
        return None;
    }
    let bytes = rhs.as_bytes();
    let limit = bytes.len().min(LOOKAHEAD);
    let mut i = bytes[..limit]
        .iter()
        .take_while(|&&b| matches!(b, b' ' | b'\t'))
        .count();
    if i == 0 {
        return None;
    }
    let start = i;
    let mut depth = 0;
    while i < limit {
        let c = bytes[i];
        match c {
            b'\\' => {
                // Skip an exact escaped punctuation byte; escaped whitespaces,
                // line continuations and non-ASCII spellings are not inferred.
                if i + 1 >= limit || !bytes[i + 1].is_ascii_punctuation() {
                    return None;
                }
                i += 2;
                continue;
            }
            b'(' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return None;
                }
            }
            b')' if depth == 0 => {
                if i == start {
                    return None;
                }
                let mut end = i;
                for _ in 0..groups {
                    if end >= limit || bytes[end] != b')' {
                        return None;
                    }
                    end += 1;
                    while end < limit && matches!(bytes[end], b' ' | b'\t') {
                        end += 1;
                    }
                }
                // A complete ordinary test closer, not a suffix of a word.
                if end + 2 > limit
                    || &bytes[end..end + 2] != b"]]"
                    || !bytes
                        .get(end + 2)
                        .is_none_or(|b| b.is_ascii_whitespace() || b";&|()<>".contains(b))
                {
                    return None;
                }
                // The existing ERE validator supplies the additional whole
                // regex proof (e.g. no unfinished bracket class at the first
                // unmatched parenthesis). Called at most once per test, on
                // bounded static bytes, never on a dynamic/quoted operand.
                crate::syntax::validate(
                    Lang::Bash,
                    &rhs[start..i],
                    "",
                    false,
                    crate::scan::Flavor::PosixEre,
                )
                .ok()?;
                return Some(i);
            }
            b')' => depth -= 1,
            b'$' if bytes.get(i + 1) == Some(&b')') => {} // ERE anchor
            b'|' if bytes.get(i + 1) == Some(&b'|') => return None,
            b if b.is_ascii_alphanumeric() || b"_./-^+*?{}|[],:=%".contains(&b) => {}
            _ => return None,
        }
        i += 1;
    }
    None
}

/// Where an arithmetic expression ends.
#[derive(Clone, Copy, PartialEq)]
enum Stop {
    /// `))`
    Parens,
    /// The `]` of a subscript.
    Bracket,
    /// The `}` of `${x:1:n}`.
    Brace,
    /// The end of a shell word, or a backquote around the command.
    Word(Option<char>),
}

/// What the current command makes of its words.
#[derive(Clone, Copy, Default)]
struct Mode {
    declares: bool,
    /// `declare -n`: values are names of variables.
    nameref: bool,
    /// `declare -i`: values are arithmetic.
    integer: bool,
    names: bool,
    /// Within `[[ … ]]`.
    test: bool,
    /// The command is `[` or `test`.
    unary: bool,
    /// The next word is arithmetic.
    math: bool,
    /// `-v` tests a variable by name, which may be computed.
    math_name: bool,
}

struct Shell<'a> {
    l: Lexer<'a>,
    /// Expansion name tokens exclude the literal $ or braces.
    vars: HashSet<u32>,
    /// Simple identifier words at shell-word boundaries.
    words: HashSet<u32>,
    /// Tokens inside a command substitution may not declare in the outer shell.
    nested: HashSet<u32>,
    /// Variables that arithmetic assigns to.
    writes: HashSet<u32>,
    /// Operators and brackets of arithmetic; they do not separate commands.
    math: HashSet<u32>,
    /// Variable names used as arithmetic operands (values can be expressions).
    arithmetic_names: HashSet<u32>,
    /// Subscripts, and the array or map they belong to.
    keys: HashMap<u32, u32>,
    /// Names in text that the shell runs later. They may mean anything.
    doubt: HashSet<u32>,
    /// Commands that `trap` runs.
    calls: HashSet<u32>,
    /// Words of the patterns in a `case`, and the `)` behind each.
    patterns: HashSet<u32>,
    arms: HashSet<u32>,
    /// Backquotes, and whether they open a command.
    ticks: HashMap<u32, bool>,
    heredocs: Vec<(String, bool, bool)>,
    mode: Mode,
    /// The last word within `[[ … ]]`, and the number of tokens before it.
    previous: Option<(usize, usize)>,
    /// The array whose elements are being listed.
    array: Option<u32>,
    substitutions: usize,
    /// Commands or variables are chosen at run time, so any word may name one.
    dynamic: bool,
    /// Some arithmetic was not recognized.
    incomplete: bool,
    uncertain: bool,
}

impl Shell<'_> {
    fn push(&mut self, kind: Tk, start: usize) {
        self.l.push(kind, start);
    }
    /// One character of literal text.
    fn literal(&mut self) {
        let a = self.l.pos;
        self.l.bump();
        self.push(Tk::Str, a);
    }
    fn operator(&mut self) {
        let a = self.l.pos;
        self.l.bump();
        self.push(Tk::Op, a);
        self.math.insert(a as u32);
    }
    fn give_up(&mut self) {
        let a = self.l.pos;
        self.uncertain = true;
        self.l.pos = self.l.src.len();
        self.push(Tk::Str, a);
    }
    /// Consume a name, if there is one.
    fn name(&mut self) -> Option<u32> {
        let a = self.l.pos;
        if !self.l.peek().is_some_and(name_start) {
            return None;
        }
        while self.l.peek().is_some_and(name_part) {
            self.l.bump();
        }
        self.push(Tk::Ident, a);
        if self.substitutions > 0 {
            self.nested.insert(a as u32);
        }
        Some(a as u32)
    }
    fn variable(&mut self) -> Option<u32> {
        let a = self.name()?;
        self.vars.insert(a);
        Some(a)
    }

    /// Whether a word at `start` is the name of a command.
    fn command_start(&self, start: usize) -> bool {
        let Some(t) = self.l.out.iter().rev().find(|t| t.kind != Tk::Comment) else {
            return true;
        };
        let text = &self.l.src[t.start as usize..t.end as usize];
        self.l.src[t.end as usize..start].contains('\n')
            || t.kind != Tk::Str && BEFORE_COMMAND.contains(&text)
            || self.arms.contains(&t.start)
            || self.ticks.get(&t.start) == Some(&true)
    }

    /// Whether the `((` before `from` is closed by `))`. Otherwise it opens
    /// two subshells.
    fn arithmetic(&mut self, from: usize) -> bool {
        let bytes = self.l.src.as_bytes();
        let (mut level, mut quote, mut k) = (2, 0, from);
        while k < bytes.len().min(from + LOOKAHEAD) {
            let c = bytes[k];
            if c == b'\\' {
                k += 1;
            } else if quote != 0 {
                if c == quote {
                    quote = 0;
                }
            } else if matches!(c, b'"' | b'\'') {
                quote = c;
            } else if c == b'(' {
                level += 1;
            } else if c == b')' {
                level -= 1;
                if level == 1 {
                    return bytes.get(k + 1) == Some(&b')');
                }
            }
            k += 1;
        }
        self.incomplete = true;
        false
    }
    /// The rest of `((…))` behind its brackets.
    fn parens(&mut self, depth: usize) {
        self.math(Stop::Parens, depth + 1, None);
        for _ in 0..2 {
            if self.l.at(")") {
                self.operator();
            }
        }
    }

    /// Names in arithmetic are variables even without a `$`.
    fn math(&mut self, stop: Stop, depth: usize, array: Option<u32>) {
        if depth >= MAX_DEPTH {
            return self.give_up();
        }
        let mut level = 0usize;
        let mut quote = None;
        while let Some(c) = self.l.peek() {
            let a = self.l.pos;
            let ends = match stop {
                Stop::Parens => level == 0 && c == ')',
                Stop::Bracket => matches!(c, ']' | '}' | '\n'),
                Stop::Brace => matches!(c, '}' | '\n'),
                Stop::Word(close) => quote.is_none() && (Self::boundary(c) || close == Some(c)),
            };
            if ends {
                return;
            }
            match c {
                '$' => {
                    let first = self.l.out.len();
                    self.dynamic |= self.l.at("$(") && !self.l.at("$((");
                    self.expansion(depth);
                    for t in &self.l.out[first..] {
                        if self.vars.contains(&t.start) {
                            self.arithmetic_names.insert(t.start);
                        }
                    }
                }
                '`' => {
                    self.dynamic = true;
                    self.backquote(depth);
                }
                '"' | '\'' => {
                    if quote.is_none() {
                        quote = Some(c);
                    } else if quote == Some(c) {
                        quote = None;
                    }
                    self.literal();
                }
                '\\' => {
                    self.l.bump();
                    self.l.bump();
                    self.push(Tk::Str, a);
                }
                c if name_start(c) => {
                    let before = self.l.src[..a].trim_end_matches([' ', '\t']);
                    let stepped = before.ends_with("++") || before.ends_with("--");
                    let name = self.variable().unwrap();
                    self.arithmetic_names.insert(name);
                    if let Some(array) = array {
                        self.keys.insert(name, array);
                    }
                    self.subscript(name, depth);
                    let rest = self.l.rest().trim_start_matches([' ', '\t']);
                    let op = rest.trim_start_matches(['+', '-', '*', '/', '%', '&', '^', '|']);
                    let op = op
                        .strip_prefix("<<")
                        .or(op.strip_prefix(">>"))
                        .unwrap_or(op);
                    if stepped
                        || rest.starts_with("++")
                        || rest.starts_with("--")
                        || op.starts_with('=') && !op.starts_with("==")
                    {
                        self.writes.insert(name);
                    }
                }
                c if c.is_ascii_digit() => {
                    // `16#ff`
                    while self
                        .l
                        .peek()
                        .is_some_and(|c| name_part(c) || matches!(c, '#' | '@'))
                    {
                        self.l.bump();
                    }
                    self.push(Tk::Number, a);
                }
                '(' | ')' if quote.is_none() => {
                    level = if c == '(' {
                        level + 1
                    } else {
                        level.saturating_sub(1)
                    };
                    self.operator();
                }
                '(' | ')' | '[' | ']' | '{' | '}' => self.literal(),
                c if c.is_whitespace() => self.l.bump(),
                _ => self.operator(),
            }
        }
    }
    /// `[…]` behind the name of an array.
    fn subscript(&mut self, array: u32, depth: usize) {
        if self.l.at("[") {
            self.literal();
            self.math(Stop::Bracket, depth + 1, Some(array));
            if self.l.at("]") {
                self.literal();
            }
        }
    }
    /// The offset of the `]` that closes the `[` here, if it is followed by
    /// an assignment.
    fn element(&self) -> Option<usize> {
        let bytes = self.l.src.as_bytes();
        let (mut level, mut quote) = (0, 0);
        for k in self.l.pos..bytes.len().min(self.l.pos + LOOKAHEAD) {
            match bytes[k] {
                b'\n' => return None,
                c if quote != 0 => {
                    if c == quote {
                        quote = 0;
                    }
                }
                c @ (b'"' | b'\'') => quote = c,
                b'[' => level += 1,
                b']' => {
                    level -= 1;
                    if level == 0 {
                        let rest = &bytes[k + 1..];
                        let assigns = rest.starts_with(b"=") || rest.starts_with(b"+=");
                        return assigns.then_some(k);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The commands within `$(…)` or backquotes.
    fn substitution(&mut self, close: char, depth: usize) {
        if depth >= MAX_DEPTH {
            return self.give_up();
        }
        let mode = std::mem::take(&mut self.mode);
        let previous = self.previous.take();
        self.substitutions += 1;
        self.code(Some(close), depth + 1);
        self.substitutions -= 1;
        self.previous = previous;
        self.mode = mode;
    }
    fn backquote(&mut self, depth: usize) {
        self.ticks.insert(self.l.pos as u32, true);
        self.literal();
        self.substitution('`', depth);
    }

    fn expansion(&mut self, depth: usize) {
        let a = self.l.pos;
        if self.l.at("$((") && self.arithmetic(a + 3) {
            self.l.pos += 2;
            self.push(Tk::Op, a);
            self.math.insert(a as u32);
            self.operator();
            self.parens(depth);
        } else if self.l.at("$(") {
            self.l.pos += 2;
            self.push(Tk::Op, a);
            self.substitution(')', depth);
        } else if self.l.at("${") {
            self.l.pos += 2;
            self.push(Tk::Op, a);
            let indirect = self.l.at("!");
            if matches!(self.l.peek(), Some('#' | '!')) {
                let p = self.l.pos;
                self.l.bump();
                self.push(Tk::Op, p);
            }
            let mut part = self.l.pos;
            if let Some(name) = self.variable() {
                if indirect {
                    self.dynamic = true;
                    if self.l.at("*") || self.l.at("@") {
                        // All variables whose names begin like this.
                        self.vars.remove(&name);
                        self.doubt.insert(name);
                    }
                }
                self.subscript(name, depth);
                part = self.l.pos;
            } else if self.l.peek().is_some_and(|c| c.is_ascii_digit()) {
                while self.l.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.l.bump();
                }
            } else if matches!(self.l.peek(), Some('@' | '*')) {
                self.l.bump();
            }
            // @P expands a prompt, @A/@a etc can expose runtime variable
            // identity. Treat transformations as outside the static subset.
            if self.l.at("@") {
                self.dynamic = true;
            }
            let default = matches!(self.l.byte(1), b'-' | b'=' | b'?' | b'+');
            if self.l.at(":") && !default {
                self.l.bump();
                self.push(Tk::Str, part);
                self.math(Stop::Brace, depth + 1, None);
                part = self.l.pos;
            }
            while let Some(c) = self.l.peek() {
                if c == '}' {
                    self.push(Tk::Str, part);
                    let a = self.l.pos;
                    self.l.bump();
                    self.push(Tk::Op, a);
                    return;
                }
                if matches!(c, '$' | '`') && depth < MAX_DEPTH {
                    self.push(Tk::Str, part);
                    if c == '$' {
                        self.expansion(depth + 1);
                    } else {
                        self.backquote(depth + 1);
                    }
                    part = self.l.pos;
                } else if c == '\\' {
                    self.l.bump();
                    self.l.bump();
                } else {
                    self.l.bump();
                }
            }
            self.push(Tk::Str, part);
        } else {
            self.l.bump();
            self.push(Tk::Op, a);
            if self.variable().is_none()
                && self.l.peek().is_some_and(|c| {
                    c.is_ascii_digit() || matches!(c, '?' | '#' | '@' | '*' | '$' | '!' | '-')
                })
            {
                self.literal();
            }
        }
    }

    fn quote(&mut self, c: char, depth: usize) {
        let mut part = self.l.pos;
        self.l.bump();
        while let Some(h) = self.l.peek() {
            match h {
                h if h == c => {
                    self.l.bump();
                    break;
                }
                '\\' if c != '\'' => {
                    self.l.bump();
                    self.l.bump();
                }
                '$' | '`' if c != '\'' => {
                    self.push(Tk::Str, part);
                    if h == '$' {
                        self.expansion(depth);
                    } else {
                        self.backquote(depth);
                    }
                    part = self.l.pos;
                }
                _ => self.l.bump(),
            }
        }
        self.push(Tk::Str, part);
    }

    fn boundary(c: char) -> bool {
        c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>')
    }
    fn word_ends(&self, close: Option<char>) -> bool {
        self.l
            .peek()
            .is_none_or(|c| Self::boundary(c) || close == Some(c))
    }

    /// Skip to the next argument. False at the end of the command.
    fn argument(&mut self, close: Option<char>) -> bool {
        self.l.space_except_newline();
        !self.word_ends(close)
    }

    /// A word that is run or evaluated later: `trap '…' EXIT`, `eval "…"`.
    fn later(&mut self, depth: usize, close: Option<char>, command: bool) {
        let rest = self.l.rest();
        let quoted = rest.starts_with(['"', '\'']);
        let inner = &rest[usize::from(quoted)..];
        let len = inner.find(|c| !name_part(c)).unwrap_or(inner.len());
        let after = inner[len..].chars().next();
        let whole = if quoted {
            after == rest.chars().next()
        } else {
            after.is_none_or(|c| Self::boundary(c) || close == Some(c))
        };
        if command && whole && inner.starts_with(name_start) {
            if quoted {
                self.literal();
            }
            if let Some(name) = self.name() {
                self.calls.insert(name);
            }
            if quoted {
                self.literal();
            }
            return;
        }
        // Anything other than a literal one-word handler is shell code whose
        // target may be assembled at runtime.
        self.dynamic |= command;
        let mut quote = None;
        let mut part = self.l.pos;
        while let Some(c) = self.l.peek() {
            if quote.is_none() && self.word_ends(close) {
                break;
            }
            match c {
                '"' | '\'' if quote.is_none() => {
                    quote = Some(c);
                    self.l.bump();
                }
                c if quote == Some(c) => {
                    quote = None;
                    self.l.bump();
                }
                '\\' if quote != Some('\'') => {
                    self.l.bump();
                    if !self.l.peek().is_some_and(name_start) {
                        self.l.bump();
                    }
                }
                '$' if quote != Some('\'') => {
                    self.push(Tk::Str, part);
                    self.expansion(depth);
                    part = self.l.pos;
                }
                c if name_start(c) => {
                    self.push(Tk::Str, part);
                    if let Some(name) = self.name() {
                        self.doubt.insert(name);
                    }
                    part = self.l.pos;
                }
                _ => self.l.bump(),
            }
        }
        self.push(Tk::Str, part);
    }

    /// `name`, `name[1]`, or one of these in quotes, for a command that takes
    /// the names of variables.
    fn named(&mut self, depth: usize, close: Option<char>) -> bool {
        let rest = self.l.rest();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
        let inner = &rest[usize::from(quote.is_some())..];
        if !inner.starts_with(name_start) {
            return false;
        }
        let len = inner.find(|c| !name_part(c)).unwrap_or(inner.len());
        let next = inner[len..].chars().next();
        if next != Some('[') && (quote.is_none() || next != quote) {
            return false;
        }
        if quote.is_some() {
            self.literal();
        }
        let name = self.name().unwrap();
        self.words.insert(name);
        self.subscript(name, depth);
        let part = self.l.pos;
        while let Some(c) = self.l.peek() {
            if quote.is_none() && self.word_ends(close) {
                break;
            }
            self.l.bump();
            if quote == Some(c) {
                break;
            }
        }
        self.push(Tk::Str, part);
        true
    }

    /// What the name of a command says about the words behind it.
    fn command(&mut self, name: &str, depth: usize, close: Option<char>) {
        self.mode = Mode {
            test: self.mode.test && !matches!(name, "then" | "do" | "fi" | "done"),
            declares: DECLARATORS.contains(&name),
            names: NAMING.contains(&name),
            unary: matches!(name, "[" | "test"),
            ..Mode::default()
        };
        match name {
            "let" => {
                while self.argument(close) {
                    let a = self.l.pos;
                    let first = self.l.out.len();
                    self.math(Stop::Word(close), depth + 1, None);
                    self.dynamic |= self.l.out[first..].iter().any(|t| {
                        self.ticks.get(&t.start) == Some(&true)
                            || t.kind == Tk::Op
                                && self.l.src[t.start as usize..t.end as usize].starts_with('$')
                    });
                    if self.l.pos == a {
                        break;
                    }
                }
            }
            "trap" if self.argument(close) => {
                if !self.l.at("-") {
                    self.later(depth, close, true);
                } else {
                    let option = self.l.rest().split_whitespace().next().unwrap_or("");
                    self.dynamic |= !matches!(option, "-" | "-p" | "-l");
                }
            }
            "alias" | "bind" | "complete" | "compgen" | "builtin" | "bash" | "sh" | "dash"
            | "ksh" | "zsh" | "exec" | "time" | "fc" => self.dynamic = true,
            "command" => {
                // Only an exact static command lookup is understood. A normal
                // `command` invocation bypasses functions and can run builtins.
                let rest = self.l.rest().trim_start_matches([' ', '\t']);
                let option = rest.split_whitespace().next().unwrap_or("");
                self.dynamic |= !matches!(option, "-v" | "-V");
            }
            "eval" => {
                self.dynamic = true;
                while self.argument(close) {
                    self.later(depth, close, false);
                }
            }
            _ => {}
        }
    }

    /// `x -gt 3` within `[[ … ]]` is arithmetic on both sides.
    fn comparison(&mut self, depth: usize, close: Option<char>) {
        let here = self.l.pos;
        if let Some((start, tokens)) = self.previous.take() {
            let text = &self.l.src[start..here];
            if text.contains("$(") || text.contains('`') {
                // Reading these twice at every level would take forever.
                self.incomplete |= text.starts_with(name_start);
            } else {
                for t in self.l.out.drain(tokens..) {
                    self.words.remove(&t.start);
                    self.vars.remove(&t.start);
                    self.nested.remove(&t.start);
                }
                self.l.pos = start;
                self.math(Stop::Word(close), depth + 1, None);
                self.l.pos = here;
            }
        }
        self.l.pos += 3;
        self.push(Tk::Str, here);
        self.mode.math = true;
    }

    fn word(&mut self, depth: usize, close: Option<char>) {
        let start = self.l.pos;
        if std::mem::take(&mut self.mode.math) {
            let name = std::mem::take(&mut self.mode.math_name);
            let first = self.l.out.len();
            self.math(Stop::Word(close), depth + 1, None);
            if name {
                self.dynamic |= self.l.out[first..].iter().any(|t| {
                    self.ticks.get(&t.start) == Some(&true)
                        || t.kind == Tk::Op
                            && self.l.src[t.start as usize..t.end as usize].starts_with('$')
                });
            }
            if self.l.pos > start {
                return;
            }
        }
        let first = !self.mode.test && self.command_start(start);
        let rest = self.l.rest();
        let ends = |n: usize| {
            rest[n..]
                .chars()
                .next()
                .is_none_or(|c| Self::boundary(c) || close == Some(c))
        };
        if self.mode.test && COMPARISONS.iter().any(|o| rest.starts_with(o)) && ends(3) {
            return self.comparison(depth, close);
        }
        if (self.mode.test || self.mode.unary)
            && (rest.starts_with("-v") || rest.starts_with("-R"))
            && ends(2)
        {
            self.l.pos += 2;
            self.push(Tk::Str, start);
            self.mode.math = true;
            self.mode.math_name = true;
            return;
        }
        if self.mode.test {
            self.previous = Some((start, self.l.out.len()));
        }
        if first {
            self.dynamic |= rest.starts_with('$')
                || rest.starts_with("\"$")
                || rest.starts_with('!') && ends(1);
            if !self.l.peek().is_some_and(name_start) {
                let name = if rest.starts_with('[') && ends(1) {
                    "["
                } else {
                    ""
                };
                self.command(name, depth, close);
            }
        } else if self.mode.declares && rest.starts_with('-') {
            let options = rest.split(Self::boundary).next().unwrap_or("");
            self.mode.nameref |= options.contains('n');
            self.mode.integer |= options.contains('i');
            self.dynamic |= options.contains(['n', 'g']);
        } else if self.mode.names && self.named(depth, close) {
            return;
        }
        if self.l.peek().is_some_and(name_start) {
            let tokens = self.l.out.len();
            let name = self.name().unwrap();
            let element = self.l.at("[") && self.element().is_some();
            if self.word_ends(close) || self.l.at("=") || self.l.at("+=") || element {
                self.words.insert(name);
                if element {
                    let end = self.element().unwrap();
                    self.subscript(name, depth);
                    let part = self.l.pos;
                    if part <= end {
                        self.l.pos = end + 1;
                        self.push(Tk::Str, part);
                    }
                }
                let a = self.l.pos;
                if self.l.at("+=") || self.l.at("=") && !self.l.at("==") {
                    // Prompt variables and shell startup hooks may be executed later.
                    self.dynamic |= matches!(
                        &self.l.src[start..a],
                        "PROMPT_COMMAND" | "PS0" | "PS1" | "PS2" | "PS4" | "BASH_ENV" | "ENV"
                    );
                    self.l.pos += if self.l.at("+=") { 2 } else { 1 };
                    self.push(Tk::Op, a);
                } else {
                    if first {
                        let text = &self.l.src[start..self.l.pos];
                        self.command(text, depth, close);
                    }
                    return;
                }
                if self.l.at("(") {
                    self.array = Some(name);
                } else if self.mode.nameref {
                    return self.later(depth, close, false);
                } else if self.mode.integer {
                    return self.math(Stop::Word(close), depth + 1, None);
                }
            } else {
                self.l.out.truncate(tokens);
                self.nested.remove(&name);
                self.l.pos = start;
                if first {
                    self.command("", depth, close);
                }
            }
        } else if self.l.at("[") && self.array.is_some() && self.element().is_some() {
            // `a=([n]=1)`
            let array = self.array.unwrap();
            self.subscript(array, depth);
        }
        let mut part = self.l.pos;
        while let Some(c) = self.l.peek() {
            if self.word_ends(close) {
                break;
            }
            match c {
                '$' => {
                    self.push(Tk::Str, part);
                    if self.l.at("$'") {
                        let a = self.l.pos;
                        self.l.bump();
                        self.l.bump();
                        while let Some(c) = self.l.peek() {
                            self.l.bump();
                            if c == '\\' {
                                self.l.bump();
                            } else if c == '\'' {
                                break;
                            }
                        }
                        self.push(Tk::Str, a);
                    } else if self.l.at("$\"") {
                        self.literal();
                        self.quote('"', depth);
                    } else {
                        self.expansion(depth);
                    }
                    part = self.l.pos;
                }
                '\'' | '"' => {
                    self.push(Tk::Str, part);
                    self.quote(c, depth);
                    part = self.l.pos;
                }
                '`' => {
                    self.push(Tk::Str, part);
                    self.backquote(depth);
                    part = self.l.pos;
                }
                '\\' => {
                    self.l.bump();
                    self.l.bump();
                }
                _ => self.l.bump(),
            }
        }
        self.push(Tk::Str, part);
    }

    fn heredoc(&mut self, indent: bool) {
        self.l.space_except_newline();
        let a = self.l.pos;
        let mut delimiter = String::new();
        let mut quoted = false;
        let mut quote = None;
        while let Some(c) = self.l.peek() {
            if quote.is_none() && Self::boundary(c) {
                break;
            }
            self.l.bump();
            if quote == Some(c) {
                quote = None;
            } else if quote.is_none() && matches!(c, '\'' | '"') {
                quoted = true;
                quote = Some(c);
            } else if c == '\\' && quote != Some('\'') {
                quoted = true;
                if let Some(n) = self.l.peek() {
                    delimiter.push(n);
                    self.l.bump();
                }
            } else {
                delimiter.push(c);
            }
        }
        self.push(Tk::Str, a);
        if !delimiter.is_empty() {
            self.heredocs.push((delimiter, indent, !quoted));
        }
    }

    fn bodies(&mut self, depth: usize) {
        for (word, indent, expand) in std::mem::take(&mut self.heredocs) {
            let a = self.l.pos;
            let mut end = a;
            let mut after = self.l.src.len();
            while end < self.l.src.len() {
                let n = self.l.src[end..]
                    .find('\n')
                    .map_or(self.l.src.len(), |n| end + n);
                let raw = self.l.src[end..n].trim_end_matches('\r');
                if if indent {
                    raw.trim_start_matches('\t') == word
                } else {
                    raw == word
                } {
                    after = n;
                    break;
                }
                end = (n + 1).min(self.l.src.len());
            }
            let mut part = a;
            // The text of commands in backquotes is not looked into.
            let mut tick = false;
            while self.l.pos < end {
                if expand && self.l.at("$") {
                    self.push(Tk::Str, part);
                    self.expansion(depth);
                    part = self.l.pos;
                } else if tick && self.l.peek().is_some_and(name_start) {
                    self.push(Tk::Str, part);
                    if let Some(name) = self.name() {
                        self.doubt.insert(name);
                    }
                    part = self.l.pos;
                } else if expand && self.l.at("\\") {
                    self.l.bump();
                    self.l.bump();
                } else {
                    tick ^= expand && self.l.at("`");
                    self.l.bump();
                }
            }
            self.l.pos = self.l.pos.max(after);
            self.push(Tk::Str, part);
            if self.l.at("\n") {
                self.l.bump();
            }
        }
    }

    // The regex scanner owns regex diagnostics. Its metacharacters are not
    // Bash source-code brackets. Still tokenize interpolated shell variables.
    fn regex(&mut self, depth: usize, proved_close: Option<usize>) {
        self.l.space_except_newline();
        let start = self.l.pos;
        let test = self.mode.test;
        let mut part = self.l.pos;
        while let Some(c) = self.l.peek() {
            // A test's closing ]] is a separate shell token, not the last
            // two bytes of a regex word (notably a POSIX bracket class).
            // Preserve handling of a missing operand before a standalone
            // closer, and the previous behavior outside [[ ... ]].
            if proved_close == Some(self.l.pos)
                || c.is_whitespace()
                || self.l.at("]]")
                    && (!test
                        || self.l.pos == start
                            && self.l.rest()[2..].chars().next().is_none_or(Self::boundary))
            {
                break;
            }
            match c {
                '$' => {
                    self.push(Tk::Str, part);
                    self.expansion(depth);
                    part = self.l.pos;
                }
                '\'' | '"' => {
                    self.push(Tk::Str, part);
                    self.quote(c, depth);
                    part = self.l.pos;
                }
                '\\' => {
                    self.l.bump();
                    self.l.bump();
                }
                _ => self.l.bump(),
            }
        }
        self.push(Tk::Str, part);
    }

    fn code(&mut self, close: Option<char>, depth: usize) {
        let mut parens = 0usize;
        // Local to this shell-code invocation: a nested command substitution
        // does not inherit the test's grouping depth.
        let mut ordinary_test: Option<(usize, usize)> = None;
        // Open `case` statements, and whether each has reached its patterns.
        let mut cases: Vec<bool> = Vec::new();
        // Within a pattern, the number of its open brackets.
        let mut pattern: Option<usize> = None;
        while let Some(c) = self.l.peek() {
            let a = self.l.pos;
            match c {
                '(' | ')' if pattern.is_some() => {
                    let level = pattern.unwrap();
                    let last = self.l.out.last().map_or(0, |t| t.end as usize);
                    self.literal();
                    pattern = match c {
                        // The bracket before a pattern, or `@(a|b)`
                        '(' => Some(level + usize::from(last == a)),
                        _ if level > 0 => Some(level - 1),
                        _ => {
                            self.arms.insert(a as u32);
                            None
                        }
                    };
                }
                c if close == Some(c) && parens == 0 => {
                    self.l.bump();
                    self.push(if c == ')' { Tk::Op } else { Tk::Str }, a);
                    if c == '`' {
                        self.ticks.insert(a as u32, false);
                    }
                    return;
                }
                '\n' => {
                    self.l.bump();
                    if !self.heredocs.is_empty() {
                        self.bodies(depth);
                    }
                }
                c if c.is_whitespace() || c == '\u{feff}' => self.l.bump(),
                '#' => self.l.line_comment(),
                '=' if self.l.at("=~") => {
                    let proved_close = ordinary_test.take().and_then(|(open, base)| {
                        if !self.mode.test || a - open > LOOKAHEAD {
                            return None;
                        }
                        grouped_regex_close(
                            &self.l.src[open..a],
                            &self.l.src[a + 2..],
                            parens.checked_sub(base)?,
                        )
                        .map(|relative| a + 2 + relative)
                    });
                    self.l.pos += 2;
                    self.push(Tk::Op, a);
                    self.regex(depth, proved_close);
                }
                '<' if self.l.at("<<") && !self.l.at("<<<") => {
                    let indent = self.l.at("<<-");
                    self.l.op(OPS);
                    self.heredoc(indent);
                }
                '(' if self.l.at("((")
                    && (self.command_start(a) || self.l.last() == Some((Tk::Ident, "for")))
                    && self.arithmetic(a + 2) =>
                {
                    self.operator();
                    self.operator();
                    self.parens(depth);
                }
                '(' | ')' => {
                    // Use single parens even for arithmetic; the common bracket
                    // matcher must see both. Content is interpreted conservatively.
                    self.l.bump();
                    self.push(Tk::Op, a);
                    if c == '(' {
                        parens += 1;
                    } else {
                        parens = parens.saturating_sub(1);
                    }
                }
                '{' | '}' if self.l.rest()[1..].chars().next().is_none_or(Self::boundary) => {
                    self.l.op(OPS);
                }
                '[' if self.l.at("[[") => {
                    ordinary_test = (!self.mode.test
                        && self.command_start(a)
                        && matches!(self.l.byte(2), b' ' | b'\t'))
                    .then_some((a, parens));
                    self.l.op(OPS);
                    self.mode.test = true;
                    self.previous = None;
                }
                ']' if self.l.at("]]") => {
                    self.l.op(OPS);
                    self.mode.test = false;
                    ordinary_test = None;
                }
                ';' | '|' | '&' | '<' | '>' => {
                    self.l.op(OPS);
                    if self.l.src[a..self.l.pos].starts_with(";;")
                        || self.l.src[a..].starts_with(";&")
                    {
                        pattern = cases.last().and_then(|&reached| reached.then_some(0));
                    }
                }
                _ => {
                    let first = self.command_start(a);
                    let tokens = self.l.out.len();
                    self.word(depth, close);
                    if self.l.pos == a {
                        self.literal();
                    }
                    let text = match self.l.out.get(tokens..) {
                        Some([t]) if t.kind == Tk::Ident => {
                            &self.l.src[t.start as usize..t.end as usize]
                        }
                        _ => "",
                    };
                    if text == "case" && first && pattern.is_none() {
                        cases.push(false);
                    } else if text == "in" && cases.last() == Some(&false) {
                        *cases.last_mut().unwrap() = true;
                        pattern = Some(0);
                    } else if text == "esac" && (first || pattern == Some(0)) {
                        cases.pop();
                        pattern = None;
                    } else if pattern.is_some() {
                        let words = self.l.out[tokens..].iter().map(|t| t.start);
                        self.patterns.extend(words);
                    }
                }
            }
        }
    }
}

// A heredoc delimiter must not consume the newline (which begins the body).
trait InlineSpace {
    fn space_except_newline(&mut self);
}
impl InlineSpace for Lexer<'_> {
    fn space_except_newline(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\r')) {
            self.bump();
        }
    }
}

struct Frame {
    end: usize,
    scope: u32,
    function: bool,
}

/// The variables of a script. A subshell has copies of those outside, which
/// is no difference for finding or renaming them.
#[derive(Default)]
struct Names<'a> {
    known: HashMap<(u32, &'a str), usize>,
    /// Names that some function declares for itself and those it calls.
    locals: HashSet<&'a str>,
    /// Uses outside of functions; the declaration may still follow.
    later: Vec<usize>,
    /// Uses in functions of what may be global, or belong to a caller.
    free: Vec<usize>,
}

impl<'a> Names<'a> {
    fn find(&self, frames: &[Frame], name: &'a str) -> Option<usize> {
        for f in frames.iter().rev() {
            if let Some(&id) = self.known.get(&(f.scope, name)) {
                return Some(id);
            }
            if f.function {
                break;
            }
        }
        None
    }
    fn refer(&mut self, b: &mut Builder<'a>, frames: &[Frame], i: usize) {
        if let Some(id) = self.find(frames, b.text(i)) {
            b.bind(i, id);
        } else if frames.iter().any(|f| f.function) {
            self.free.push(i);
        } else {
            self.later.push(i);
        }
    }
    /// `local` if the name is new in this scope even when known outside.
    fn assign(
        &mut self,
        b: &mut Builder<'a>,
        frames: &[Frame],
        i: usize,
        kind: Kind,
        (local, nested): (bool, bool),
    ) {
        let name = b.text(i);
        let scope = frames.last().unwrap().scope;
        let known = if local && !nested {
            self.known.get(&(scope, name)).copied()
        } else {
            self.find(frames, name)
        };
        if let Some(id) = known {
            b.bind(i, id);
        } else if nested || scope != 0 && !local {
            self.refer(b, frames, i);
        } else {
            let id = b.declare(scope, kind, i);
            self.known.insert((scope, name), id);
            if frames.iter().any(|f| f.function) {
                self.locals.insert(name);
            }
        }
    }
}

/// A `printf` format can write a named variable with %n, or manufacture a
/// different format using expansion or numeric escapes. Recognize a bounded
/// literal subset; unknown formatting refuses rename rather than guessing.
fn unsafe_printf_format(raw: &str) -> bool {
    let quoted = raw.starts_with(['"', '\'']);
    let fmt = if quoted {
        let q = raw.chars().next().unwrap();
        let Some(inner) = raw.strip_prefix(q).and_then(|x| x.strip_suffix(q)) else {
            return true;
        };
        inner
    } else {
        raw
    };
    if fmt.contains(['$', '`', '"', '\''])
        || !quoted && fmt.contains(['*', '?', '[', ']', '~', '{', '}'])
    {
        return true;
    }
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if !chars.next().is_some_and(|x| {
                matches!(
                    x,
                    'a' | 'b' | 'e' | 'E' | 'f' | 'n' | 'r' | 't' | 'v' | '\\'
                )
            }) {
                return true;
            }
        } else if c == '%' {
            if chars.peek() == Some(&'%') {
                chars.next();
                continue;
            }
            while chars.peek().is_some_and(|x| {
                matches!(x, '-' | '+' | ' ' | '#' | '0' | '*' | '.') || x.is_ascii_digit()
            }) {
                chars.next();
            }
            if !chars.next().is_some_and(|x| {
                matches!(
                    x,
                    's' | 'd'
                        | 'i'
                        | 'o'
                        | 'u'
                        | 'x'
                        | 'X'
                        | 'f'
                        | 'F'
                        | 'e'
                        | 'E'
                        | 'g'
                        | 'G'
                        | 'a'
                        | 'A'
                        | 'c'
                        | 'b'
                        | 'q'
                        | 'Q'
                )
            }) {
                return true;
            }
        }
    }
    false
}

/// Which words of a command name variables or functions.
#[derive(Clone, Copy, Default)]
struct Arguments<'a> {
    command: &'a str,
    /// Words that are not options so far.
    count: usize,
    /// The next word belongs to an option.
    value: bool,
    /// The next word is a name.
    name: bool,
    functions: bool,
    command_query: bool,
}
enum Word {
    Plain,
    Variable,
    Function,
}
impl<'a> Arguments<'a> {
    fn of(command: &'a str) -> Self {
        Self {
            command,
            ..Self::default()
        }
    }
    fn expects_name(&self) -> bool {
        !self.value
            && (self.name
                || self.functions
                || match self.command {
                    "read" | "unset" | "type" | "local" | "declare" | "typeset" | "export"
                    | "readonly" => true,
                    "command" => self.command_query,
                    "builtin" => self.count == 0,
                    "mapfile" | "readarray" => self.count == 0,
                    "getopts" => self.count == 1,
                    _ => false,
                })
    }
    fn next(&mut self, text: &str) -> Word {
        if std::mem::take(&mut self.name) {
            return Word::Variable;
        }
        if std::mem::take(&mut self.value) {
            return Word::Plain;
        }
        if self.count == 0 && text.len() > 1 && text.starts_with(['-', '+']) {
            let (values, names) = match self.command {
                "read" => ("dinNptu", "a"),
                "mapfile" | "readarray" => ("dnOsuCc", ""),
                "printf" => ("", "v"),
                "wait" => ("", "p"),
                _ => ("", ""),
            };
            let letters = &text[1..];
            self.command_query |= self.command == "command" && matches!(text, "-v" | "-V");
            if let Some(n) = letters.find(|c| values.contains(c) || names.contains(c)) {
                let last = n + 1 == letters.len();
                self.name = last && names.contains(&letters[n..=n]);
                self.value = last && !self.name;
            }
            self.functions |= letters.contains(['f', 'F']);
            return Word::Plain;
        }
        self.count += 1;
        match self.command {
            "read" => Word::Variable,
            "mapfile" | "readarray" if self.count == 1 => Word::Variable,
            "getopts" if self.count == 2 => Word::Variable,
            "unset" if self.functions => Word::Function,
            "unset" => Word::Variable,
            "type" => Word::Function,
            "command" if self.command_query => Word::Function,
            _ => Word::Plain,
        }
    }
}

/// What is going on around a command substitution.
struct Outer<'a> {
    /// The closing bracket, or none for backquotes.
    end: Option<usize>,
    command: bool,
    decl: Option<&'a str>,
    for_var: bool,
    resume: usize,
    arguments: Arguments<'a>,
    caller: Option<usize>,
    listing: bool,
}

/// The token behind the shell word that begins at `i`.
fn word_end(b: &Builder, ticks: &HashMap<u32, bool>, mut i: usize) -> usize {
    let mut open = 0usize;
    loop {
        match ticks.get(&b.start(i)) {
            Some(true) => open += 1,
            Some(false) => open = open.saturating_sub(1),
            None => {}
        }
        let next = if b.any(i, &["(", "$(", "${"]) {
            b.close(i)
        } else {
            i
        };
        if next + 1 >= b.len() {
            return b.len();
        }
        i = next + 1;
        if open == 0 && (b.end(i - 1) != b.start(i) || b.any(i, &[";", "&", "|", ")"])) {
            return i;
        }
    }
}

/// Whether a single lexical word contains an expansion or backquote.
fn computed_word(b: &Builder, ticks: &HashMap<u32, bool>, i: usize) -> bool {
    let end = word_end(b, ticks, i);
    (i..end).any(|j| {
        ticks.get(&b.start(j)) == Some(&true)
            || b.kind(j) == Some(Tk::Op) && b.text(j).starts_with('$')
    })
}

pub fn parse(src: &str) -> File {
    let mut lex = Shell {
        l: Lexer::new(src),
        vars: HashSet::new(),
        words: HashSet::new(),
        nested: HashSet::new(),
        writes: HashSet::new(),
        math: HashSet::new(),
        arithmetic_names: HashSet::new(),
        keys: HashMap::new(),
        doubt: HashSet::new(),
        calls: HashSet::new(),
        patterns: HashSet::new(),
        arms: HashSet::new(),
        ticks: HashMap::new(),
        heredocs: Vec::new(),
        mode: Mode::default(),
        previous: None,
        array: None,
        substitutions: 0,
        dynamic: false,
        incomplete: false,
        uncertain: false,
    };
    lex.code(None, 0);
    let mut b = Builder::new(src, Lang::Bash, std::mem::take(&mut lex.l.out), KEYWORDS);
    let var = |b: &Builder, i| lex.vars.contains(&b.start(i));
    let word = |b: &Builder, i| lex.words.contains(&b.start(i));
    let nested = |b: &Builder, i| lex.nested.contains(&b.start(i));
    // Extended globs and conditional operators are context dependent; don't
    // emit confidently wrong diagnostics.
    if lex.uncertain
        || b.toks
            .iter()
            .enumerate()
            .any(|(i, _)| word(&b, i) && b.is(i, "case"))
    {
        b.file.errors.clear();
    }
    b.file.rename_incomplete = lex.dynamic || lex.incomplete || lex.uncertain;
    if lex.uncertain {
        for i in 0..b.len() {
            if b.ident(i) {
                b.mark(i, Role::Uncertain);
            }
        }
        return b.finish();
    }
    // The keys of a map are text, the subscripts of an array are arithmetic.
    let mut maps: HashSet<&str> = HashSet::new();
    let mut integers: HashSet<&str> = HashSet::new();
    let mut options = None;
    for i in 0..b.len() {
        if b.newline_before(i) || i > 0 && b.any(i - 1, BEFORE_COMMAND) {
            options = None;
        }
        if word(&b, i) && DECLARATORS.contains(&b.text(i)) {
            options = Some((false, false));
        } else if let Some((map, integer)) = &mut options {
            *map |= b.text(i).starts_with('-') && b.text(i).contains('A');
            *integer |= b.text(i).starts_with('-') && b.text(i).contains('i');
            if word(&b, i) {
                if *map {
                    maps.insert(b.text(i));
                }
                if *integer {
                    integers.insert(b.text(i));
                }
            }
        }
    }

    // An arithmetic operand can itself contain an expression such as
    // expr='size+1'; ((expr)). Unless the known assignment is a numeric
    // literal, runtime evaluation can refer to names invisible to this pass.
    let arithmetic: HashSet<&str> = (0..b.len())
        .filter(|&i| lex.arithmetic_names.contains(&b.start(i)))
        .filter(|&i| {
            lex.keys.get(&b.start(i)).is_none_or(|array| {
                let rest = &src[*array as usize..];
                !maps.contains(&rest[..rest.find(|c| !name_part(c)).unwrap_or(rest.len())])
            })
        })
        .map(|i| b.text(i))
        .collect();
    let mut numeric_before: HashMap<&str, u32> = HashMap::new();
    // The proof must precede all control flow. A literal inside a function,
    // branch, or temporary environment assignment is not an initialization
    // of the value arithmetic will read.
    let mut start = 0;
    while start < b.len() {
        let i = if b.is(start, "declare") && b.text(start + 1) == "-i" {
            start + 2
        } else {
            start
        };
        if !word(&b, i) || !b.is(i + 1, "=") || b.end(i) != b.start(i + 1) {
            break;
        }
        let next = word_end(&b, &lex.ticks, i);
        if next <= i + 1 || next < b.len() && !b.newline_before(next) && !b.is(next, ";") {
            break;
        }
        let value = src[b.end(i + 1) as usize..b.end(next - 1) as usize].trim();
        let value = value
            .strip_prefix(['"', '\''])
            .and_then(|x| x.strip_suffix(['"', '\'']))
            .unwrap_or(value);
        let amount = value.trim_start_matches(['+', '-']);
        if amount.is_empty() || !amount.bytes().all(|c| c.is_ascii_digit()) {
            break;
        }
        numeric_before.entry(b.text(i)).or_insert(b.end(next - 1));
        start = next + usize::from(b.is(next, ";"));
    }
    let mut map_writes: HashMap<&str, usize> = HashMap::new();
    for i in 0..b.len() {
        if word(&b, i)
            && maps.contains(b.text(i))
            && b.any(i + 1, &["=", "+="])
            && b.end(i) == b.start(i + 1)
        {
            *map_writes.entry(b.text(i)).or_default() += 1;
        }
        if !word(&b, i)
            || !arithmetic.contains(b.text(i))
            || !b.any(i + 1, &["=", "+="])
            || b.end(i) != b.start(i + 1)
        {
            continue;
        }
        let end = word_end(&b, &lex.ticks, i).saturating_sub(1);
        let literal = src[b.end(i + 1) as usize..b.end(end) as usize].trim();
        let literal = literal
            .strip_prefix(['"', '\''])
            .and_then(|inner| inner.strip_suffix(['"', '\'']))
            .unwrap_or(literal);
        let amount = literal.trim_start_matches(['+', '-']);
        if amount.is_empty() || !amount.bytes().all(|c| c.is_ascii_digit()) {
            b.file.rename_incomplete = true;
        }
    }
    // A plain arithmetic name recursively evaluates its runtime string value;
    // require a preceding integral assignment and refuse unknown/input values.
    for i in 0..b.len() {
        if lex.arithmetic_names.contains(&b.start(i))
            && arithmetic.contains(b.text(i))
            && numeric_before
                .get(b.text(i))
                .is_none_or(|end| *end > b.start(i))
        {
            b.file.rename_incomplete = true;
        }
    }
    if map_writes.values().any(|&n| n > 1) && !lex.keys.is_empty() {
        b.file.rename_incomplete = true;
    }
    // On malformed brackets no complete rename can be claimed.
    if !b.file.errors.is_empty() {
        b.file.rename_incomplete = true;
    }

    let mut frames = vec![Frame {
        end: b.len(),
        scope: 0,
        function: false,
    }];
    let mut names = Names::default();
    let mut functions: HashMap<&str, usize> = HashMap::new();
    let mut calls = Vec::new();
    let mut keys = Vec::new();
    // Plain words, and the command they are given to. None: a list.
    let mut mentions: Vec<(usize, Option<usize>)> = Vec::new();
    let mut outer: Vec<Outer> = Vec::new();
    let mut command = true;
    let mut decl: Option<&str> = None;
    let mut for_var = false;
    let mut listing = false;
    let mut caller = None;
    let mut arguments = Arguments::default();
    // The command after `NAME=value`.
    let mut resume = usize::MAX;
    let mut opaque_until = 0usize;
    let mut folds: Vec<(usize, &str)> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while frames.len() > 1 && frames.last().unwrap().end <= i {
            frames.pop();
        }
        let scope = frames.last().unwrap().scope;
        let inner = nested(&b, i);
        if b.newline_before(i)
            || i > 0
                && (b.any(i - 1, BEFORE_COMMAND) && !lex.math.contains(&b.start(i - 1))
                    || lex.arms.contains(&b.start(i - 1)))
        {
            // `echo then` and `{` as an argument are told apart below.
            let keyword = i > 0 && b.kind(i - 1) == Some(Tk::Ident) && !b.newline_before(i);
            if !keyword || command {
                command = true;
                decl = None;
                listing = false;
                caller = None;
                arguments = Arguments::default();
            }
        }
        if i == resume {
            command = true;
            resume = usize::MAX;
        }
        let tick = lex.ticks.get(&b.start(i)).copied();
        if tick == Some(false) && outer.last().is_some_and(|o| o.end.is_none())
            || outer.last().is_some_and(|o| o.end == Some(i))
        {
            let o = outer.pop().unwrap();
            (command, decl, for_var) = (o.command, o.decl, o.for_var);
            (resume, arguments) = (o.resume, o.arguments);
            (caller, listing) = (o.caller, o.listing);
            i += 1;
            continue;
        }
        let math = lex.math.contains(&b.start(i));
        let begins = i == 0 || b.end(i - 1) < b.start(i) || command;
        let mut role = Word::Plain;
        let names_word = !command && begins && arguments.expects_name();
        if begins && !command && b.kind(i) != Some(Tk::Op) {
            let file = i > 0 && b.any(i - 1, &["<", ">", ">>", "<<<", "<<", "<<-", ">|", "<>"]);
            if !file {
                let text = b.text(i);
                let last = word_end(&b, &lex.ticks, i).saturating_sub(1).max(i);
                let raw = &src[b.start(i) as usize..b.end(last) as usize];
                if arguments.count == 0
                    && !arguments.name
                    && !arguments.value
                    && (NAMING.contains(&arguments.command)
                        || DECLARATORS.contains(&arguments.command))
                {
                    if raw.starts_with(['"', '\''])
                        && raw.get(1..).is_some_and(|x| x.starts_with('-'))
                        || computed_word(&b, &lex.ticks, i)
                    {
                        b.file.rename_incomplete = true;
                    }
                    if let Some(flags) = raw.strip_prefix('-') {
                        let names = match arguments.command {
                            "read" => "a",
                            "printf" => "v",
                            "wait" => "p",
                            _ => "",
                        };
                        if flags
                            .find(|c| names.contains(c))
                            .is_some_and(|n| n + 1 < flags.len())
                        {
                            b.file.rename_incomplete = true;
                        }
                    }
                }
                if matches!(arguments.command, "mapfile" | "readarray")
                    && arguments.count == 0
                    && raw.starts_with('-')
                    && raw.contains('C')
                {
                    b.file.rename_incomplete = true;
                }
                if arguments.command == "printf"
                    && arguments.count == 0
                    && !arguments.name
                    && !arguments.value
                    && !raw.starts_with('-')
                    && unsafe_printf_format(raw)
                {
                    b.file.rename_incomplete = true;
                }
                role = arguments.next(text);
                if matches!(role, Word::Variable)
                    && matches!(
                        arguments.command,
                        "read" | "mapfile" | "readarray" | "getopts" | "printf" | "wait" | "unset"
                    )
                    && (arithmetic.contains(text) || integers.contains(text))
                {
                    b.file.rename_incomplete = true;
                }
            }
        }
        if !math && begins {
            // A computed command can run any function, and a computed operand
            // of a name-taking builtin can access any variable. These names
            // need not occur verbatim anywhere in the source.
            let may_compute = b.kind(i) == Some(Tk::Str)
                || b.kind(i) == Some(Tk::Op) && b.text(i).starts_with('$')
                || tick == Some(true);
            if may_compute
                && (names_word || matches!(role, Word::Variable | Word::Function) || command)
            {
                if computed_word(&b, &lex.ticks, i) {
                    b.file.rename_incomplete = true;
                } else if command && b.kind(i) == Some(Tk::Str) {
                    // A quoted/escaped command word may itself name a
                    // function, but is not bound by the word parser.
                    let last = word_end(&b, &lex.ticks, i).saturating_sub(1);
                    let raw = &src[b.start(i) as usize..b.end(last) as usize];
                    if raw.contains(['\'', '"', '\\']) {
                        b.file.rename_incomplete = true;
                    }
                }
            }
        }
        if tick == Some(true) || b.is(i, "$(") && !math {
            outer.push(Outer {
                end: tick.is_none().then(|| b.close(i)),
                command: false,
                decl,
                for_var,
                resume,
                arguments,
                caller,
                listing,
            });
            (command, decl, for_var, resume) = (true, None, false, usize::MAX);
            (arguments, caller, listing) = (Arguments::default(), None, false);
            i += 1;
            continue;
        }
        // `unset "a[1]"`
        if b.text(i).len() == 1
            && b.kind(i) == Some(Tk::Str)
            && word(&b, i + 1)
            && b.end(i) == b.start(i + 1)
            && !matches!(role, Word::Plain)
        {
            b.mark(i + 1, Role::Ignore);
            if matches!(role, Word::Variable) {
                names.assign(&mut b, &frames, i + 1, Kind::Variable, (false, inner));
            } else {
                calls.push(i + 1);
            }
            i += 2;
            continue;
        }
        if b.kind(i) == Some(Tk::Ident) {
            let known = !lex.incomplete && !lex.doubt.contains(&b.start(i));
            b.mark(i, if known { Role::Ignore } else { Role::Uncertain });
        }
        if lex.calls.contains(&b.start(i)) {
            calls.push(i);
            i += 1;
            continue;
        }
        if var(&b, i) {
            if let Some(&array) = lex.keys.get(&b.start(i)) {
                keys.push((i, array, names.find(&frames, b.text(i))));
                if frames.iter().any(|f| f.function) {
                    names.free.push(i);
                }
            } else if lex.writes.contains(&b.start(i)) {
                names.assign(&mut b, &frames, i, Kind::Variable, (false, inner));
            } else {
                names.refer(&mut b, &frames, i);
            }
            command = false;
            i += 1;
            continue;
        }
        if math || lex.doubt.contains(&b.start(i)) || lex.patterns.contains(&b.start(i)) {
            for_var = false;
            command = false;
            i += 1;
            continue;
        }
        if i < opaque_until {
            if word(&b, i) {
                mentions.push((i, None));
            }
            i += 1;
            continue;
        }
        let array = i > 0 && b.is(i, "(") && b.any(i - 1, &["=", "+="]);
        if b.is(i, "[[") || array {
            opaque_until = b.close(i).min(b.len());
            command = false;
            i += 1;
            continue;
        }
        // A compound command in a subshell does not mutate the parent shell.
        if command && b.is(i, "(") {
            let end = b.close(i);
            if end < b.len() && frames.len() < MAX_DEPTH && end < frames.last().unwrap().end {
                let span = (b.start(i), b.end(end));
                let child = b.scope(ScopeKind::Block, span, scope);
                frames.push(Frame {
                    end,
                    scope: child,
                    function: false,
                });
            }
        }
        let dot_source = command && b.text(i) == ".";
        if !word(&b, i) && !dot_source {
            if b.kind(i) != Some(Tk::Op) {
                command = false;
                if decl.is_some() {
                    arguments.next(b.text(i));
                }
            }
            i += 1;
            continue;
        }
        let name = b.text(i);
        if command
            && (matches!(
                name,
                "alias"
                    | "bind"
                    | "complete"
                    | "compgen"
                    | "builtin"
                    | "bash"
                    | "sh"
                    | "dash"
                    | "ksh"
                    | "zsh"
                    | "exec"
                    | "time"
                    | "fc"
                    | "eval"
            ) || name == "command" && !matches!(b.text(i + 1), "-v" | "-V"))
        {
            b.file.rename_incomplete = true;
        }
        if caller.is_some_and(|c| b.any(c, &["builtin", "command"]))
            && matches!(name, "eval" | "source" | "." | "trap" | "alias")
        {
            b.file.rename_incomplete = true;
        }
        let (fname, body) = if command && name == "function" && word(&b, i + 1) {
            let name = i + 1;
            let mut body = name + 1;
            if b.is(body, "(") && b.is(body + 1, ")") {
                body += 2;
            }
            (name, body)
        } else if command && b.is(i + 1, "(") && b.is(i + 2, ")") {
            (i, i + 3)
        } else {
            (i, b.len())
        };
        if b.any(body, &["{", "("]) {
            let close = b.close(body);
            if inner {
                b.mark(fname, Role::Uncertain);
                i = body;
                command = true;
                continue;
            }
            if frames.len() < MAX_DEPTH && close < b.len() && close < frames.last().unwrap().end {
                if let Some(&id) = functions.get(b.text(fname)) {
                    b.bind(fname, id);
                } else {
                    let id = b.declare(0, Kind::Function, fname);
                    let start = b.start(i);
                    let head = b.end(body - 1);
                    let end = b.end(close);
                    let s = b.sym(id);
                    s.full = (start, end);
                    s.head = (start, head);
                    functions.insert(b.text(fname), id);
                }
                let span = (b.start(body), b.end(close));
                let f = b.scope(ScopeKind::Function, span, scope);
                frames.push(Frame {
                    end: close,
                    scope: f,
                    function: true,
                });
                b.file.folds.push(span);
                i = body + 1;
                command = true;
                continue;
            }
        }
        // The name, a subscript and `=` belong together.
        let assigns = |b: &Builder| {
            let mut k = i + 1;
            if b.text(k) == "[" && b.end(i) == b.start(k) {
                while k < b.len() && k - i < LOOKAHEAD && !b.any(k, &["=", "+="]) {
                    k += 1;
                }
                return b.any(k, &["=", "+="]);
            }
            b.any(k, &["=", "+="]) && b.end(i) == b.start(k)
        };
        let assigns = assigns(&b);
        if command && matches!(name, "if" | "for" | "while" | "until" | "case" | "select") {
            if folds.len() < MAX_DEPTH {
                folds.push((i, name));
            }
            for_var = matches!(name, "for" | "select");
            listing = for_var;
            command = matches!(name, "if" | "while" | "until");
        } else if command && matches!(name, "fi" | "done" | "esac") {
            let fits = |kind| match name {
                "fi" => kind == "if",
                "esac" => kind == "case",
                _ => matches!(kind, "for" | "while" | "until" | "select"),
            };
            if folds.last().is_some_and(|&(_, kind)| fits(kind)) {
                let (a, _) = folds.pop().unwrap();
                b.file.folds.push((b.start(a), b.end(i)));
            }
        } else if command && DECLARATORS.contains(&name) {
            decl = Some(name);
            arguments = Arguments::of(name);
            command = false;
        } else if command && matches!(name, "source" | ".") {
            // Sourced scripts execute in the caller's variables and dynamic
            // scope; an indexed literal path is not proof of a complete graph.
            b.file.rename_incomplete = true;
            let n = i + 1;
            if n < b.len() && !computed_word(&b, &lex.ticks, n) {
                let last = word_end(&b, &lex.ticks, n).saturating_sub(1).max(n);
                let raw = &src[b.start(n) as usize..b.end(last) as usize];
                let path = raw
                    .strip_prefix('"')
                    .and_then(|x| x.strip_suffix('"'))
                    .or_else(|| raw.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
                    .unwrap_or(raw);
                if !path.is_empty()
                    && !path.contains(['$', '`', '\\', '*', '?', '[', ']', '\'', '"'])
                    && (path.starts_with("./") || path.starts_with("../"))
                {
                    b.file.globs.push(path.into());
                    b.file.links.push(((b.start(n), b.end(last)), path.into()));
                }
            }
            command = false;
        } else if decl.is_some() && arguments.functions {
            calls.push(i);
        } else if for_var || decl.is_some() || command && assigns || matches!(role, Word::Variable)
        {
            let scoped = matches!(decl, Some("local" | "declare" | "typeset"));
            if scoped && scope != 0 && maps.contains(name) && !lex.keys.is_empty() {
                b.file.rename_incomplete = true;
            }
            // `declare -g`
            let global = decl.is_some_and(|_| {
                let line = &src[..b.start(i) as usize];
                let line = &line[line.rfind(['\n', ';', '&', '|']).map_or(0, |n| n + 1)..];
                line.split_whitespace()
                    .any(|w| w.starts_with('-') && w.contains('g'))
            });
            let kind = if decl == Some("readonly") {
                Kind::Constant
            } else {
                Kind::Variable
            };
            let unset = arguments.command == "unset";
            if unset && names.find(&frames, name).is_none() && functions.contains_key(name) {
                calls.push(i);
            } else if unset {
                names.refer(&mut b, &frames, i);
            } else {
                names.assign(&mut b, &frames, i, kind, (scoped && !global, inner));
            }
            if command && !for_var {
                resume = word_end(&b, &lex.ticks, i);
            }
            for_var = false;
            command = false;
            if assigns && b.any(i + 1, &["=", "+="]) {
                i += 1;
            }
        } else if matches!(role, Word::Function) {
            calls.push(i);
        } else if command && !KEYWORDS.contains(&name) {
            calls.push(i);
            caller = Some(i);
            arguments = Arguments::of(name);
            command = false;
        } else if command && matches!(name, "then" | "do" | "else" | "elif" | "time" | "!") {
            command = true;
        } else if caller.is_some() || listing {
            mentions.push((i, caller));
        }
        i += 1;
    }

    for i in calls {
        b.mark(i, Role::Call);
        if let Some(&id) = functions.get(b.text(i)) {
            b.bind(i, id);
        }
    }
    let global = |names: &Names, name| names.known.get(&(0, name)).copied();
    let declared: HashSet<&str> = names.known.keys().map(|k| k.1).collect();
    let mut texts = HashSet::new();
    for (i, array, found) in keys {
        let rest = &src[array as usize..];
        let array = &rest[..rest.find(|c| !name_part(c)).unwrap_or(rest.len())];
        if maps.contains(array) {
            texts.insert(i);
        } else if !declared.contains(array) {
            texts.insert(i);
            b.mark(i, Role::Uncertain);
        } else if let Some(id) = found.or(global(&names, b.text(i))) {
            b.bind(i, id);
        } else {
            b.file.roles.remove(&(i as u32));
        }
    }
    for i in std::mem::take(&mut names.later) {
        match global(&names, b.text(i)) {
            Some(id) => b.bind(i, id),
            None => _ = b.file.roles.remove(&(i as u32)),
        }
    }
    for i in std::mem::take(&mut names.free) {
        if texts.contains(&i) || b.file.aliased.contains_key(&(i as u32)) {
            continue;
        }
        match global(&names, b.text(i)) {
            Some(id) if !names.locals.contains(b.text(i)) => b.bind(i, id),
            // May refer to a caller's dynamically scoped local.
            _ => b.mark(i, Role::Uncertain),
        }
    }
    if lex.dynamic {
        for (i, caller) in mentions {
            let runs = match caller {
                Some(c) => functions.contains_key(b.text(c)) || b.is(c, "run"),
                None => functions.contains_key(b.text(i)),
            };
            if runs {
                b.mark(i, Role::Uncertain);
            }
        }
    }
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, Project};
    const SAMPLE: &str = r##"#!/usr/bin/env bash
source './helpers.sh'
export PROJECT=rustcode
readonly COUNT=3
function report() {
    local title="message"
    local result="${title}: $1"
    for item in "$@"; do
        printf '%s\n' "$result"
    done
    cat <<EOF
    interpolate $title and ${result}
EOF
    cat <<'LITERAL'
    no expansion $title [({
LITERAL
    if [[ -n "$title" ]]; then
        echo "$literal" "$title"
    fi
}
prepare() {
    local alpha=1
    printf '%s' "$alpha"
}
report "$PROJECT"
prepare
"##;
    #[test]
    fn outline_and_prefixes() {
        no_errors(Lang::Bash, SAMPLE);
        robust(Lang::Bash, SAMPLE);
        let out = outline(Lang::Bash, SAMPLE);
        for expected in [
            "Variable PROJECT",
            "Constant COUNT",
            "Function report",
            "Variable title",
            "Variable result",
            "Function prepare",
            "Variable alpha",
        ] {
            assert!(out.iter().any(|s| s == expected), "{expected}: {out:?}");
        }
    }
    #[test]
    fn regex_word_double_bracket_is_not_test_closer() {
        // Native Bash syntax-only checks accept these shell constructs.
        // This is a code-lexer check only: the independent ERE scanner owns
        // regex validation and deliberately remains unchanged.
        for src in [
            "[[ $x =~ [[:alpha:]]+ ]]",
            "[[ x =~ [[:alpha:]] ]]",
            "[[ x =~ ^[[:digit:]]+$ ]]",
            "[[ x =~ [a] ]]",
            "[[ x =~ [a ]]",
            "[[ x =~ [[:digit:]] && y =~ [[:alpha:]] ]]",
            "[[ x =~ foo]] ]]",
            "[[ x =~ ]]foo ]]",
            "[[ x =~ ]]+ ]]",
            "[[ x =~ [a]]] ]]",
            "[[ x =~ ^[]]$ ]]",
            "[[ x =~ [^]] ]]",
            "[[ x =~ [[:punct:][:alpha:]] ]]",
            "[[ x =~ [[:digit:]a] ]]",
            "[[ x =~ [a[:digit:]] ]]",
            "[[ x =~ [=a=] ]]",
            "[[ x =~ [[=a=]] ]]",
            "[[ x =~ [[.a.]] ]]",
            "[[ x =~ [[:bogus:]] ]]",
            "[[ x =~ \"[[:alpha:]]\" ]]",
            "[[ x =~ $re ]]",
            "[[ x =~ \\]\\] ]]",
            "[[ ( x =~ [[:alpha:]] ) ]]",
            "[[ x =~ [[:alpha:]] && y == z ]]",
            "[[ x =~ [[:alpha:]] || y == z ]]",
            "[[ x =~ [[:digit:]] ]] && echo ok",
        ] {
            no_errors(Lang::Bash, src);
            let f = parse(src);
            let opens = f
                .tokens
                .iter()
                .enumerate()
                .filter(|(i, t)| t.kind == Tk::Op && f.text(src, *i) == "[[")
                .count();
            let closes = f
                .tokens
                .iter()
                .enumerate()
                .filter(|(i, t)| t.kind == Tk::Op && f.text(src, *i) == "]]")
                .count();
            assert_eq!((opens, closes), (1, 1), "{src}");
        }
        // The final standalone close is still necessary. Embedded ]] must
        // not substitute for it and make invalid shell syntax appear closed.
        for src in [
            "[[ x =~ foo]]",
            "[[ x =~ [a]]]",
            "[[ x =~ [[:alpha:]]]]",
            "[[ x =~ [a]]]]",
        ] {
            let f = parse(src);
            assert_eq!(f.errors.len(), 1, "{src}: {:?}", f.errors);
            assert_eq!(f.errors[0].0, (0, 2));
            assert!(f.errors[0].1.contains("閉じられていません"));
        }
        // A real variable expansion within the word is still navigable.
        goto(&[("a.sh", "¤suffix=a\n[[ x =~ [[:alpha:]]$§suffix ]]")]);
    }

    #[test]
    fn grouped_plain_regex_proves_only_exact_conditional_closers() {
        // Positive native shell-syntax controls; the actual regex word bytes
        // (including literal and escaped parentheses) remain opaque tokens.
        for src in [
            "[[ ( x =~ a) ]]",
            "[[ ! ( x =~ a) ]]",
            "[[ ( ! x =~ a) ]]",
            "[[ ! ( ! ( ! x =~ a)) ]]",
            r#"[[ ( "$x" =~ a) ]]"#,
            r#"[[ ( "${x}" =~ a) ]]"#,
            "[[ ( ${x} =~ a) ]]",
            r#"[[ ( "$1" =~ a) ]]"#,
            "[[ ( ${10} =~ a) ]]",
            r#"[[ ( "${10}" =~ (a|b)) ]]"#,
            r#"[[ ( "$?" =~ ^[[:digit:]]+$) ]]"#,
            "[[ ( $# =~ [[:digit:]]+) ]]",
            r#"[[ ( "${_abc09}" =~ (a|b)) ]]"#,
            r#"[[ ( "日本語🌱" =~ a) ]]"#,
            "[[ ( '日本語 + 💡' =~ a) ]]",
            r"[[ ( 'a$b`\x' =~ a) ]]",
            r#"[[ ( "x y" =~ a) ]]"#,
            "[[ ( 'x y' =~ a) ]]",
            r#"[[ ( "$x" =~ (a|b)) ]]"#,
            r#"[[ ( "$x" =~ a)]]"#,
            "[[ ( ! ! x =~ a) ]]",
            "[[ ! (! x =~ a) ]]",
            r#"[[ ( "$x" =~ [[:alpha:]]+) ]]"#,
            r#"[[ ( "" =~ a) ]]"#,
            "[[ ($x =~ [[:alpha:]]+) ]]",
            "[[ ( x =~ [[:alpha:]]) ]]",
            "[[ (( x =~ a)) ]]",
            "[[ ( ( x =~ a)) ]]",
            "[[ ( x =~ (a)) ]]",
            "[[ ( x =~ (a|b)) ]]",
            "[[ ( x =~ (a|b)+) ]]",
            "[[ ( x =~ (a(b)c)) ]]",
            r"[[ ( x =~ \)) ]]",
            r"[[ ( x =~ a\)) ]]",
            r"[[ ( x =~ a\)b) ]]",
            r"[[ ( x =~ (\))) ]]",
            "[[ ( x =~ []]) ]]",
            "[[ ( x =~ [^]]) ]]",
            r"[[ ( x =~ [[:alpha:]]+\)) ]]",
            "[[ ( x =~ [a]b) ]]",
            "[[ ( x =~ a[[:alpha:]]+) ]]",
            "[[ ( x =~ ^[[:digit:]]+$) ]]",
            "[[ ( x =~ a|b) ]]",
            "[[ ( x =~ a)]]",
            "[[ ( x =~ (a))]]",
            "[[ ( x =~ a) ]] && echo ok",
            "( [[ ( x =~ a) ]] )",
            "f() { [[ ( x =~ a) ]] ; }",
        ] {
            no_errors(Lang::Bash, src);
            let f = parse(src);
            assert!(
                f.tokens.iter().enumerate().any(|(i, t)| {
                    t.kind == Tk::Op
                        && f.text(src, i) == ")"
                        && f.mate[i] != crate::code::model::NONE
                }),
                "{src}"
            );
        }
        assert_eq!(
            grouped_regex_close("[[ ( $x ", " [[:alpha:]]+) ]]", 1),
            Some(" [[:alpha:]]+".len())
        );
        assert_eq!(
            grouped_regex_close("[[ (( x ", r" a\))) ]]", 2),
            Some(r" a\)".len())
        );
        for (prefix, rhs, groups) in [
            ("[[ x ", " a) ]]", 0),
            ("[[ ( x ", " a) ]]", 2),
            ("[[ (( x ", " a) ]]", 2),
            ("[[ ( x ", " a)) ]]", 1),
            ("[[ ( $10 ", " a) ]]", 1),
            ("[[ ( $@ ", " a) ]]", 1),
            ("[[ ( $* ", " a) ]]", 1),
            ("[[ ( ${x[1]} ", " a) ]]", 1),
            ("[[ ( x ", " a) && y == z ]]", 1),
            ("[[ ( x ", " a) || y == z ]]", 1),
            ("[[ ( x ", " a) ]]extra", 1),
            ("[[ ( x ", " a)", 1),
            ("[[ ( x ", " (a) ]]", 1),
            ("[[ ( x ", " [a) ]]", 1),
            ("[[ ( x ", " (a b)) ]]", 1),
            ("[[ ( x ", " a;b) ]]", 1),
            ("[[ ( x ", " a<foo) ]]", 1),
            ("[[ ( x ", " a||b) ]]", 1),
            ("[[ ( x ", " $r) ]]", 1),
            ("[[ ( x ", " ${r}) ]]", 1),
            ("[[ ( x ", " $(echo a)) ]]", 1),
            ("[[ ( x ", " \"a)\") ]]", 1),
            ("[[ ( \"${x:-a}\" ", " a) ]]", 1),
            ("[[ ( \"$(echo x)\" ", " a) ]]", 1),
            ("[[ ( \"x\"y ", " a) ]]", 1),
            ("[[ (!x ", " a) ]]", 1),
            ("[[ ( -n ", " a) ]]", 1),
            ("[[ ( x&&y ", " a) ]]", 1),
            ("[[ x == y && ( z ", " a) ]]", 1),
            ("[[ ( x ", "a) ]]", 1),
            ("[[ ( x ", " 🌱) ]]", 1),
        ] {
            assert_eq!(
                grouped_regex_close(prefix, rhs, groups),
                None,
                "{prefix}=~{rhs}"
            );
        }
        let long = format!(" {}) ]]", "a".repeat(LOOKAHEAD));
        assert_eq!(grouped_regex_close("[[ ( x ", &long, 1), None);
        goto(&[("a.sh", "¤value=a\n[[ ($§value =~ [[:alpha:]]+) ]]")]);
    }

    #[test]
    fn scopes_and_commands() {
        goto(&[("a.sh", "¤value=3\necho \"$§value\"")]);
        goto(&[("a.sh", "¤go() { echo ok; }\n§go")]);
        goto(&[(
            "a.sh",
            "value=3\nf() { local ¤value=1; echo \"${§value}\"; }",
        )]);
        goto(&[
            ("a.sh", "source './helpers.sh'\n§greet"),
            ("helpers.sh", "¤greet() { echo hi; }"),
        ]);
        refs(&[(
            "a.sh",
            "¤§name=hello\n echo \"$¤name\" '$name' ${¤name} name\n",
        )]);
        let p = Project::new(&[(
            "a.sh",
            "§name=hello\n echo \"$name\" '$name' ${name} name\n",
        )]);
        assert_eq!(
            p.rename("other").unwrap(),
            ["other=hello\n echo \"$other\" '$name' ${other} name\n"]
        );
        let p = Project::new(&[("a.sh", "f() { local alpha=1; echo $§; }")]);
        assert!(p.labels().iter().any(|x| x == "alpha"));
    }
    /// A static rename must edit every expected occurrence; a computed
    /// runtime target must decline rather than return a partial edit.
    #[test]
    fn audited_rename_matrix() {
        let cases: &[(&str,&str,bool)] = &[
            ("var_expansion", "§size=3\necho \"$¤size\" \"${¤size}\" \"$size_other\"\n", false),
            ("assignment", "§size=3\n¤size=7\necho \"$¤size\"\n", false),
            ("arith_expansion", "§size=3\necho \"$((¤size+1))\"\n", false),
            ("arith_command", "§size=3\n((¤size++))\n", false),
            ("arith_compound", "§size=3\n((¤size += 2))\n", false),
            ("arith_nested", "§size=3\necho \"$(( (${¤size} + 2) * ¤size ))\"\n", false),
            ("let_bare", "§size=3\nlet ¤size+=1\n", false),
            ("let_quoted", "§size=3\nlet '¤size+=1'\n", false),
            ("array_subscript_expansion", "§size=3\na=(a b c d)\necho \"${a[¤size]}\"\n", false),
            ("array_subscript_assignment", "§size=3\na[¤size]=foo\n", false),
            ("array_element_assignment", "§size=(a b)\n¤size[0]=2\necho \"${¤size[0]}\"\n", false),
            ("append_assignment", "§size=3\n¤size+=1\n", false),
            ("substring_offset", "§size=3\nx=foobar\necho \"${x:¤size:2}\"\n", false),
            ("substring_length", "§size=3\nx=foobar\necho \"${x:1:¤size}\"\n", false),
            ("numeric_test", "§size=3\n[[ ¤size -gt 3 ]]\n", false),
            ("numeric_test_double", "§size=3\n[[ ¤size -eq ¤size ]]\n", false),
            ("string_test_is_literal", "§size=3\n[[ size == size ]]\necho \"$¤size\"\n", false),
            ("integer_declare", "declare -i §size=3\n¤size+=1\necho \"$¤size\"\n", false),
            ("declare_reassignment", "§size=3\ndeclare -i ¤size=2\n", false),
            ("export_variable", "§size=3\nexport ¤size\n", false),
            ("readonly_variable", "§size=3\nreadonly ¤size\n", false),
            ("unset_variable", "§size=3\nunset ¤size\n", false),
            ("read_var", "§size=3\nread -r ¤size\necho \"$¤size\"\n", false),
            ("printf_v", "§size=3\nprintf -v ¤size '%s' hello\necho \"$¤size\"\n", false),
            ("mapfile", "§size=()\nmapfile -t ¤size < data\necho \"${¤size[0]}\"\n", false),
            ("getopts", "§size=3\nwhile getopts \"ab:\" ¤size; do echo \"$¤size\"; done\n", false),
            ("for_in", "§size=3\nfor ¤size in 1 2; do echo \"$¤size\"; done\n", false),
            ("for_arithmetic", "§size=3\nfor ((¤size=0; ¤size<3; ¤size++)); do echo \"$¤size\"; done\n", false),
            ("function_call", "§fn() { :; }\n¤fn\nfn_other\n", false),
            ("function_cmd_sub", "§fn() { :; }\necho \"$(¤fn)\"\n", false),
            ("function_backticks", "§fn() { :; }\necho \"`¤fn`\"\n", false),
            ("function_env_prefix", "§fn() { :; }\nA=1 ¤fn\n", false),
            ("function_trap_word", "§fn() { :; }\ntrap ¤fn EXIT\n", false),
            ("function_export_f", "§fn() { :; }\nexport -f ¤fn\n", false),
            ("function_unset_f", "§fn() { :; }\nunset -f ¤fn\n", false),
            ("function_and_variable", "§fn() { :; }\nfn=3\n¤fn\necho \"$fn\"\n", false),
            ("dynamic_eval", "§size=3\neval 'size=4'\necho \"$¤size\"\n", true),
            ("dynamic_eval_function", "§fn() { :; }\neval 'fn'\n", true),
            ("quoted_trap_code", "§fn() { :; }\ntrap 'echo start; fn' EXIT\n", true),
            ("nameref", "§size=3\ndeclare -n ref=size\nref=4\necho \"$¤size\"\n", true),
            ("declare_global_shadow", "§size=3\nf() { local size=9; declare -g size=4; }\nf\necho \"$¤size\"\n", true),
            ("dynamic_scope_global", "§size=3\nhelper() { echo \"$size\"; }\nf() { local size=2; helper; }\nf; helper\necho \"$¤size\"\n", true),
            ("dynamic_scope_local", "size=1\nhelper() { echo \"$size\"; }\nf() { local §size=2; helper; }\nf; helper\n", true),
            ("dynamic_indirect", "§size=3\nname=size\necho \"${!name}\"\necho \"$¤size\"\n", true),
            ("dynamic_function_word", "§fn() { :; }\ncmd=fn\n\"$cmd\"\n", true),
            ("dynamic_printf_v", "§size=3\nname=size\nprintf -v \"$name\" %s 4\necho \"$¤size\"\n", true),
            ("named_read_prompt", "§size=3\nprompt=what\nread -p \"$prompt\" ¤size\necho \"$¤size\"\n", false),
            ("static_env_value", "§size=3\nf() { :; }\nA=\"$¤size\" f\necho \"$¤size\"\n", false),
            ("static_named_test", "§size=3\n[[ -v ¤size ]] && echo \"$¤size\"\n", false),
            ("static_var_ref_quoted", "§size=3\nprintf \"%s\" \"$¤size\"\n", false),
            ("dynamic_env_command", "§fn() { :; }\ncmd=fn\nA=1 \"$cmd\"\n", true),
            ("dynamic_joined_command", "§fn() { :; }\nf=\"\"\n\"f\"n\n", true),
            ("quoted_command", "§fn() { :; }\n'fn'\n", true),
            ("escaped_command", "§fn() { :; }\n\\fn\n", true),
            ("dynamic_printf_unquoted", "§size=3\nname=size\nprintf -v $name %s 4\n", true),
            ("dynamic_unset", "§size=3\nname=size\nunset \"$name\"\n", true),
            ("dynamic_read", "§size=3\nname=size\nread -r \"$name\"\n", true),
            ("dynamic_declare", "§size=3\nname=size\ndeclare -p \"$name\"\n", true),
            ("dynamic_local", "§size=3\nname=size\nf(){ local \"$name=3\"; }\n", true),
            ("dynamic_source", "§fn() { :; }\npath=helper.sh\nsource \"$path\"\nfn\n", true),
            ("dynamic_trap", "§fn() { :; }\nhandler=fn\ntrap \"$handler\" EXIT\n", true),
            ("dynamic_test_v", "§size=3\nname=size\n[[ -v \"$name\" ]]\n", true),
            ("dynamic_let", "§size=3\nexpr='size+1'\nlet \"$expr\"\n", true),
            ("dynamic_arithmetic_value", "§size=3\nexpr='size+1'\necho \"$((expr))\"\n", true),
            ("dynamic_builtin_eval", "§fn() { :; }\nbuiltin eval 'fn'\n", true),
            ("dynamic_command_eval", "§size=3\ncommand eval 'size=4'\n", true),
            ("dynamic_alias", "§fn() { :; }\nalias invoke=fn\ninvoke\n", true),
        ];
        for &(name, marked, unsafe_names) in cases {
            let old = if marked.split_once('§').unwrap().1.starts_with("fn") {
                "fn"
            } else {
                "size"
            };
            let p = Project::new(&[("audit.sh", marked)]);
            let renamed = p.rename("renamed");
            if unsafe_names {
                assert!(renamed.is_err(), "{name}: {renamed:?}");
            } else {
                let expected = marked
                    .replace(&format!("§{old}"), "renamed")
                    .replace(&format!("¤{old}"), "renamed");
                assert_eq!(renamed.unwrap(), [expected], "{name}");
            }
        }
    }

    #[test]
    fn adversarial_runtime_rename_refusals() {
        let cases = [
            "§size=3\nprintf '%s%n' abc size\necho \"$size\"\n",
            "§size=3\nprintf '%n' 'size'\necho \"$size\"\n",
            "§fn() { :; }\ncomplete -F fn command_name\nfn\n",
            "§fn() { :; }\ncompgen -F fn\nfn\n",
            "§fn() { :; }\nmapfile -C fn -c 1 lines < data\nfn\n",
            "§fn() { :; }\nreadarray -C fn lines < data\nfn\n",
            "§fn() { :; }\nbind -x '\"\\C-a\":fn'\nfn\n",
            "§fn() { :; }\nPROMPT_COMMAND=fn\nfn\n",
            "§fn() { :; }\nexport -f fn\nbash -c fn\nfn\n",
            "§fn() { :; }\ncommand fn\nfn\n",
            "§fn() { :; }\ncommand printf '%s' fn\nfn\n",
            "§size=3\nbuiltin printf -v size %s 4\necho \"$size\"\n",
            "§size=3\nname=size\nA=1 builtin printf -v \"$name\" %s 4\necho \"$size\"\n",
            "§fn() { :; }\ntime -p fn\nfn\n",
            "§fn() { :; }\n! fn\nfn\n",
            "§size=3\nread -r expr\n((expr))\necho \"$size\"\n",
            "§size=3\ndeclare -i expr\nread -r expr\necho \"$size\"\n",
            "§size=3\n((unknown++))\necho \"$size\"\n",
            "§size=3\n((unknown))\necho \"$size\"\n",
            "§size=3\nread -r expr\na=(x y z)\necho \"${a[expr]}\" \"$size\"\n",
            "§size=3\nread -ra a\n((a[0]))\necho \"$size\"\n",
            "§size=1\narr=(x y z)\nf() { local -A arr=([size]=x); echo \"${arr[size]}\"; }\necho \"${arr[size]}\" \"$size\"\n",
            "§size=1\narr=(x y z)\nf() { local -A arr; echo \"${arr[size]}\"; }\necho \"${arr[size]}\" \"$size\"\n",
            "§size=3\next=.sh\nsource ./helper$ext\necho \"$size\"\n",
            "§size=3\nsource ./lib\"$1\"\necho \"$size\"\n",
            "§size=3\nsource ../outside.sh\necho \"$size\"\n",
            "§size=3\nsource ./missing.sh\necho \"$size\"\n",
            "§size=3\nother='${size}'\necho \"${other@P}\"\necho \"$size\"\n",
            "§size=3\nfmt='%n'\nprintf \"$fmt\" size\necho \"$size\"\n",
            "§size=3\nprintf '\\x25n' size\necho \"$size\"\n",
            "§size=3\nif false; then expr=1; fi\n((expr))\necho \"$size\"\n",
            "§size=3\nf(){ local expr=1; }; ((expr++))\necho \"$size\"\n",
            "§size=3\nexpr=1 true\n((expr))\necho \"$size\"\n",
            "§fn() { :; }\ntrap -- fn EXIT\nfn\n",
            "§REPLY=3\nread\necho \"$REPLY\"\n",
        ];
        for text in cases {
            let p = Project::new(&[("a.sh", text)]);
            assert!(
                p.rename("renamed").is_err(),
                "unsafe rename accepted: {text:?}"
            );
        }
        for (text, expected) in [
            (
                "§fn() { :; }\nhash fn\nfn\n",
                "renamed() { :; }\nhash fn\nrenamed\n",
            ),
            (
                "§fn() { :; }\ncommand -v fn\nfn\n",
                "renamed() { :; }\ncommand -v renamed\nrenamed\n",
            ),
            (
                "§size=3\n[[ -R size ]]\necho \"$size\"\n",
                "renamed=3\n[[ -R renamed ]]\necho \"$renamed\"\n",
            ),
            (
                "§size=3\nprintf '%s\\n' \"$size\"\n",
                "renamed=3\nprintf '%s\\n' \"$renamed\"\n",
            ),
        ] {
            let p = Project::new(&[("a.sh", text)]);
            assert_eq!(p.rename("renamed").unwrap(), [expected]);
        }
        let p = Project::new(&[
            (
                "a.sh",
                "source './helper.sh'; f(){ local §size=3; helper; echo \"$size\"; }; f",
            ),
            ("helper.sh", "helper(){ echo \"$size\"; }"),
        ]);
        assert!(p.rename("renamed").is_err());
        let p = Project::new(&[
            ("a.sh", "§size=3; source './helper.sh'; echo \"$size\""),
            ("helper.sh", "echo \"$size\""),
        ]);
        assert!(p.rename("renamed").is_err());
    }

    #[test]
    fn dynamic_sourced_code_cannot_be_ignored_by_global_rename() {
        let p = Project::new(&[
            ("a.sh", "§size=3\necho \"$size\"\n"),
            (
                "b.sh",
                "source './a.sh'\nname=si; name+=ze\nprintf -v \"$name\" %s 4\n",
            ),
        ]);
        assert!(p.rename("renamed").is_err());
        let p = Project::new(&[
            ("a.sh", "§size=3\n"),
            ("b.sh", "source './a.sh'\necho \"$size\"\n"),
        ]);
        assert!(p.rename("renamed").is_err()); // Literal sourcing is not a proof of closed dynamic scope.
    }

    #[test]
    fn deep_and_malformed() {
        for unit in [
            "$(",
            "${x:-",
            "x() {\n",
            "<<<",
            r#"""#,
            "'",
            "case x in\n",
            "for n in x; do\n",
        ] {
            let _ = parse(&unit.repeat(100_000));
        }
    }
}
