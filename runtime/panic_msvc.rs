//! The panic runtime of `-msvc`, which stands where `panic_unwind` is: that of `std` uses the
//! exceptions of Microsoft's C++ there, with funclets, which ftlr does not make. A panic is the same
//! as with `-gnu`, see `unwind_windows.rs`, and its personality function is here, as `std` has only
//! a stub for `-msvc`. The frames of others, C++ among them, let it pass, and an exception of others
//! passes through these.
//!
//! This is a crate of its own with `core` and `alloc`, for `x86_64-pc-windows-msvc`.

#![no_std]
#![panic_runtime]
#![allow(internal_features, non_snake_case, clippy::missing_safety_doc)]
#![feature(panic_runtime, std_internals, rustc_attrs, lang_items)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::panicking::PanicPayload;
use core::any::Any;
use core::ptr;

use ftl_unwind as uw;

/// `MOZ\0RUST`, as the panics of other copies of `std` have it, too.
const CLASS: u64 = u64::from_ne_bytes(*b"MOZ\0RUST");
/// Its address tells this copy of `std` from others.
static CANARY: u8 = 0;

#[repr(C)]
struct Panic {
    exception: uw::Exception,
    canary: *const u8,
    cause: Box<dyn Any + Send>,
}

unsafe extern "Rust" {
    #[rustc_std_internal_symbol]
    safe fn __rust_drop_panic() -> !;
    #[rustc_std_internal_symbol]
    safe fn __rust_foreign_exception() -> !;
    #[rustc_std_internal_symbol]
    safe fn __rust_cross_instance_exception() -> !;
}

#[rustc_std_internal_symbol]
pub fn __rust_start_panic(payload: &mut dyn PanicPayload) -> u32 {
    let panic = Box::new(Panic { exception: uw::Exception::new(CLASS, cleanup), canary: &CANARY, cause: payload.take_box() });
    // SAFETY: the object lives until the block that catches it takes it back.
    return unsafe { uw::_Unwind_RaiseException(Box::into_raw(panic).cast()) as u32 };

    unsafe extern "C" fn cleanup(_: i32, exception: *mut uw::Exception) {
        // SAFETY: only panics of this crate have this function.
        drop(unsafe { Box::from_raw(exception.cast::<Panic>()) });
        __rust_drop_panic();
    }
}

#[rustc_std_internal_symbol]
pub unsafe fn __rust_panic_cleanup(payload: *mut u8) -> Box<dyn Any + Send + 'static> {
    let exception = payload.cast::<uw::Exception>();
    // SAFETY: a block that catches gets the exception that `_Unwind_RaiseException` was given. Only
    // what the class says to be there is read.
    unsafe {
        if (*exception).class != CLASS {
            uw::_Unwind_DeleteException(exception);
            __rust_foreign_exception();
        }
        let panic = exception.cast::<Panic>();
        if !ptr::eq((&raw const (*panic).canary).read(), &CANARY) {
            __rust_cross_instance_exception();
        }
        Box::from_raw(panic).cause
    }
}

/// What the frames with blocks for panics name in `.xdata`.
#[lang = "ftl_personality"]
unsafe extern "C" fn personality(record: *mut uw::Record, frame: usize, context: *mut uw::Context, dispatcher: *mut uw::Dispatcher) -> i32 {
    // SAFETY: these are what Windows gave.
    unsafe { uw::_GCC_specific_handler(record, frame, context, dispatcher, decide) }
}

/// Reads what `ftl-x64` writes: the parts of a function, each with its block for panics, if it has one.
unsafe extern "C" fn decide(_: i32, actions: i32, _: u64, exception: *mut uw::Exception, frame: *mut uw::Frame) -> i32 {
    const SEARCH: i32 = 1;
    const HANDLER_FOUND: i32 = 6;
    const INSTALL_CONTEXT: i32 = 7;
    const CONTINUE: i32 = 8;
    // SAFETY: the table is that of the function of this frame, and well formed.
    unsafe {
        // No start of the blocks and no types, then the length of the entries, all as ULEB128.
        let mut at = uw::_Unwind_GetLanguageSpecificData(frame).cast::<u8>().add(3);
        let mut number = || {
            let (mut n, mut shift) = (0usize, 0);
            loop {
                let byte = *at;
                at = at.add(1);
                n |= usize::from(byte & 0x7f) << shift;
                shift += 7;
                if byte < 0x80 {
                    return (n, at);
                }
            }
        };
        let (length, from) = number();
        let end = from.add(length);
        let mut before = 0;
        // The call is before the address that it returns to.
        let start = uw::_Unwind_GetRegionStart(frame);
        let ip = uw::_Unwind_GetIPInfo(frame, &mut before) - 1 - start;
        loop {
            let (first, _) = number();
            let (size, _) = number();
            let (pad, _) = number();
            let (action, next) = number();
            if ip.wrapping_sub(first) < size {
                if pad == 0 || actions & SEARCH != 0 && action == 0 {
                    return CONTINUE;
                }
                if actions & SEARCH != 0 {
                    return HANDLER_FOUND;
                }
                uw::_Unwind_SetGR(frame, 0, exception as usize);
                uw::_Unwind_SetGR(frame, 1, 0);
                uw::_Unwind_SetIP(frame, start + pad);
                return INSTALL_CONTEXT;
            }
            if next >= end {
                return CONTINUE;
            }
        }
    }
}
