//! `now(format)` のためのローカル時刻と書式化。

use crate::platform::plugin_system::DateTime;
pub(super) use crate::platform::plugin_system::local_now;

/// strftime 風の書式: %Y %y %m %d %H %M %S %a %A %%。それ以外はそのまま出す。
pub(super) fn format(t: &DateTime, format: &str) -> String {
    const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const FULL_WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let weekday = WEEKDAYS[usize::from(t.weekday) % 7];
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('Y') => out += &format!("{:04}", t.year),
            Some('y') => out += &format!("{:02}", t.year % 100),
            Some('m') => out += &format!("{:02}", t.month),
            Some('d') => out += &format!("{:02}", t.day),
            Some('H') => out += &format!("{:02}", t.hour),
            Some('M') => out += &format!("{:02}", t.minute),
            Some('S') => out += &format!("{:02}", t.second),
            Some('a') => out += &crate::i18n::t_dyn(weekday),
            Some('A') => {
                out += &crate::i18n::t_dyn(FULL_WEEKDAYS[usize::from(t.weekday) % 7]);
            }
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_english_dates() {
        let t = DateTime { year: 2026, month: 1, weekday: 4, day: 5, hour: 9, minute: 3, second: 7 };
        assert_eq!(format(&t, "%Y-%m-%d (%a) %H:%M:%S"), "2026-01-05 (Thu) 09:03:07");
        assert_eq!(format(&t, "%A %y %% %q %"), "Thursday 26 % %q %");
    }
}
