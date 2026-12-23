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
