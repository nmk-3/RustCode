//! Native virtual-memory accounting for the Rhai growth limit.
use std::mem::{MaybeUninit, size_of};

pub(crate) fn process_memory() -> Option<usize> {
    let mut info = MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: proc_pidinfo may write at most the given size to this stack allocation.
    // Read the initialized structure only when the kernel supplies the full record.
    let written = unsafe {
        libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, info.as_mut_ptr().cast(), size)
    };
    if written != size { return None; }
    let size = unsafe { info.assume_init() }.pti_virtual_size;
    usize::try_from(size).ok().filter(|&size| size > 0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn memory_and_clock_are_available() {
        assert!(super::process_memory().is_some_and(|n| n > 0));
        let time = super::super::local_now().unwrap();
        assert!((1..=12).contains(&time.month));
        assert!(time.weekday <= 6);
    }
}
