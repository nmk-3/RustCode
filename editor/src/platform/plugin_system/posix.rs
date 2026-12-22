use std::mem::MaybeUninit;

use super::DateTime;

pub(crate) fn local_now() -> Option<DateTime> {
    let mut out = MaybeUninit::<libc::tm>::uninit();
    // SAFETY: time は書込先なしで現在時刻を返し、localtime_r は成功時に tm を初期化する。
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    if now == -1 || unsafe { libc::localtime_r(&now, out.as_mut_ptr()) }.is_null() {
        return None;
    }
    let out = unsafe { out.assume_init() };
    Some(DateTime {
        year: out.tm_year.checked_add(1900)?.try_into().ok()?,
        month: out.tm_mon.checked_add(1)?.try_into().ok()?,
        weekday: out.tm_wday.try_into().ok()?,
        day: out.tm_mday.try_into().ok()?,
        hour: out.tm_hour.try_into().ok()?,
        minute: out.tm_min.try_into().ok()?,
        second: out.tm_sec.try_into().ok()?,
    })
}
