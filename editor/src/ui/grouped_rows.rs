//! 見出し1行と項目のまとまりから、スクロール範囲内の行だけを取り出す。
use std::ops::Range;

/// 各グループに見出しの行番号を設定し、表示する項目数を受け取る。
pub(crate) fn index_rows<T>(groups: &mut [T], mut index: impl FnMut(&mut T, usize) -> usize) -> usize {
    let mut next = 0;
    for group in groups {
        next += 1 + index(group, next);
    }
    next
}

/// (グループ番号, 項目番号)。項目番号が None なら見出し。
/// range は index_rows が返した行数の範囲内。全行分の配列は作らない。
pub(crate) fn visible_rows<T>(
    groups: &[T],
    range: Range<usize>,
    first_row: impl Fn(&T) -> usize,
) -> impl Iterator<Item = (usize, Option<usize>)> {
    let mut group = groups.partition_point(|g| first_row(g) <= range.start).saturating_sub(1);
    range.map(move |row| {
        if groups.get(group + 1).is_some_and(|next| first_row(next) == row) {
            group += 1;
        }
        (group, (row - first_row(&groups[group])).checked_sub(1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_visible_range_matches_the_flattened_rows() {
        // A header with children, a collapsed header, then another expanded header.
        let mut groups = [(usize::MAX, 3), (usize::MAX, 0), (usize::MAX, 2)];
        let row_count = index_rows(&mut groups, |g, row| {
            g.0 = row;
            g.1
        });
        assert_eq!(groups.map(|g| g.0), [0, 4, 5]);
        let expected = [
            (0, None), (0, Some(0)), (0, Some(1)), (0, Some(2)),
            (1, None), (2, None), (2, Some(0)), (2, Some(1)),
        ];
        assert_eq!(row_count, expected.len());
        for from in 0..=row_count {
            for to in from..=row_count {
                assert_eq!(visible_rows(&groups, from..to, |g| g.0).collect::<Vec<_>>(), expected[from..to]);
            }
        }
        assert_eq!(visible_rows::<(usize, usize)>(&[], 0..0, |g| g.0).next(), None);
    }
}
