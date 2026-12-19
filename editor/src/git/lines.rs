//! 行(や単語)の並びの差分。Myers 法の、メモリを使わない分割版。
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use super::{LineMarker, MarkerKind};

/// 置き換えられた区間。`old` の区間が `new` の区間になった(どちらかは空のことがある)。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// これより大きく違う区間は、細かく調べずに「全部置き換え」にする。
const MAX_COST: usize = 2000;

pub fn diff<T: Eq + Hash>(old: &[T], new: &[T]) -> Vec<Hunk> {
    // 要素を番号にして、比較を速くする。
    let mut ids: HashMap<&T, u32> = HashMap::new();
    let mut intern = |item| {
        let next = ids.len() as u32;
        *ids.entry(item).or_insert(next)
    };
    let a: Vec<u32> = old.iter().map(&mut intern).collect();
    let b: Vec<u32> = new.iter().map(&mut intern).collect();

    // 相手側にない要素は、調べるまでもなく変更。先に除くと、まるごと違う内容でも速い。
    let mut side = vec![0u8; ids.len()];
    a.iter().for_each(|&x| side[x as usize] |= 1);
    b.iter().for_each(|&x| side[x as usize] |= 2);
    let common = |v: &[u32]| -> (Vec<u32>, Vec<usize>) {
        v.iter().enumerate().filter(|(_, x)| side[**x as usize] == 3).map(|(i, x)| (*x, i)).unzip()
    };
    let (fa, ia) = common(&a);
    let (fb, ib) = common(&b);
    let mut kept_a = vec![false; fa.len()];
    let mut kept_b = vec![false; fb.len()];
    compare(&fa, &fb, 0, 0, &mut kept_a, &mut kept_b);

    let mut changed_a = vec![true; a.len()];
    let mut changed_b = vec![true; b.len()];
    for (&i, kept) in ia.iter().zip(kept_a) {
        changed_a[i] = !kept;
    }
    for (&j, kept) in ib.iter().zip(kept_b) {
        changed_b[j] = !kept;
    }

    let mut hunks = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && !changed_a[i] && !changed_b[j] {
            i += 1;
            j += 1;
            continue;
        }
        let (start_a, start_b) = (i, j);
        while i < a.len() && changed_a[i] {
            i += 1;
        }
        while j < b.len() && changed_b[j] {
            j += 1;
        }
        if (start_a, start_b) == (i, j) {
            // 変更なしの要素の数は両側で同じなので、ここには来ない。来ても必ず進める。
            hunks.push(Hunk { old: i..a.len(), new: j..b.len() });
            break;
        }
        hunks.push(Hunk { old: start_a..i, new: start_b..j });
    }
    hunks
}

/// 一致した要素に印を付ける。
fn compare(a: &[u32], b: &[u32], at_a: usize, at_b: usize, kept_a: &mut [bool], kept_b: &mut [bool]) {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[prefix..], &b[prefix..]);
    let suffix = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[..a.len() - suffix], &b[..b.len() - suffix]);
    kept_a[at_a..at_a + prefix].fill(true);
    kept_b[at_b..at_b + prefix].fill(true);
    let (mid_a, mid_b) = (at_a + prefix, at_b + prefix);
    kept_a[mid_a + a.len()..mid_a + a.len() + suffix].fill(true);
    kept_b[mid_b + b.len()..mid_b + b.len() + suffix].fill(true);
    if a.is_empty() || b.is_empty() {
        return;
    }
    let Some((x, y)) = split_point(a, b) else { return };
    compare(&a[..x], &b[..y], mid_a, mid_b, kept_a, kept_b);
    compare(&a[x..], &b[y..], mid_a + x, mid_b + y, kept_a, kept_b);
}

/// 最短の編集手順の中ほどで通る点。両端から同時にたどって出会う場所を探す。
fn split_point(a: &[u32], b: &[u32]) -> Option<(usize, usize)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let delta = n - m;
    let odd = delta & 1 != 0;
    let max = (((n + m + 1) / 2) as usize).min(MAX_COST) as isize;
    let offset = max + 1;
    let at = |k: isize| (offset + k) as usize;
    let mut forward = vec![0isize; (2 * max + 3) as usize];
    let mut backward = forward.clone();
    // 片方を丸ごと返すと分割が進まないので、端の点は使わない。
    let inside = |x: isize, y: isize| {
        (0..=n).contains(&x) && (0..=m).contains(&y) && (x, y) != (0, 0) && (x, y) != (n, m)
    };
    for d in 0..=max {
        for k in (-d..=d).step_by(2) {
            let down = k == -d || (k != d && forward[at(k - 1)] < forward[at(k + 1)]);
            let mut x = if down { forward[at(k + 1)] } else { forward[at(k - 1)] + 1 };
            let mut y = x - k;
            let start = (x, y);
            while x < n && y >= 0 && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            forward[at(k)] = x;
            let other = delta - k;
            if odd && other.abs() < d && x + backward[at(other)] >= n && inside(start.0, start.1) {
                return Some((start.0 as usize, start.1 as usize));
            }
        }
        for k in (-d..=d).step_by(2) {
            let down = k == -d || (k != d && backward[at(k - 1)] < backward[at(k + 1)]);
            let mut x = if down { backward[at(k + 1)] } else { backward[at(k - 1)] + 1 };
            let mut y = x - k;
            while x < n && y >= 0 && y < m && a[(n - 1 - x) as usize] == b[(m - 1 - y) as usize] {
                x += 1;
                y += 1;
            }
            backward[at(k)] = x;
            let other = delta - k;
            if !odd && other.abs() <= d && x + forward[at(other)] >= n && inside(n - x, m - y) {
                return Some(((n - x) as usize, (m - y) as usize));
            }
        }
    }
    None
}

/// 行の差分。追加や削除だけの区間は、同じ意味のまま読みやすい位置にずらす。
pub fn diff_lines(old: &[&str], new: &[&str]) -> Vec<Hunk> {
    let mut hunks = diff(old, new);
    for i in 0..hunks.len() {
        // ずらしてよい範囲。隣の区間とは 1 行以上離しておく。
        let previous = i.checked_sub(1).map(|p| hunks[p].new.end);
        let next = hunks.get(i + 1).map(|h| h.new.start);
        let hunk = hunks[i].clone();
        let room_above = previous.map_or(hunk.new.start, |end| (hunk.new.start - end).saturating_sub(1));
        let room_below = match next {
            Some(start) => (start - hunk.new.end).saturating_sub(1),
            None => new.len() - hunk.new.end,
        };
        let (lines, range) = if hunk.old.is_empty() {
            (new, hunk.new.clone())
        } else if hunk.new.is_empty() {
            (old, hunk.old.clone())
        } else {
            continue;
        };
        let shift = slide(lines, range.clone(), range.start - room_above, range.end + room_below);
        let moved = |r: &Range<usize>| r.start.saturating_add_signed(shift)..r.end.saturating_add_signed(shift);
        hunks[i] = Hunk { old: moved(&hunk.old), new: moved(&hunk.new) };
    }
    hunks
}

/// `range` を `min..max` の中で、同じ結果になるまま上下にずらすときの移動量。
/// 空行で終わる位置があればそこ、なければ一番下。
fn slide(lines: &[&str], range: Range<usize>, min: usize, max: usize) -> isize {
    let (mut top, mut bottom) = (range.clone(), range.clone());
    while top.start > min && lines[top.start - 1] == lines[top.end - 1] {
        top = top.start - 1..top.end - 1;
    }
    while bottom.end < max && lines[bottom.start] == lines[bottom.end] {
        bottom = bottom.start + 1..bottom.end + 1;
    }
    let steps = bottom.start - top.start;
    let blank = (0..=steps).rev().find(|&s| lines[top.end - 1 + s].trim().is_empty());
    let target = top.start + blank.unwrap_or(steps);
    target as isize - range.start as isize
}

/// 表示上の行。末尾の改行の後ろは行に数えない。改行コードは含まない。
pub fn display_lines(text: &str) -> Vec<&str> {
    text.split_terminator('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect()
}

/// 行番号の横の印。行の数え方はエディターに合わせる(末尾の改行の後ろも 1 行)。
pub fn markers(base: &str, current: &str) -> Vec<LineMarker> {
    let old: Vec<&str> = base.split('\n').collect();
    let new: Vec<&str> = current.split('\n').collect();
    diff_lines(&old, &new)
        .into_iter()
        .map(|h| {
            if h.new.is_empty() {
                let line = h.new.start + 1;
                LineMarker { start: line, end: line, kind: MarkerKind::Deleted }
            } else {
                let kind = if h.old.is_empty() { MarkerKind::Added } else { MarkerKind::Modified };
                LineMarker { start: h.new.start + 1, end: h.new.end, kind }
            }
        })
        .collect()
}

/// 1 行の中の単語。英数字と空白はまとめ、それ以外(日本語や記号)は 1 文字ずつ。
fn words(line: &str) -> Vec<&str> {
    let class = |c: char| {
        if c.is_ascii_alphanumeric() || c == '_' {
            1
        } else if c.is_whitespace() {
            2
        } else {
            0
        }
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut previous = 0;
    for (i, c) in line.char_indices() {
        let now = class(c);
        if i > 0 && (now == 0 || now != previous) {
            out.push(&line[start..i]);
            start = i;
        }
        previous = now;
    }
    if start < line.len() {
        out.push(&line[start..]);
    }
    out
}

/// 変更された行の組で、違っている部分のバイト範囲。似ていない行どうしは空を返す
/// (行全体の色だけで十分なため)。
pub fn intraline(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    const MAX_BYTES: usize = 2000;
    let none = (Vec::new(), Vec::new());
    if old.len() > MAX_BYTES || new.len() > MAX_BYTES {
        return none;
    }
    let (a, b) = (words(old), words(new));
    let hunks = diff(&a, &b);
    let ranges = |tokens: &[&str], pick: fn(&Hunk) -> Range<usize>| {
        let mut ends = vec![0];
        for t in tokens {
            ends.push(ends[ends.len() - 1] + t.len());
        }
        let mut out: Vec<Range<usize>> = Vec::new();
        for hunk in &hunks {
            let r = pick(hunk);
            if r.is_empty() {
                continue;
            }
            let bytes = ends[r.start]..ends[r.end];
            match out.last_mut() {
                Some(last) if last.end == bytes.start => last.end = bytes.end,
                _ => out.push(bytes),
            }
        }
        out
    };
    let left = ranges(&a, |h| h.old.clone());
    let right = ranges(&b, |h| h.new.clone());
    let changed: usize = left.iter().map(Range::len).chain(right.iter().map(Range::len)).sum();
    // 半分より多く違うなら、別の行とみなす。
    if changed * 2 > old.len() + new.len() { none } else { (left, right) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `hunks` を当てると old が new になることと、残りが一致していることを確かめる。
    fn check(old: &[u8], new: &[u8], hunks: &[Hunk]) -> usize {
        let (mut i, mut j, mut cost) = (0, 0, 0);
        for h in hunks {
            assert_eq!(&old[i..h.old.start], &new[j..h.new.start], "{old:?} {new:?} {hunks:?}");
            (i, j) = (h.old.end, h.new.end);
            cost += h.old.len() + h.new.len();
        }
        assert_eq!(&old[i..], &new[j..], "{old:?} {new:?} {hunks:?}");
        cost
    }

    fn lcs(a: &[u8], b: &[u8]) -> usize {
        let mut row = vec![0; b.len() + 1];
        for x in a {
            let mut diagonal = 0;
            for (j, y) in b.iter().enumerate() {
                let up = row[j + 1];
                row[j + 1] = if x == y { diagonal + 1 } else { up.max(row[j]) };
                diagonal = up;
            }
        }
        row[b.len()]
    }

    #[test]
    fn random_sequences_give_a_minimal_diff() {
        let mut seed = 0x2545_f491_u64;
        let mut random = |limit: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % limit
        };
        for _ in 0..3000 {
            let alphabet = 1 + random(5);
            let a: Vec<u8> = (0..random(24)).map(|_| random(alphabet) as u8).collect();
            let b: Vec<u8> = (0..random(24)).map(|_| random(alphabet) as u8).collect();
            let cost = check(&a, &b, &diff(&a, &b));
            assert_eq!(cost, a.len() + b.len() - 2 * lcs(&a, &b), "{a:?} {b:?}");
        }
    }

    #[test]
    fn sliding_keeps_the_result_valid() {
        let mut seed = 0x9e37_79b9_u64;
        let mut random = |limit: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % limit
        };
        const WORDS: [&str; 3] = ["a", "", "}"];
        for _ in 0..3000 {
            let a: Vec<&str> = (0..random(14)).map(|_| WORDS[random(3) as usize]).collect();
            let b: Vec<&str> = (0..random(14)).map(|_| WORDS[random(3) as usize]).collect();
            let (mut i, mut j) = (0, 0);
            for h in diff_lines(&a, &b) {
                assert!(h.old.start >= i && h.new.start >= j, "{a:?} {b:?}");
                assert_eq!(a[i..h.old.start], b[j..h.new.start], "{a:?} {b:?}");
                (i, j) = (h.old.end, h.new.end);
            }
            assert_eq!(a[i..], b[j..], "{a:?} {b:?}");
        }
    }

    #[test]
    fn huge_unrelated_inputs_finish() {
        let old: Vec<String> = (0..30_000).map(|i| format!("old {i}")).collect();
        let new: Vec<String> = (0..30_000).map(|i| format!("new {i}")).collect();
        assert_eq!(diff(&old, &new), [Hunk { old: 0..30_000, new: 0..30_000 }]);
        // 共通の行だけを逆順にしたものでも打ち切れる。
        let reversed: Vec<String> = old.iter().rev().cloned().collect();
        let hunks = diff(&old, &reversed);
        assert!(!hunks.is_empty());
    }

    #[test]
    fn gutter_markers() {
        let m = |start, end, kind| LineMarker { start, end, kind };
        assert_eq!(markers("一\n二\n三\n", "一\n二\n三\n"), []);
        assert_eq!(markers("一\n二\n三\n", "一\n弐\n三\n"), [m(2, 2, MarkerKind::Modified)]);
        assert_eq!(markers("一\n三\n", "一\n二\n三\n"), [m(2, 2, MarkerKind::Added)]);
        assert_eq!(markers("一\n二\n三\n", "一\n三\n"), [m(2, 2, MarkerKind::Deleted)]);
        assert_eq!(markers("一\n二\n三", "一"), [m(2, 2, MarkerKind::Deleted)]);
        assert_eq!(markers("", "a"), [m(1, 1, MarkerKind::Modified)]);
    }

    #[test]
    fn a_block_is_reported_after_the_blank_line() {
        let old = ["fn a() {", "}", "", "fn c() {", "}"];
        let new = ["fn a() {", "}", "", "fn b() {", "}", "", "fn c() {", "}"];
        assert_eq!(diff_lines(&old, &new), [Hunk { old: 3..3, new: 3..6 }]);
    }

    #[test]
    fn intraline_ranges_are_on_char_boundaries() {
        let (old, new) = ("let 名前 = 値段 + 1;", "let 名称 = 値段 + 2;");
        let (left, right) = intraline(old, new);
        let pick = |s: &str, r: &[Range<usize>]| r.iter().map(|r| s[r.clone()].to_owned()).collect::<Vec<_>>();
        assert_eq!(pick(old, &left), ["前", "1"]);
        assert_eq!(pick(new, &right), ["称", "2"]);
        assert_eq!(intraline("全く違う行です", "abc def"), (vec![], vec![]));
    }
}
