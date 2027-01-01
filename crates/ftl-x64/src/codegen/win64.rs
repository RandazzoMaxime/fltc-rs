//! What differs for Windows: its calling convention, at calls and in functions that others call, its
//! prologue, which the unwinder has to be able to follow, and variables of threads.
//!
//! Functions of Rust call each other as everywhere else. A function by the rules of Windows therefore
//! has to keep rsi, rdi and xmm6 to xmm15 for its caller, which the code here does not.

use super::*;
use crate::RelocKind;

const ARGS: [Reg; 4] = [RCX, RDX, R8, R9];
/// The space below the arguments on the stack that the called function may use.
const SHADOW: i32 = 32;
/// How much is allocated before registers are saved in a large frame: all that they take.
const SAVES: i32 = 256;

/// Where each parameter is: by its position, whatever it is. Those that do not fit a register of 8
/// bytes are addresses of copies.
pub(super) fn locs(sig: &Sig) -> Vec<ArgLoc> {
    sig.params
        .iter()
        .enumerate()
        .map(|(k, p)| match *p {
            // Only in calls that `win_wide` makes, which needs no hint for their registers.
            Param::Lo128 | Param::Hi128 => ArgLoc::Stack(0),
            _ if k >= 4 => ArgLoc::Stack(8 * k as i32),
            Param::Val(t) if t.is_float() => ArgLoc::Float(k as u8),
            _ => ArgLoc::Int(ARGS[k]),
        })
        .collect()
}

impl Gen<'_> {
    /// Allocates the frame and saves the registers of the caller, after `mov rbp, rsp`.
    pub(super) fn win_frame(&mut self, frame: i32) {
        let first = if frame < PAGE { frame } else { SAVES };
        if first > 0 {
            self.a.alu_imm(true, 5, RSP, first);
        }
        self.save();
        for (x, at) in self.xmm.clone() {
            self.a.movups_store(Rm::M(RBP, at), x);
        }
        self.a.code.prolog = u8::try_from(self.a.code.bytes.len()).expect("a long prologue");
        self.allocate(frame - first);
    }
    /// `leave` is not how the unwinder knows the end of a function.
    pub(super) fn win_leave(&mut self) {
        for (x, at) in self.xmm.clone() {
            self.a.movups_load(x, Rm::M(RBP, at));
        }
        self.a.lea(RSP, Rm::M(RBP, 0));
        self.a.bytes(&[0x5d, 0xc3]); // pop rbp; ret
    }

    /// The parameters of a function that is called by the rules of Windows.
    pub(super) fn win_params(&mut self) {
        let (mut moves, mut vectors) = (vec![], vec![]);
        let params = locs(&self.f.sig);
        for &v in &self.f.blocks[0] {
            let Op::Param(k) = self.f.inst(v).op else { continue };
            let to = self.place[v.idx()];
            if to == Place::None {
                continue;
            }
            let from = match params[k as usize] {
                // Through the space that the caller has for it, as the register may be taken by then.
                ArgLoc::Int(r) if self.f.sig.params[k as usize] == Param::Val(Ty::V128) => {
                    self.a.store64(RBP, 16 + 8 * k as i32, r);
                    vectors.push((to, 16 + 8 * k as i32));
                    continue;
                }
                ArgLoc::Stack(at) if self.f.sig.params[k as usize] == Param::Val(Ty::V128) => {
                    vectors.push((to, 16 + at));
                    continue;
                }
                ArgLoc::Int(r) => Src::At(Place::R(r)),
                ArgLoc::Float(x) => Src::At(Place::X(x)),
                ArgLoc::Stack(at) => Src::At(Place::S(16 + at)),
            };
            moves.push(Move { to, from });
        }
        self.shuffle(moves, RAX);
        for (to, at) in vectors {
            self.a.load64(RAX, RBP, at);
            let x = if let Place::Y(x) = to { x } else { 0 };
            self.load_wide(false, x, Rm::M(RAX, 0));
            self.mov(to, Place::Y(x));
        }
    }

    /// The helpers of compiler-builtins for 128 bits are `extern "C"` there: integers by the address
    /// of a copy, and 128 bits of a result in xmm0. Lowering asks for them with their halves.
    fn win_wide(&mut self, v: Value, callee: Callee, sig: &Sig, args: &[Value], pad: u32) {
        const COPIES: i32 = SHADOW + 32;
        self.allocate(COPIES);
        if sig.params.first() == Some(&Param::Lo128) {
            for (k, &x) in args.iter().enumerate() {
                let r = self.reg(x, RAX);
                self.a.store64(RSP, SHADOW + 8 * k as i32, r);
            }
            for (&r, at) in ARGS.iter().zip([SHADOW, SHADOW + 16]).take(args.len() / 2) {
                self.a.lea(r, Rm::M(RSP, at));
            }
        } else {
            let from = self.source(args[0]);
            self.shuffle(vec![Move { to: Place::X(0), from }], RAX);
        }
        self.finish_call(callee, pad);
        self.a.alu_imm(true, 0, RSP, COPIES);
        if sig.rets.len() == 2 {
            self.a.movq_from_x(RAX, 0);
            self.a.bytes(&[0x66, 0x0f, 0x73, 0xd8, 8]); // psrldq xmm0, 8
            self.a.movq_from_x(RDX, 0);
        }
        self.results(v, &sig.rets);
    }

    pub(super) fn win_call(&mut self, v: Value, callee: Callee, sig: &Sig, args: &[Value], pad: u32) {
        if sig.params.first() == Some(&Param::Lo128) || sig.rets == [Ty::I64, Ty::I64] {
            return self.win_wide(v, callee, sig, args, pad);
        }
        let locs = locs(sig);
        // The slots of the arguments, and behind them the copies of those that are passed by address.
        let mut size = (8 * locs.len() as i32).max(SHADOW);
        let copies: Vec<Option<i32>> = sig
            .params
            .iter()
            .map(|p| {
                let (bytes, align) = match *p {
                    Param::ByVal { size, align } => (size as i32, align as i32),
                    Param::Val(Ty::V128) => (16, 16),
                    _ => return None,
                };
                assert!(align <= 16, "by-value argument aligned to {align}");
                let at = (size + 15) & -16;
                size = at + ((bytes + 7) & -8);
                Some(at)
            })
            .collect();
        let size = (size + 15) & -16;
        // Pages are touched one after the other, as in a prologue.
        self.allocate(size);
        for ((&x, p), &copy) in args.iter().zip(&sig.params).zip(&copies) {
            let Some(at) = copy else { continue };
            match *p {
                Param::ByVal { size, .. } => {
                    let from = self.reg(x, RDX);
                    self.by_value(from, at, size as i32);
                }
                _ => {
                    let r = self.xreg(x, 0);
                    self.store_wide(false, Rm::M(RSP, at), r);
                }
            }
        }
        for ((l, &x), &copy) in locs.iter().zip(args).zip(&copies) {
            let &ArgLoc::Stack(slot) = l else { continue };
            let r = match copy {
                Some(at) => {
                    self.a.lea(RAX, Rm::M(RSP, at));
                    RAX
                }
                None => self.reg(x, RAX),
            };
            self.a.store64(RSP, slot, r);
        }
        if let Callee::Ptr(p) = callee {
            self.get(R11, p);
        }
        let mut moves = vec![];
        for ((l, &x), &copy) in locs.iter().zip(args).zip(&copies) {
            let to = match *l {
                _ if copy.is_some() => continue,
                ArgLoc::Int(r) => Place::R(r),
                ArgLoc::Float(n) => Place::X(n),
                ArgLoc::Stack(_) => continue,
            };
            moves.push(Move { to, from: self.source(x) });
        }
        self.shuffle(moves, RAX);
        for ((l, &x), &copy) in locs.iter().zip(args).zip(&copies) {
            match (*l, copy) {
                (ArgLoc::Int(r), Some(at)) => self.a.lea(r, Rm::M(RSP, at)),
                (ArgLoc::Int(r), None) if self.f.ty(x).size() < 4 => self.a.zext(self.f.ty(x), r, Rm::R(r)),
                // A variadic function reads floats from the integer registers.
                (ArgLoc::Float(n), _) => self.a.movq_from_x(ARGS[n as usize], n),
                _ => {}
            }
        }
        self.finish_call(callee, pad);
        self.a.alu_imm(true, 0, RSP, size);
        self.results(v, &sig.rets);
    }

    /// A function of C that code generation needs.
    pub(super) fn win_lib(&mut self, name: &'static str, args: &[Value]) {
        let moves = ARGS.into_iter().zip(args).map(|(r, &x)| Move { to: Place::R(r), from: self.source(x) }).collect();
        self.shuffle(moves, RAX);
        if name == "memset" {
            self.a.zext(Ty::I8, RDX, Rm::R(RDX));
        }
        self.leave_avx();
        self.a.alu_imm(true, 5, RSP, SHADOW);
        self.a.call(Target::Lib(name));
        self.a.alu_imm(true, 0, RSP, SHADOW);
    }

    /// The address of a variable of the thread: the block of this module in the thread's array, and
    /// in it where the variable is in the section of all of them.
    pub(super) fn win_tls(&mut self, t: Target) {
        self.a.bytes(&[0x8b, 0x05]); // mov eax, [rip + _tls_index]
        self.a.reloc(RelocKind::Pc32, Target::Lib("_tls_index"));
        self.a.bytes(&[0x65, 0x48, 0x8b, 0x0c, 0x25, 0x58, 0, 0, 0]); // mov rcx, gs:[0x58]
        self.a.bytes(&[0x48, 0x8b, 0x04, 0xc1]); // mov rax, [rcx + rax * 8]
        self.a.bytes(&[0x48, 0x8d, 0x80]); // lea rax, [rax + offset]
        self.a.reloc(RelocKind::SecRel, t);
    }
}
