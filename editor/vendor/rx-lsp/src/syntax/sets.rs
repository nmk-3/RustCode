//! ECMAScript Unicode sets (the v flag and HTML input pattern).
use super::*;

// An expression at a given bracket level is a union, an intersection or
// a subtraction. A range is permitted only as part of a union.
#[derive(Default)]
struct Set {
    open: usize,
    negative: bool,
    op: Option<char>,
    terms: usize,
    rhs: bool,
    range: bool,
}

impl Set {
    fn operator(&mut self, pos: usize, c: char) -> Result {
        if self.terms == 0
            || self.rhs
            || self.range
            || (self.op.is_none() && self.terms != 1)
            || self.op.is_some_and(|op| op != c)
        {
            return Err((pos, "集合演算の各項を [ ] で囲んでください"));
        }
        self.op = Some(c);
        self.rhs = true;
        Ok(())
    }
    fn operand(&mut self, pos: usize, range: bool) -> Result {
        if self.op.is_some() && (!self.rhs || range) {
            return Err((pos, "集合演算の項には単一の文字または集合が必要です"));
        }
        self.range |= range;
        self.terms += 1;
        self.rhs = false;
        Ok(())
    }
}

impl Parser<'_> {
    fn set_char(&mut self, i: usize, c: char) -> Result<Option<u32>> {
        if c == '\\' {
            return self.class_escape(i);
        }
        if "()[]{}/-|".contains(c)
            || ("!#$%&*+,.:;<=>?@^~".contains(c) && self.rest().starts_with(c))
        {
            return Err((i, "Unicode 集合内ではこの文字をエスケープしてください"));
        }
        Ok(Some(c as u32))
    }
    pub(super) fn unicode_set(&mut self, open: usize) -> Result {
        let mut parents = Vec::new();
        let mut set = Set {
            open,
            negative: self.eat("^"),
            ..Set::default()
        };
        while self.at < self.s.len() {
            let i = self.at;
            let c = self.next().unwrap();
            match c {
                ']' => {
                    if set.rhs {
                        return Err((i, "集合演算の右辺がありません"));
                    }
                    let Some(outer) = parents.pop() else {
                        return Ok(());
                    };
                    set = outer;
                }
                '[' => {
                    set.operand(i, false)?;
                    parents.push(set);
                    set = Set {
                        open: i,
                        negative: self.eat("^"),
                        ..Set::default()
                    };
                }
                '&' if self.eat("&") => set.operator(i, '&')?,
                '-' if self.eat("-") => set.operator(i, '-')?,
                _ => {
                    let a = self.set_char(i, c)?;
                    if set.negative && self.s[i..self.at].starts_with(r"\q{") {
                        let choices = &self.s[i + 3..self.at - 1];
                        if !choices.contains('\\')
                            && choices.split('|').any(|w| w.chars().count() != 1)
                        {
                            return Err((i, "複数文字を含む集合は否定できません"));
                        }
                    }
                    let dash = self.at;
                    let is_range = !self.rest().starts_with("--") && self.eat("-");
                    if is_range {
                        let end = self.next().ok_or((dash, "文字範囲の終端がありません"))?;
                        let b = self.set_char(dash + 1, end)?;
                        let (Some(a), Some(b)) = (a, b) else {
                            return Err((dash, "文字範囲の端には単一の文字が必要です"));
                        };
                        if a > b {
                            return Err((dash, "文字範囲の開始文字が終了文字を超えています"));
                        }
                    }
                    set.operand(i, is_range)?;
                }
            }
        }
        Err((set.open, "文字クラスを ] で閉じてください"))
    }
}
