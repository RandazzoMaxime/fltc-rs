//! Space on the disk, for `cargo-ftlr` and the compiler: an image takes some GB, and a full disk would stop
//! much more than that.

use std::ffi::{CString, c_char, c_int};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

unsafe extern "C" {
    fn statvfs(path: *const c_char, out: *mut [u64; 32]) -> c_int;
}

/// The bytes that others than root can still write where `dir` is; 0 if that cannot be told.
pub fn free(dir: &Path) -> u64 {
    let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else { return 0 };
    let mut s = [0; 32];
    // SAFETY: a string that ends, and more room than the struct takes. The fields are `f_frsize` and `f_bavail`.
    if unsafe { statvfs(path.as_ptr(), &mut s) } == 0 { s[4].saturating_mul(s[1]) } else { 0 }
}

/// The bytes that a file takes, which for an image with holes are fewer than its length; 0 without one.
pub fn used(file: &Path) -> u64 {
    std::fs::metadata(file).map_or(0, |m| m.blocks() * 512)
}

/// How much has to be free to write a file of about `expected` bytes: an eighth more, as that is a guess,
/// and 1 GB that stay free for others.
pub fn needed(expected: u64) -> u64 {
    expected + expected / 8 + (1 << 30)
}
