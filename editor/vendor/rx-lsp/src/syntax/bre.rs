use super::*;

impl Parser<'_> {
    /// POSIX basic regular expressions use escaped groups and intervals.
    /// Leave locale-specific rules and nonstandard extensions to libc.
    pub(super) fn bre(&mut self) -> Result {
        let mut open = Vec::new();
        let mut finished = [false; 10];
        let mut count = 0;
        while self.at < self.s.len() {
            let i = self.at;
            match self.next().unwrap() {
                '[' => self.class(i)?,
                '\\' => match self.next() {
                    Some('(') => {
                        count += 1;
                        open.push((i, count));
                    }
                    Some(')') => {
                        let Some((_, n)) = open.pop() else {
                            return Err((i, r"対応する \( がありません"));
                        };
                        if n < 10 {
                            finished[n] = true
                        }
                    }
                    Some(n @ '1'..='9') if !finished[n as usize - '0' as usize] => {
                        return Err((i, "参照先のキャプチャがありません"))
                    }
                    Some('{') => {
                        let Some((interval, _)) = self.rest().split_once(r"\}") else {
                            return Err((i, r"繰り返し回数を \} で閉じてください"));
                        };
                        if let Some((min, max)) = interval.split_once(',') {
                            if let (Ok(a), Ok(b)) = (min.parse::<u64>(), max.parse::<u64>()) {
                                if a > b {
                                    return Err((i, "繰り返し回数の下限が上限を超えています"));
                                }
                            }
                        }
                        self.at += interval.len() + 2
                    }
                    None => return Err((i, "エスケープの後に文字が必要です")),
                    _ => {}
                },
                _ => {}
            }
        }
        if let Some((i, _)) = open.pop() {
            return Err((i, r"グループを \) で閉じてください"));
        }
        Ok(())
    }
}
