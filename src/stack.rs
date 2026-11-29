//! How much of the running thread's stack is left, so that procedures
//! that call one another deeply fail with an error, rather than overflow
//! the stack, which aborts the process. A script may run on any thread,
//! and threads' stacks differ in size, so a fixed limit on how deep calls
//! nest can't be safe on every one.

/// The least stack a call of a procedure must leave, in bytes: room for
/// one call's own frames, which are largest in a debug build, and for
/// reporting the error
pub const MARGIN: usize = 128 * 1024;

/// Give the lowest address of the running thread's stack, which grows
/// down towards it.
///
/// # Returns
///
/// The address, or None where it can't be found.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn low_bound() -> Option<usize> {
    let mut attr = std::mem::MaybeUninit::<libc::pthread_attr_t>::uninit();
    let mut addr: *mut libc::c_void = std::ptr::null_mut();
    let mut size: libc::size_t = 0;
    // SAFETY: pthread_getattr_np() fills in the attributes of the calling
    // thread, which pthread_attr_getstack() reads and
    // pthread_attr_destroy() frees; each is given only valid pointers
    unsafe {
        if libc::pthread_getattr_np(libc::pthread_self(), attr.as_mut_ptr())
            != 0
        {
            return None;
        }
        let got =
            libc::pthread_attr_getstack(attr.as_ptr(), &mut addr, &mut size);
        libc::pthread_attr_destroy(attr.as_mut_ptr());
        if got != 0 {
            return None;
        }
    }
    Some(addr as usize)
}

/// Give the lowest address of the running thread's stack, which isn't
/// known here, so that only the limit on how deep calls nest applies.
///
/// # Returns
///
/// None.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn low_bound() -> Option<usize> {
    None
}

/// Say how much of the running thread's stack is left.
///
/// # Arguments
///
/// * `low` - The lowest address of its stack, from low_bound()
///
/// # Returns
///
/// The bytes between the current frame and the end of the stack.
#[inline(never)]
pub fn left(low: usize) -> usize {
    let here = 0u8;
    (std::ptr::addr_of!(here) as usize).saturating_sub(low)
}
