//! Mapped file pages out of the process's working set.
//!
//! Long passes over decoded PCM read through memory maps; on Unix the
//! `pcm` crate drops the pages behind them with `madvise`. On Windows a
//! touched page of a mapped file stays in the process's working set until
//! Windows trims it, so a GUI session that rendered and checked eight dubs
//! held gigabytes of decoded audio. `VirtualUnlock` on a range that is not
//! locked removes its pages from the working set (they stay in the file
//! cache and are read back from there when touched again).

/// Takes the pages of `bytes` out of this process's working set (Windows);
/// a no-op elsewhere (Unix uses `madvise` in the `pcm` crate).
pub fn release_from_working_set(bytes: &[u8]) {
    #[cfg(windows)]
    win::release(bytes);
    #[cfg(not(windows))]
    let _ = bytes;
}

#[cfg(windows)]
mod win {
    #![allow(
        unsafe_code,
        reason = "VirtualUnlock on a mapped range this process owns"
    )]

    use windows_sys::Win32::System::Memory::VirtualUnlock;

    pub(super) fn release(bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        // SAFETY: the range is a live borrow of mapped memory; VirtualUnlock
        // only changes residency, never the contents. It reports
        // ERROR_NOT_LOCKED for pages that were not locked, after removing
        // them from the working set: that is the purpose here.
        unsafe {
            VirtualUnlock(bytes.as_ptr().cast(), bytes.len());
        }
    }
}
