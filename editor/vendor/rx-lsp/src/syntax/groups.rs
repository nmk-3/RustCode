use super::*;

impl<'a> Parser<'a> {
    pub(super) fn open(&mut self, i: usize) -> Result {
        let mut group = Group {
            open: i,
            verbose: self.verbose,
            repeatable: true,
        };
        if self.lang == Php && self.eat("*") {
            // PCRE2 start options and control verbs, e.g. (*UTF), (*SKIP).
            let Some((verb, _)) = self.rest().split_once(')') else {
                return Err((i, "PCRE の制御構文を ) で閉じてください"));
            };
            self.at += verb.len() + 1;
            return Ok(());
        }
        if matches!(self.lang, Php | Regex) {
            // Recursion or a subroutine call, e.g. (?R), (?1), (?-1), (?+1).
            let target = self.rest().strip_prefix('?').unwrap_or_default();
            let number = target.strip_prefix(['+', '-']).unwrap_or(target);
            let digits = number.bytes().take_while(u8::is_ascii_digit).count();
            let tail = if digits > 0 {
                &number[digits..]
            } else {
                target.strip_prefix('R').unwrap_or_default()
            };
            if tail.starts_with(')') {
                self.at = self.s.len() - tail.len() + 1;
                self.atom(true);
                return Ok(());
            }
        }
        if !self.eat("?") {
            self.captures += 1;
        } else if matches!(self.lang, C | Bash) {
            return Err((i, "POSIX ERE では (? から始まるグループを使用できません"));
        } else if self.eat(":") {
            // Non-capturing group.
        } else if self.eat("=") || self.eat("!") || self.eat("<=") || self.eat("<!") {
            if self.lang == Go {
                return Err((i, "Go の regexp は先読み・後読みをサポートしていません"));
            }
            if self.lang == Cpp && self.s[i..].starts_with("(?<") {
                return Err((i, "C++ の標準 ECMAScript 文法では後読みを使用できません"));
            }
            group.repeatable =
                self.lang != JS || (!self.unicode && !self.s[i..].starts_with("(?<"));
        } else if self.eat("P<") {
            if matches!(self.lang, JS | Java | CSharp | Ruby | Cpp) {
                return Err((i, "この言語では (?P<name>...) を使用できません"));
            }
            self.capture_name(i, '>')?;
        } else if self.eat("<") {
            if self.lang == Cpp {
                return Err((
                    i,
                    "C++ の標準 ECMAScript 文法では名前付きグループを使用できません",
                ));
            }
            if self.lang == Python {
                return Err((
                    i,
                    "Python の名前付きグループには (?P<name>...) を使用してください",
                ));
            }
            self.capture_name(i, '>')?;
        } else if matches!(self.lang, CSharp | Ruby | Php | Regex) && self.eat("'") {
            self.capture_name(i, '\'')?;
        } else if matches!(self.lang, Python | Php | Regex) && self.eat("P=") {
            let Some((name, _)) = self.rest().split_once(')') else {
                return Err((i, "グループの参照を ) で閉じてください"));
            };
            if self.lang == Python && !self.names.contains(name) {
                return Err((i, "参照先の名前付きグループがありません"));
            }
            if self.lang == Php {
                self.refs.push((i, name))
            }
            self.at += name.len() + 1;
            self.atom(true);
            return Ok(());
        } else if matches!(self.lang, Python | Ruby | Php | CSharp | Regex) && self.eat("#") {
            while let Some(c) = self.next() {
                if c == ')' {
                    return Ok(());
                }
                if c == '\\' && self.lang == Python {
                    self.next();
                }
            }
            return Err((i, "コメントを ) で閉じてください"));
        } else if self.eat(">") {
            if matches!(self.lang, JS | Go | Cpp) {
                return Err((i, "この言語はアトミックグループに対応していません"));
            }
        } else if self.lang == Python && self.eat("(") {
            let Some((condition, _)) = self.rest().split_once(')') else {
                return Err((i, "条件を ) で閉じてください"));
            };
            if let Ok(n) = condition.parse::<usize>() {
                if n > self.highest_ref.0 {
                    self.highest_ref = (n, i)
                }
                if n == 0 {
                    return Err((i, "条件で指定したキャプチャがありません"));
                }
            } else if !self.names.contains(condition) {
                return Err((i, "条件で指定したグループがありません"));
            }
            self.at += condition.len() + 1;
        } else if self.modifiers(i)? {
            return Ok(());
        }
        self.groups.push(group);
        self.atom(false);
        Ok(())
    }

    fn capture_name(&mut self, i: usize, close: char) -> Result {
        let Some((name, _)) = self.rest().split_once(close) else {
            return Err((i, "グループ名の終端がありません"));
        };
        let valid = match self.lang {
            Java => {
                name.starts_with(|c: char| c.is_ascii_alphabetic())
                    && name.bytes().all(|c| c.is_ascii_alphanumeric())
            }
            Go => name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
            Python | JS | Php => {
                // Leave escaped JS identifiers and non-ASCII identifier
                // categories to the host engine rather than guessing.
                (self.lang == JS && name.contains("\\u"))
                    || (!name.starts_with(|c: char| c.is_ascii_digit())
                        && name.chars().all(|c| {
                            !c.is_ascii()
                                || c.is_ascii_alphanumeric()
                                || c == '_'
                                || (c == '$' && self.lang == JS)
                        }))
            }
            _ => true,
        };
        if name.is_empty() || !valid {
            return Err((i, "無効なグループ名です"));
        }
        // ECMAScript permits repeated names in distinct alternatives.
        if !self.names.insert(name)
            && matches!(self.lang, Python | Java | JS | Php)
            && !self.duplicate_names
        {
            return Err((i, "同じグループ名が既に使われています"));
        }
        self.captures += 1;
        self.at += name.len() + 1;
        Ok(())
    }

    // Returns true for a standalone switch, false for a scoped group.
    fn modifiers(&mut self, i: usize) -> Result<bool> {
        let allowed = match self.lang {
            JS => "ims",
            Cpp => "",
            Go => "imsU",
            Python => "aiLmsux",
            Java => "idmsuxUc",
            CSharp => "imnsx",
            Php => "imsxJUanrXDS",
            _ => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ",
        };
        let mut add = true;
        let mut count = 0;
        let mut seen = [false; 128];
        let mut verbose = self.verbose;
        let start = self.at;
        while let Some(c) = self.rest().chars().next() {
            if c == '-' && add {
                add = false;
                self.at += 1;
                continue;
            }
            if !allowed.contains(c) {
                break;
            }
            if seen[c as usize] && self.lang == JS {
                return Err((i, "グループのフラグが重複しています"));
            }
            seen[c as usize] = true;
            if c == 'x' {
                verbose = add
            }
            count += 1;
            self.at += 1;
        }
        if count > 0 && self.eat(":") {
            self.verbose = verbose;
            return Ok(false);
        }
        // Java accepts an empty switch: (?) has no effect.
        if (count > 0 || self.lang == Java) && self.lang != JS && self.eat(")") {
            if self.lang == Python
                && (self.prev != Previous::Empty || !self.groups.is_empty() || !add)
            {
                return Err((i, "Python の全体フラグは式の先頭で指定してください"));
            }
            self.verbose = verbose;
            return Ok(true);
        }
        // Alphabetic PCRE extensions are options or explicit recursion.
        // Leave (?R), (?P>name), (?&name), (?C...) and conditionals alone.
        let ext = &self.s[start..];
        if self.lang == Php
            && ext.starts_with(|c: char| c.is_ascii_alphabetic())
            && !["R", "P>", "C"]
                .iter()
                .any(|prefix| ext.starts_with(prefix))
        {
            return Err((i, "PCRE のフラグが無効です"));
        }
        if matches!(self.lang, JS | Java | Python | Go | Cpp) {
            return Err((i, "この言語では使えないグループ構文です"));
        }
        // Other engines have extra group extensions (e.g. PCRE subroutines).
        self.at = start;
        Ok(false)
    }
}
