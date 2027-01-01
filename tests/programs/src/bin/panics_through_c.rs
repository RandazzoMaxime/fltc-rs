//! A panic that passes through functions of C drops what the frames on both sides have.

struct Said(&'static str);
impl Drop for Said {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}

type Order = unsafe extern "C-unwind" fn(*const u64, *const u64) -> i32;
unsafe extern "C-unwind" {
    fn qsort(base: *mut u64, n: usize, size: usize, order: Order);
}

unsafe extern "C-unwind" fn order(_: *const u64, _: *const u64) -> i32 {
    let _here = Said("the one that C calls");
    panic!("in order")
}

fn by_name(v: &mut [u64]) {
    let _here = Said("the frame that calls C");
    let _also = String::from("something to free");
    // SAFETY: the pointer and the sizes are those of `v`.
    unsafe { qsort(v.as_mut_ptr(), v.len(), 8, order) };
    println!("{v:?}");
}

fn by_pointer(f: unsafe extern "C-unwind" fn(*mut u64, usize, usize, Order), v: &mut [u64]) {
    let _here = Said("the frame that calls a pointer");
    // SAFETY: as above.
    unsafe { f(v.as_mut_ptr(), v.len(), 8, order) };
    println!("{v:?}");
}

#[inline(always)]
fn inlined(v: &mut [u64]) {
    by_name(v);
}

fn main() {
    for _ in 0..2 {
        let r = std::panic::catch_unwind(|| {
            let _outer = Said("outer");
            inlined(&mut [2, 1]);
        });
        println!("{}", r.is_err());
    }
    let f = std::hint::black_box(qsort as unsafe extern "C-unwind" fn(*mut u64, usize, usize, Order));
    println!("{}", std::panic::catch_unwind(|| by_pointer(f, &mut [2, 1])).is_err());
}
