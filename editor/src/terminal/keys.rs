//! キー入力をシェルへ送るバイト列に変換する。
use eframe::egui::{Key, Modifiers};

/// 文字として届かないキー(と Ctrl+文字)を変換する。通常の文字は Text イベントで届く。
pub fn encode_key(key: Key, modifiers: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    let ctrl = modifiers.ctrl;
    let alt = modifiers.alt;
    let shift = modifiers.shift;
    // xterm の修飾キー番号。
    let code = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);

    // 矢印など: CSI 1;m X
    let cursor = |letter: char| {
        if code > 1 {
            format!("\x1b[1;{code}{letter}")
        } else if app_cursor {
            format!("\x1bO{letter}")
        } else {
            format!("\x1b[{letter}")
        }
    };
    // Delete など: CSI n;m ~
    let tilde = |n: u8| if code > 1 { format!("\x1b[{n};{code}~") } else { format!("\x1b[{n}~") };
    let ss3 = |letter: char| if code > 1 { format!("\x1b[1;{code}{letter}") } else { format!("\x1bO{letter}") };
    let prefixed = |s: &str| if alt { format!("\x1b{s}") } else { s.to_owned() };

    let text = match key {
        Key::Enter if ctrl => "\n".to_owned(),
        Key::Enter => prefixed("\r"),
        // ConPTY は 0x08 を Ctrl+Backspace、0x7f を Backspace と解釈する。
        Key::Backspace if ctrl => prefixed("\x08"),
        Key::Backspace => prefixed("\x7f"),
        Key::Tab if shift => "\x1b[Z".to_owned(),
        Key::Tab => "\t".to_owned(),
        Key::Escape => "\x1b".to_owned(),
        Key::ArrowUp => cursor('A'),
        Key::ArrowDown => cursor('B'),
        Key::ArrowRight => cursor('C'),
        Key::ArrowLeft => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => ss3('P'),
        Key::F2 => ss3('Q'),
        Key::F3 => ss3('R'),
        Key::F4 => ss3('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        // AltGr(Ctrl+Alt)は文字入力に使われるので除く。
        _ if ctrl && !alt => return control_code(key).map(|b| vec![b]),
        _ => return None,
    };
    Some(text.into_bytes())
}

fn control_code(key: Key) -> Option<u8> {
    match key {
        Key::Space => Some(0),
        Key::OpenBracket => Some(0x1b),
        Key::Backslash => Some(0x1c),
        Key::CloseBracket => Some(0x1d),
        Key::Num6 => Some(0x1e),
        Key::Slash | Key::Minus => Some(0x1f),
        _ => match key.name().as_bytes() {
            [letter @ b'A'..=b'Z'] => Some(letter - b'A' + 1),
            _ => None,
        },
    }
}

/// 貼り付ける文字列を変換する。改行は Enter と同じ CR にする。
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        // 本文中の終了マーカーで抜け出せないように ESC を取り除く。
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
    } else {
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> Option<Vec<u8>> {
        encode_key(key, modifiers, false)
    }

    #[test]
    fn editing_and_cursor_keys() {
        let none = Modifiers::NONE;
        assert_eq!(key(Key::Enter, none).unwrap(), b"\r");
        assert_eq!(key(Key::Backspace, none).unwrap(), b"\x7f");
        assert_eq!(key(Key::ArrowUp, none).unwrap(), b"\x1b[A");
        assert_eq!(encode_key(Key::ArrowUp, none, true).unwrap(), b"\x1bOA");
        assert_eq!(key(Key::ArrowLeft, Modifiers::CTRL).unwrap(), b"\x1b[1;5D");
        assert_eq!(key(Key::Delete, none).unwrap(), b"\x1b[3~");
        assert_eq!(key(Key::Tab, Modifiers::SHIFT).unwrap(), b"\x1b[Z");
        assert_eq!(key(Key::F5, none).unwrap(), b"\x1b[15~");
    }

    #[test]
    fn control_letters_but_not_plain_text() {
        assert_eq!(key(Key::L, Modifiers::CTRL).unwrap(), [12]);
        assert_eq!(key(Key::A, Modifiers::CTRL).unwrap(), [1]);
        assert_eq!(key(Key::Space, Modifiers::CTRL).unwrap(), [0]);
        assert_eq!(key(Key::A, Modifiers::NONE), None);
        assert_eq!(key(Key::Space, Modifiers::NONE), None);
        assert_eq!(key(Key::Q, Modifiers::CTRL | Modifiers::ALT), None);
        assert_eq!(key(Key::Num1, Modifiers::CTRL), None);
    }

    #[test]
    fn paste_uses_carriage_returns_and_brackets() {
        assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc");
        assert_eq!(encode_paste("日本\x1b[201~", true), "\x1b[200~日本[201~\x1b[201~".as_bytes());
    }
}
