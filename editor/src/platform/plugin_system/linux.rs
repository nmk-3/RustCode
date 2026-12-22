use std::fs::File;
use std::io::Read;
use std::sync::OnceLock;

// Linux の仮想メモリの大きさ。Windows のコミット量とは同じ指標ではない。
// 常駐ページだけでなく、まだアクセスしていない割り当ての増加も追う。
pub(crate) fn process_memory() -> Option<usize> {
    static PAGE_SIZE: OnceLock<Option<usize>> = OnceLock::new();
    let page_size = (*PAGE_SIZE.get_or_init(|| {
        // SAFETY: sysconf は引数で指定したシステム設定の値を返す。
        usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok().filter(|&n| n > 0)
    }))?;
    let mut bytes = [0_u8; 256];
    let read = File::open("/proc/self/statm").ok()?.read(&mut bytes).ok()?;
    statm_bytes(&bytes[..read], page_size)
}

fn statm_bytes(input: &[u8], page_size: usize) -> Option<usize> {
    // 改行まで読めなければ、欠けた数字を成功と扱わない。
    if input.last() != Some(&b'\n') {
        return None;
    }
    let text = std::str::from_utf8(input).ok()?;
    let mut fields = text.split_ascii_whitespace();
    let size: usize = fields.next()?.parse().ok()?;
    let resident: usize = fields.next()?.parse().ok()?;
    if size == 0 || resident > size || page_size == 0 {
        return None;
    }
    size.checked_mul(page_size)
}

pub(crate) enum ClipboardError {
    Unavailable,
    TooLarge,
}

pub(crate) fn read_clipboard(max: usize) -> Result<String, ClipboardError> {
    let mut clipboard = arboard::Clipboard::new().map_err(|_| ClipboardError::Unavailable)?;
    match clipboard.get_text() {
        // arboard は取得前に長さを返さない。取得後に受け渡しの上限を適用する。
        Ok(text) if text.len() <= max => Ok(text),
        Ok(_) => Err(ClipboardError::TooLarge),
        Err(arboard::Error::ContentNotAvailable) => Ok(String::new()),
        Err(_) => Err(ClipboardError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statm_counts_virtual_bytes() {
        assert_eq!(statm_bytes(b"100 50 5 0 0 0 0\n", 4096), Some(409_600));
        assert_eq!(statm_bytes(b"100 50", 4096), None);
        assert_eq!(statm_bytes(b"0 0\n", 4096), None);
        assert_eq!(statm_bytes(b"2 3\n", 4096), None);
        assert_eq!(statm_bytes(b"2 1\n", usize::MAX), None);
        assert!(process_memory().is_some_and(|n| n > 0));
    }

    #[test]
    fn clipboard_is_unavailable_without_a_display_session() {
        // 並列テストに影響しないよう、実行前に画面接続の環境変数がないときだけ確認する。
        if ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "XDG_RUNTIME_DIR"]
            .iter()
            .any(|name| std::env::var_os(name).is_some())
        {
            return;
        }
        assert!(matches!(read_clipboard(16), Err(ClipboardError::Unavailable)));
    }

    #[test]
    fn local_clock_has_calendar_fields() {
        let time = super::super::local_now().unwrap();
        assert!((1..=12).contains(&time.month));
        assert!((1..=31).contains(&time.day));
        assert!(time.weekday <= 6);
    }
}

