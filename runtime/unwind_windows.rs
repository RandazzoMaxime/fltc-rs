//! The unwinder that panics of Windows programs need: the functions of the Itanium ABI that Rust's
//! `panic_unwind` and personality call, on top of the unwinder of Windows, so that no libgcc is
//! linked. It follows the public model of GCC's `unwind-seh.c`.
//!
//! A panic is raised as an exception of Windows. While Windows looks for a handler, the personality
//! finds the block that catches it; then Windows leaves the frames, and each block for panics on the
//! way is entered, after which `_Unwind_Resume` goes on to the one that catches.
//!
//! This is a crate of its own with only `core`, for any program for Windows.

#![no_std]
#![allow(non_snake_case, clippy::missing_safety_doc)]

use core::ffi::c_void;
use core::ptr::null_mut;

/// The exception that a panic is, and the one that leaves the frames down to a block for panics.
const THROW: u32 = 0x2047_4343;
const LEAVE: u32 = 0x2147_4343;
const UNWINDING: u32 = 0x2 | 0x4;
const TARGET: u32 = 0x20;
const CONTINUE_SEARCH: i32 = 1;

const SEARCH_PHASE: i32 = 1;
const CLEANUP_PHASE: i32 = 2;
const HANDLER_FRAME: i32 = 4;
const HANDLER_FOUND: i32 = 6;
const INSTALL_CONTEXT: i32 = 7;
const CONTINUE_UNWIND: i32 = 8;

#[repr(C)]
pub struct Exception {
    pub class: u64,
    cleanup: Option<unsafe extern "C" fn(i32, *mut Exception)>,
    /// Unused, the frame that catches, where it goes on, and the second value that it gets.
    private: [usize; 4],
}

impl Exception {
    pub fn new(class: u64, cleanup: unsafe extern "C" fn(i32, *mut Exception)) -> Exception {
        Exception { class, cleanup: Some(cleanup), private: [0; 4] }
    }
}

#[repr(C)]
pub struct Record {
    code: u32,
    flags: u32,
    record: *mut Record,
    address: *mut c_void,
    count: u32,
    information: [usize; 15],
}

#[repr(C)]
struct Function {
    begin: u32,
    end: u32,
    unwind: u32,
}

#[repr(C)]
pub struct Dispatcher {
    control_pc: usize,
    image_base: usize,
    function: *const Function,
    establisher_frame: usize,
    target_ip: usize,
    context: *mut Context,
    handler: *const c_void,
    handler_data: *const c_void,
    history: *mut c_void,
}

/// The registers of a thread; only `rdx` is read and written here.
#[repr(C, align(16))]
pub struct Context([u64; 154]);
const RDX: usize = 0x88 / 8;

/// What the personality function is told of a frame.
#[repr(C)]
pub struct Frame {
    ip: usize,
    registers: [usize; 2],
    dispatcher: *mut Dispatcher,
}

pub type Personality = unsafe extern "C" fn(i32, i32, u64, *mut Exception, *mut Frame) -> i32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn RaiseException(code: u32, flags: u32, count: u32, arguments: *const usize);
    fn RtlUnwindEx(frame: usize, ip: usize, record: *mut Record, value: *mut c_void, context: *mut Context, history: *mut c_void) -> !;
}
// From the C library, which every program has.
unsafe extern "C" {
    fn abort() -> !;
}

/// Raises the panic. Comes back only if nothing catches it.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn _Unwind_RaiseException(exception: *mut Exception) -> i32 {
    // SAFETY: the caller's exception lives until something catches it.
    unsafe {
        (*exception).private = [0; 4];
        let argument = exception as usize;
        RaiseException(THROW, 0, 1, &argument);
    }
    5 // the end of the stack
}

/// Goes on with a panic at the end of a block for panics.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn _Unwind_Resume(exception: *mut Exception) -> ! {
    // SAFETY: the search has noted in the exception which frame catches it, and that frame is still there.
    unsafe {
        let [_, frame, ip, second] = (*exception).private;
        let mut information = [0; 15];
        information[..4].copy_from_slice(&[exception as usize, frame, ip, second]);
        let mut record = Record { code: THROW, flags: 0, record: null_mut(), address: null_mut(), count: 4, information };
        let mut context = Context([0; 154]);
        let mut history = [0u64; 32];
        RtlUnwindEx(frame, ip, &mut record, exception.cast(), &mut context, history.as_mut_ptr().cast())
    }
}

/// What Windows calls, through the personality function of Rust, for a frame with blocks for panics.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _GCC_specific_handler(record: *mut Record, frame: usize, context: *mut Context, dispatcher: *mut Dispatcher, personality: Personality) -> i32 {
    // SAFETY: Windows gives the record of the exception and of the frame, and the exceptions of
    // these codes are raised above, with an exception object first.
    unsafe {
        let (code, flags) = ((*record).code, (*record).flags);
        if code != THROW && code != LEAVE {
            return CONTINUE_SEARCH;
        }
        if flags & TARGET != 0 {
            // The frame that was looked for: Windows sets rax and goes on there.
            (*context).0[RDX] = (*record).information[3] as u64;
            return CONTINUE_SEARCH;
        }
        if code == LEAVE {
            return CONTINUE_SEARCH;
        }
        let exception = (*record).information[0] as *mut Exception;
        // A frame of others has claimed the panic, as `catch (...)` of C++ may: the blocks for panics
        // cannot go on to it, so that its unwinding passes by them.
        if flags & UNWINDING != 0 && (*exception).private[1] == 0 {
            return CONTINUE_SEARCH;
        }
        let mut told = Frame { ip: (*dispatcher).control_pc, registers: [0; 2], dispatcher };
        let ask = |phase: i32, told: &mut Frame| personality(1, phase, (*exception).class, exception, told);
        let history = (*dispatcher).history;
        if flags & UNWINDING == 0 {
            match ask(SEARCH_PHASE, &mut told) {
                CONTINUE_UNWIND => return CONTINUE_SEARCH,
                HANDLER_FOUND => {}
                _ => abort(),
            }
            if ask(CLEANUP_PHASE | HANDLER_FRAME, &mut told) != INSTALL_CONTEXT {
                abort();
            }
            (*exception).private = [0, frame, told.ip, told.registers[1]];
            (*record).count = 4;
            (&mut (*record).information)[1..4].copy_from_slice(&[frame, told.ip, told.registers[1]]);
            RtlUnwindEx(frame, told.ip, record, exception.cast(), context, history)
        }
        match ask(CLEANUP_PHASE, &mut told) {
            CONTINUE_UNWIND => CONTINUE_SEARCH,
            INSTALL_CONTEXT => {
                (*record).code = LEAVE;
                (*record).count = 4;
                (*record).information[3] = told.registers[1];
                // Its own room: the unwinding that called this goes on to read `context` when the
                // two meet.
                let mut scratch = Context([0; 154]);
                RtlUnwindEx(frame, told.ip, record, told.registers[0] as *mut c_void, &mut scratch, history)
            }
            _ => abort(),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn _Unwind_DeleteException(exception: *mut Exception) {
    // SAFETY: the caller owns the exception.
    unsafe {
        if let Some(cleanup) = (*exception).cleanup {
            cleanup(1, exception);
        }
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _Unwind_GetLanguageSpecificData(frame: *mut Frame) -> *const c_void {
    // SAFETY: the frame is the one that the personality was given.
    unsafe { (*(*frame).dispatcher).handler_data }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _Unwind_GetRegionStart(frame: *mut Frame) -> usize {
    // SAFETY: as above; the entry of the function is in the image.
    unsafe {
        let d = (*frame).dispatcher;
        (*d).image_base + (*(*d).function).begin as usize
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _Unwind_GetIPInfo(frame: *mut Frame, before: *mut i32) -> usize {
    // SAFETY: as above, and `before` is the caller's.
    unsafe {
        *before = 0;
        (*frame).ip
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _Unwind_GetIP(frame: *mut Frame) -> usize {
    // SAFETY: as above.
    unsafe { (*frame).ip }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _Unwind_SetIP(frame: *mut Frame, ip: usize) {
    // SAFETY: as above.
    unsafe { (*frame).ip = ip }
}
/// Only the two registers that a block for panics gets: rax and rdx.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _Unwind_SetGR(frame: *mut Frame, register: i32, value: usize) {
    // SAFETY: as above.
    unsafe {
        if let Some(r) = (&mut (*frame).registers).get_mut(register as usize) {
            *r = value;
        }
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _Unwind_GetGR(frame: *mut Frame, register: i32) -> usize {
    // SAFETY: as above.
    unsafe { (&(*frame).registers).get(register as usize).copied().unwrap_or(0) }
}
#[unsafe(no_mangle)]
pub extern "C" fn _Unwind_GetTextRelBase(_: *mut Frame) -> usize {
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn _Unwind_GetDataRelBase(_: *mut Frame) -> usize {
    0
}
