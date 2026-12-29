//! Separate JSX text and attribute strings from embedded JS expressions.
//! The bounded stack is part of each incremental scanner checkpoint.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Mode {
    #[default]
    Code,
    Tag,
    Single,
    Double,
    Text,
    Closing,
    TypeArgs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Jsx {
    stack: [Mode; 32],
    depth: usize,
}

impl Jsx {
    fn push(&mut self, mode: Mode) {
        if self.depth + 1 < self.stack.len() {
            self.depth += 1;
            self.stack[self.depth] = mode;
        }
    }
    fn pop(&mut self) {
        self.stack[self.depth] = Mode::Code;
        self.depth = self.depth.saturating_sub(1);
    }

    /// Return bytes of markup consumed; zero passes the token back to JS.
    pub(super) fn consume(&mut self, s: &str, js_value: &mut bool) -> usize {
        use Mode::*;
        let c = s.chars().next().unwrap();
        let mode = self.stack[self.depth];
        match mode {
            Code => {
                if c == '<' && !*js_value && looks_like_tag(&s[1..]) {
                    self.push(Tag)
                } else if self.depth > 0 && c == '}' {
                    self.pop()
                } else {
                    if self.depth > 0 && c == '{' {
                        self.push(Code)
                    }
                    return 0;
                }
            }
            Tag | Text if c == '{' => {
                self.push(Code);
                *js_value = false;
            }
            Tag if s.starts_with("/>") => {
                self.pop();
                *js_value = true;
                return 2;
            }
            Tag | TypeArgs if c == '<' => self.push(TypeArgs),
            TypeArgs if c == '>' => self.pop(),
            Tag if c == '>' => self.stack[self.depth] = Text,
            Tag if c == '\'' => self.stack[self.depth] = Single,
            Tag if c == '"' => self.stack[self.depth] = Double,
            Single if c == '\'' => self.stack[self.depth] = Tag,
            Double if c == '"' => self.stack[self.depth] = Tag,
            Text if s.starts_with("</") => {
                self.stack[self.depth] = Closing;
                return 2;
            }
            Text if c == '<' => self.push(Tag),
            Closing if c == '>' => {
                self.pop();
                *js_value = true
            }
            _ => {}
        }
        c.len_utf8()
    }
}

fn looks_like_tag(s: &str) -> bool {
    if s.starts_with('>') {
        return true;
    }
    if !s.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return false;
    }
    // Exclude common generic arrow declarations in TypeScript.
    let rest = s
        .trim_start_matches(|c: char| c.is_alphanumeric() || c == '_')
        .trim_start();
    !(rest.starts_with([',', '=']) || rest.starts_with("extends "))
}
