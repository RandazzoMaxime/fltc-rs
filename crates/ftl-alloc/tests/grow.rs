//! Large blocks keep what is in them when they grow, also where the kernel refuses to move their pages.
#![cfg(target_os = "linux")]

use std::alloc::{GlobalAlloc, Layout};

use ftl_alloc::Alloc;

unsafe extern "C" {
    fn madvise(at: *mut u8, len: usize, advice: i32) -> i32;
}

/// Two parts with different flags are two mappings, and the kernel moves only one at a time.
const DONTDUMP: i32 = 16;

fn grows(is_split: bool) {
    let (small, large) = (16 << 20, 64 << 20);
    let layout = Layout::from_size_align(small, 16).unwrap();
    // SAFETY: the block is used within its size, and given back with what it was made with.
    unsafe {
        let p = Alloc.alloc(layout);
        for k in (0..small).step_by(4096) {
            p.add(k).cast::<usize>().write(k + 1);
        }
        if is_split {
            assert_eq!(madvise(p.add(small / 2), small / 2, DONTDUMP), 0);
        }
        let q = Alloc.realloc(p, layout, large);
        assert!(!q.is_null());
        assert!((0..small).step_by(4096).all(|k| q.add(k).cast::<usize>().read() == k + 1));
        // All of it can be used.
        for k in (small..large).step_by(4096) {
            q.add(k).write(1);
        }
        Alloc.dealloc(q, Layout::from_size_align(large, 16).unwrap());
    }
}

#[test]
fn large_blocks_keep_what_is_in_them() {
    grows(false);
    grows(true);
}
