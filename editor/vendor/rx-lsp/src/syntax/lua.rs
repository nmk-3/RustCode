use super::Result;

// Lua patterns have their own escape character and no alternation or
// braced counts. %b consumes two delimiter bytes, %f consumes a set.
pub(super) fn validate(s: &str) -> Result {
    let mut chars = s.char_indices();
    let mut captures = Vec::new();
    let mut finished = [false; 32];
    let mut count = 0;
    let mut class = None;
    while let Some((at, c)) = chars.next() {
        if let Some(first) = class {
            if c == '%' {
                chars.next();
            } else if c == ']' && at != first {
                class = None
            }
            continue;
        }
        match c {
            '%' => match chars.next() {
                None => return Err((at, "Lua の % の後に文字が必要です")),
                Some((_, 'b')) => {
                    if chars.as_str().len() < 2 {
                        return Err((at, "%b の後に開始・終了の2バイトが必要です"));
                    }
                    if chars.next().unwrap().1.is_ascii() {
                        chars.next();
                    }
                }
                Some((_, 'f')) if !chars.as_str().starts_with('[') => {
                    return Err((at, "%f の後に文字集合が必要です"))
                }
                Some((_, d @ '0'..='9')) if d == '0' || !finished[d as usize - '1' as usize] => {
                    return Err((at, "存在しないキャプチャの参照です"))
                }
                _ => {}
            },
            '[' => {
                if chars.as_str().starts_with('^') {
                    chars.next();
                }
                class = Some(s.len() - chars.as_str().len())
            }
            '(' => {
                if count == finished.len() {
                    return Err((at, "Lua のキャプチャは32個までです"));
                }
                captures.push((at, count));
                count += 1;
            }
            ')' => {
                let Some((_, id)) = captures.pop() else {
                    return Err((at, "対応する開き括弧がありません"));
                };
                finished[id] = true;
            }
            _ => {}
        }
    }
    if let Some(first) = class {
        let i = first - 1;
        return Err((
            if s.as_bytes()[i] == b'^' { i - 1 } else { i },
            "文字集合を ] で閉じてください",
        ));
    }
    if let Some((i, _)) = captures.pop() {
        return Err((i, "キャプチャを ) で閉じてください"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lua_patterns() {
        for s in [
            "%b()",
            "%f[%a]%w+",
            "(%d+)%s+%1",
            "%(.-%)",
            "[]a]",
            "[%-]",
            "a{5,1}",
        ] {
            assert!(validate(s).is_ok(), "{s}");
        }
        for s in ["%", "%b[", "%fabc", "%0", "%2", "(", "[x", "[^]"] {
            assert!(validate(s).is_err(), "{s}");
        }
    }
}
