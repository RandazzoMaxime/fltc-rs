//! What Windows reads when a panic or a debugger goes through a function: `.pdata` has where each
//! function is, and `.xdata` how its caller's registers are found, and after that, for those with
//! blocks for panics, what the personality function reads.
//!
//! The frame register of Windows may be up to 240 bytes above what its offsets count from. rbp is
//! said to be that far up, so that registers saved below rbp have such offsets: to the unwinder it is
//! as if 240 bytes were allocated after `push rbp` and rbp then set to the top of them.

use crate::Code;
use crate::unwind::lsda;

const PUSH: u8 = 0;
const ALLOC_LARGE: u8 = 1;
const SET_FRAME: u8 = 3;
const SAVE: u8 = 4;
const SAVE_XMM: u8 = 8;
const RBP: u8 = 5;
const BELOW: u32 = 240;
/// Whether the handler is called when a handler is looked for, and when frames are left.
const HANDLERS: u8 = 3 << 3;

/// The record for one function. Returns where the address of the personality function is in it.
pub fn record(out: &mut Vec<u8>, code: &Code) -> Option<u32> {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    let pads = !code.pads.is_empty();
    let prolog = code.prolog;
    let mut codes = vec![];
    let mut op = |at: u8, what: u8, info: u8, more: Option<u32>| {
        codes.extend([at, what | info << 4]);
        if let Some(n) = more {
            codes.extend((n as u16).to_le_bytes());
        }
    };
    for &(x, n) in &code.xmm {
        op(prolog, SAVE_XMM, x, Some((BELOW - 16 * n as u32) / 16));
    }
    for &(r, k) in &code.saved {
        // `k` counts in 8 bytes from the caller's stack, 16 bytes above rbp.
        op(prolog, SAVE, r, Some((BELOW + 16 - 8 * k as u32) / 8));
    }
    // After `push rbp` and `mov rbp, rsp`.
    op(4, SET_FRAME, 0, None);
    op(4, ALLOC_LARGE, 0, Some(BELOW / 8));
    op(1, PUSH, RBP, None);
    let count = codes.len() / 2;
    out.extend([1 | if pads { HANDLERS } else { 0 }, prolog, count as u8, RBP | ((BELOW / 16) as u8 * 16)]);
    out.append(&mut codes);
    if count % 2 != 0 {
        out.extend([0, 0]);
    }
    if !pads {
        return None;
    }
    let at = out.len() as u32;
    out.extend([0; 4]);
    lsda(out, code);
    Some(at)
}
