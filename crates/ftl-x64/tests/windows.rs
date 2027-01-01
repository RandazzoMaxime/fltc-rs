//! The same as `run.rs` for Windows: each test builds IR, writes a COFF object, links it with a C
//! driver by mingw, and runs it under Wine. The C side is compiled by GCC, so calls in both directions
//! check the calling convention, and its own unwinding checks ours. Without the tools, the tests are
//! skipped, which they tell.

use ftl_ir::{Bin::*, *};
use std::fmt::Write;
use std::process::Command;

const CC: &str = "x86_64-w64-mingw32-gcc";

fn dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("windows").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Links the module with the C program, and with the runtime for panics if asked, and runs it.
fn run(name: &str, m: &Module, c: &str, unwinder: bool) {
    for tool in [CC, "wine"] {
        if Command::new(tool).arg("--version").output().is_err() {
            return eprintln!("skipped: there is no {tool}");
        }
    }
    for s in &m.syms {
        if let Def::Func(f) = &s.def {
            verify(f).unwrap_or_else(|e| panic!("{}: {e}\n{f}", s.name));
        }
    }
    let dir = dir(name);
    std::fs::write(dir.join("t.o"), ftl_x64::write_object(m).unwrap()).unwrap();
    std::fs::write(dir.join("main.c"), c).unwrap();
    let mut args = vec!["-O2", "-w", "-msse2", "main.c", "t.o", "-o", "t.exe"];
    if unwinder {
        let runtime = concat!(env!("CARGO_MANIFEST_DIR"), "/../../runtime/unwind_windows.rs");
        let built = Command::new("rustc")
            .current_dir(&dir)
            .args([
                "--target",
                "x86_64-pc-windows-gnu",
                "--edition",
                "2024",
                "--crate-type",
                "lib",
                "-Cpanic=abort",
                "-O",
                "--emit",
                "obj",
                "-o",
                "unwind.o",
                runtime,
            ])
            .output()
            .unwrap();
        if !built.status.success() {
            return eprintln!("skipped: {}", String::from_utf8_lossy(&built.stderr));
        }
        args.push("unwind.o");
    }
    let cc = Command::new(CC).current_dir(&dir).args(&args).output().unwrap();
    assert!(cc.status.success(), "{}", String::from_utf8_lossy(&cc.stderr));
    let out = Command::new("wine").arg(dir.join("t.exe")).env("WINEDEBUG", "-all").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.trim_end().ends_with("ok"), "{:?}\n{text}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
}

fn windows() {
    Target::WindowsGnu.choose();
}
fn sig(params: Vec<Param>, rets: Vec<Ty>, win64: bool) -> Sig {
    Sig { params, rets, win64, unwinds: false }
}
fn vals(types: &[Ty]) -> Vec<Param> {
    types.iter().map(|&t| Param::Val(t)).collect()
}
fn func(m: &mut Module, name: &str, linkage: Linkage, s: Sig, body: impl FnOnce(&mut Builder)) -> Sym {
    let mut f = Function::new(s);
    let b = f.new_block();
    body(&mut Builder::new(&mut f, b));
    let id = m.declare(name, linkage);
    m.define(id, Def::Func(Box::new(f)));
    id
}
fn address(b: &mut Builder, s: Sym) -> Value {
    b.emit(Op::SymAddr(s), Ty::I64)
}
fn params(b: &mut Builder) -> Vec<Value> {
    (0..b.f.sig.params.len() as u32).map(|k| b.param(k)).collect()
}
/// Calls with all results, and returns them.
fn pass_on(b: &mut Builder, callee: Callee, s: Sig, args: &[Value]) {
    let second = s.rets.get(1).copied();
    let rets = s.rets.len();
    let v = b.call(callee, s, args);
    let mut out = vec![];
    if rets > 0 {
        out.push(v);
    }
    if let Some(t) = second {
        out.push(b.emit(Op::Hi(v), t));
    }
    b.ret(&out);
}

/// Keeps many values in registers that a caller by the rules of Windows expects to keep.
fn dirty(m: &mut Module) -> Sym {
    let data = m.declare("dirt", Linkage::Local);
    let bytes = (0..48u64).flat_map(|k| (k as f64 + 1.0).to_bits().to_le_bytes()).collect();
    m.define(data, Def::Data(Box::new(Data { bytes, align: 8, writable: true, tls: false, relocs: vec![] })));
    func(m, "dirty", Linkage::Local, sig(vec![], vec![], false), |b| {
        let base = address(b, data);
        let at = |b: &mut Builder, k: i64| {
            let n = b.iconst(Ty::I64, 8 * k);
            b.bin(Add, base, n)
        };
        let floats: Vec<Value> = (0..16)
            .map(|k| {
                let p = at(b, k);
                b.load(p, Ty::F64)
            })
            .collect();
        let ints: Vec<Value> = (16..28)
            .map(|k| {
                let p = at(b, k);
                b.load(p, Ty::I64)
            })
            .collect();
        let f = floats.iter().rev().fold(floats[0], |a, &x| b.bin(FMul, a, x));
        let f = floats.iter().fold(f, |a, &x| b.bin(FAdd, a, x));
        let i = ints.iter().rev().fold(ints[0], |a, &x| b.bin(Mul, a, x));
        let i = ints.iter().fold(i, |a, &x| b.bin(Xor, a, x));
        let (p, q) = (at(b, 40), at(b, 41));
        b.store(p, f);
        b.store(q, i);
        b.ret(&[]);
    })
}

/// How a type of C is passed, as lowering has to see it.
#[derive(Clone, Copy)]
enum Shape {
    Int(Ty),
    Float(Ty),
    /// A struct in a register.
    Small(&'static str),
    /// A struct by its address.
    Big(u32),
    /// `__int128` and `__m128`: by address, and returned in xmm0.
    Vector(&'static str),
}

impl Shape {
    fn c(self) -> String {
        match self {
            Shape::Int(t) => format!("uint{}_t", t.bits()),
            Shape::Float(Ty::F32) => "float".into(),
            Shape::Float(_) => "double".into(),
            Shape::Small(name) => format!("struct {name}"),
            Shape::Big(n) => format!("struct B{n}"),
            Shape::Vector(name) => name.into(),
        }
    }
    fn param(self) -> Param {
        match self {
            Shape::Int(t) | Shape::Float(t) => Param::Val(t),
            Shape::Small(..) => Param::Val(Ty::I64),
            Shape::Big(size) => Param::ByVal { size, align: 8 },
            Shape::Vector(_) => Param::Val(Ty::V128),
        }
    }
}

const BIG: [u32; 9] = [3, 5, 6, 7, 12, 16, 24, 40, 200];
const SHAPES: [Shape; 17] = [
    Shape::Int(Ty::I8),
    Shape::Int(Ty::I16),
    Shape::Int(Ty::I32),
    Shape::Int(Ty::I64),
    Shape::Float(Ty::F32),
    Shape::Float(Ty::F64),
    Shape::Small("B1"),
    Shape::Small("B2"),
    Shape::Small("B4"),
    Shape::Small("B8"),
    Shape::Small("SF"),
    Shape::Small("SD"),
    Shape::Small("FF"),
    Shape::Big(0),
    Shape::Big(0),
    Shape::Vector("unsigned __int128"),
    Shape::Vector("__m128"),
];

#[test]
fn random_signatures_both_ways() {
    windows();
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut random = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let shape = |random: &mut dyn FnMut(u64) -> u64| match SHAPES[random(SHAPES.len() as u64) as usize] {
        Shape::Big(_) => Shape::Big(BIG[random(BIG.len() as u64) as usize]),
        s => s,
    };
    let mut m = Module::default();
    let dirty = dirty(&mut m);
    let mut c = String::from("#include <stdio.h>\n#include <stdint.h>\n#include <string.h>\n#include <xmmintrin.h>\n#include <stdarg.h>\n");
    c += "struct SF { float a; }; struct SD { double a; }; struct FF { float a, b; };\n";
    for n in [1, 2, 4, 8].iter().chain(&BIG) {
        writeln!(c, "struct B{n} {{ unsigned char b[{n}]; }};").unwrap();
    }
    c += "static int bad; static unsigned char noise[65536];\n";
    let mut main = String::from("int main(void) {\n  for (int i = 0; i < 65536; i++) noise[i] = i * 131 + (i >> 8) * 7 + 1;\n");
    for i in 0..600 {
        let args: Vec<Shape> = (0..random(11)).map(|_| shape(&mut random)).collect();
        let ret = (random(8) != 0).then(|| shape(&mut random));
        let value = |k: usize| format!("noise + {}", i * 97 + k * 211);
        // Each argument and the result have their own bytes.
        let mut check = String::new();
        let mut list = vec![];
        for (k, s) in args.iter().enumerate() {
            writeln!(check, "  if (memcmp(&p{k}, {}, sizeof p{k})) {{ bad++; printf(\"{i}: argument {k}\\n\"); }}", value(k)).unwrap();
            writeln!(main, "  {} a{i}_{k}; memcpy(&a{i}_{k}, {}, sizeof a{i}_{k});", s.c(), value(k)).unwrap();
            list.push(format!("{} p{k}", s.c()));
        }
        let c_ret = ret.map_or("void".into(), Shape::c);
        let list = if list.is_empty() { "void".into() } else { list.join(", ") };
        let result = ret.map_or(String::new(), |_| format!("  {c_ret} r; memcpy(&r, {}, sizeof r); return r;\n", value(20)));
        writeln!(c, "{c_ret} check{i}({list}) {{\n{check}{result}}}\n{c_ret} relay{i}({list});").unwrap();
        let call = format!("relay{i}({})", (0..args.len()).map(|k| format!("a{i}_{k}")).collect::<Vec<_>>().join(", "));
        match ret {
            Some(_) => {
                writeln!(main, "  {c_ret} r{i} = {call}; if (memcmp(&r{i}, {}, sizeof r{i})) {{ bad++; printf(\"{i}: result\\n\"); }}", value(20)).unwrap()
            }
            None => writeln!(main, "  {call};").unwrap(),
        }
        let mut list: Vec<Param> = args.iter().map(|s| s.param()).collect();
        let rets = match ret {
            None => vec![],
            Some(Shape::Int(t) | Shape::Float(t)) => vec![t],
            Some(Shape::Small(..)) => vec![Ty::I64],
            Some(Shape::Vector(_)) => vec![Ty::V128],
            Some(Shape::Big(_)) => {
                list.insert(0, Param::Val(Ty::I64));
                vec![Ty::I64]
            }
        };
        let outside = sig(list.clone(), rets.clone(), true);
        let inside = sig(list, rets, false);
        let check = m.declare(format!("check{i}"), Linkage::Import);
        // Between the two, a function of Rust, which may clobber what Windows keeps.
        let mid = func(&mut m, &format!("mid{i}"), Linkage::Local, inside.clone(), |b| {
            let args = params(b);
            b.call(Callee::Sym(dirty), sig(vec![], vec![], false), &[]);
            let callee = if i % 3 == 0 { Callee::Ptr(address(b, check)) } else { Callee::Sym(check) };
            pass_on(b, callee, outside.clone(), &args);
        });
        func(&mut m, &format!("relay{i}"), Linkage::Export, outside.clone(), |b| {
            let args = params(b);
            pass_on(b, Callee::Sym(mid), inside, &args);
        });
    }
    // Floats of variadic functions come from the integer registers.
    c += "double sum(int n, ...) { va_list v; va_start(v, n); double s = 0; for (int i = 0; i < n; i++) s += va_arg(v, double); va_end(v); return s; }\n";
    let sum = m.declare("sum", Linkage::Import);
    func(&mut m, "variadic", Linkage::Export, sig(vec![], vec![Ty::F64], true), |b| {
        let mut args = vec![b.iconst(Ty::I32, 6)];
        args.extend((1..=6).map(|k| b.f64(k as f64)));
        let types: Vec<Ty> = args.iter().map(|&a| b.f.ty(a)).collect();
        pass_on(b, Callee::Sym(sum), sig(vals(&types), vec![Ty::F64], true), &args);
    });
    main += "  double variadic(void); if (variadic() != 21) { bad++; printf(\"variadic\\n\"); }\n";
    main += "  if (bad) return 1;\n  puts(\"ok\"); return 0;\n}\n";
    run("signatures", &m, &(c + &main), false);
}

/// Sets all registers that a function keeps by the rules of Windows, calls, and tells which changed.
const KEEPS: &str = r#"
uint64_t ints[8] = {0x1111, 0x2222, 0x3333, 0x4444, 0x5555, 0x6666, 0x7777};
uint64_t floats[20];
int keeps(void (*f)(void));
__asm__(".text\n.globl keeps\n.seh_proc keeps\nkeeps:\n"
 "push %rbx\n.seh_pushreg %rbx\npush %rsi\n.seh_pushreg %rsi\npush %rdi\n.seh_pushreg %rdi\n"
 "push %r12\n.seh_pushreg %r12\npush %r13\n.seh_pushreg %r13\npush %r14\n.seh_pushreg %r14\npush %r15\n.seh_pushreg %r15\n"
 "sub $192, %rsp\n.seh_stackalloc 192\n"
 "movups %xmm6, 32(%rsp)\nmovups %xmm7, 48(%rsp)\nmovups %xmm8, 64(%rsp)\nmovups %xmm9, 80(%rsp)\nmovups %xmm10, 96(%rsp)\n"
 "movups %xmm11, 112(%rsp)\nmovups %xmm12, 128(%rsp)\nmovups %xmm13, 144(%rsp)\nmovups %xmm14, 160(%rsp)\nmovups %xmm15, 176(%rsp)\n"
 ".seh_endprologue\n"
 "mov %rcx, %rax\n"
 "mov ints+0(%rip), %rbx\nmov ints+8(%rip), %rsi\nmov ints+16(%rip), %rdi\nmov ints+24(%rip), %r12\n"
 "mov ints+32(%rip), %r13\nmov ints+40(%rip), %r14\nmov ints+48(%rip), %r15\n"
 "movups floats+0(%rip), %xmm6\nmovups floats+16(%rip), %xmm7\nmovups floats+32(%rip), %xmm8\nmovups floats+48(%rip), %xmm9\n"
 "movups floats+64(%rip), %xmm10\nmovups floats+80(%rip), %xmm11\nmovups floats+96(%rip), %xmm12\nmovups floats+112(%rip), %xmm13\n"
 "movups floats+128(%rip), %xmm14\nmovups floats+144(%rip), %xmm15\n"
 "call *%rax\n"
 "xor %eax, %eax\n"
 ".macro differs a, b\n cmp \\a, \\b\n je 1f\n inc %eax\n1:\n.endm\n"
 "differs ints+0(%rip), %rbx\ndiffers ints+8(%rip), %rsi\ndiffers ints+16(%rip), %rdi\ndiffers ints+24(%rip), %r12\n"
 "differs ints+32(%rip), %r13\ndiffers ints+40(%rip), %r14\ndiffers ints+48(%rip), %r15\n"
 ".macro vdiffers n, r\n movq \\r, %rcx\n differs floats+16*\\n(%rip), %rcx\n psrldq $8, \\r\n movq \\r, %rcx\n differs floats+16*\\n+8(%rip), %rcx\n.endm\n"
 "vdiffers 0, %xmm6\nvdiffers 1, %xmm7\nvdiffers 2, %xmm8\nvdiffers 3, %xmm9\nvdiffers 4, %xmm10\n"
 "vdiffers 5, %xmm11\nvdiffers 6, %xmm12\nvdiffers 7, %xmm13\nvdiffers 8, %xmm14\nvdiffers 9, %xmm15\n"
 "movups 32(%rsp), %xmm6\nmovups 48(%rsp), %xmm7\nmovups 64(%rsp), %xmm8\nmovups 80(%rsp), %xmm9\nmovups 96(%rsp), %xmm10\n"
 "movups 112(%rsp), %xmm11\nmovups 128(%rsp), %xmm12\nmovups 144(%rsp), %xmm13\nmovups 160(%rsp), %xmm14\nmovups 176(%rsp), %xmm15\n"
 "add $192, %rsp\npop %r15\npop %r14\npop %r13\npop %r12\npop %rdi\npop %rsi\npop %rbx\nret\n.seh_endproc\n");
"#;

/// Frames of many pages, variables of threads, what C functions the code generator needs, and tables
/// of addresses in data.
#[test]
fn frames_threads_and_data() {
    windows();
    let mut m = Module::default();
    let dirty = dirty(&mut m);
    func(&mut m, "clean", Linkage::Export, sig(vec![], vec![], true), |b| {
        b.call(Callee::Sym(dirty), sig(vec![], vec![], false), &[]);
        b.ret(&[]);
    });
    for (name, size) in [("small", 5000u64), ("large", 300_000)] {
        func(&mut m, name, Linkage::Export, sig(vals(&[Ty::I64]), vec![Ty::I64], true), |b| {
            let x = b.param(0);
            let memory = b.emit(Op::Alloca { size, align: 16 }, Ty::I64);
            let (byte, n) = (b.iconst(Ty::I8, 1), b.iconst(Ty::I64, size as i64));
            b.effect(Op::MemSet { dst: memory, byte, len: n });
            let last = b.iconst(Ty::I64, size as i64 - 8);
            let p = b.bin(Add, memory, last);
            b.store(p, x);
            let other = b.emit(Op::Alloca { size, align: 64 }, Ty::I64);
            b.effect(Op::MemCopy { dst: other, src: memory, len: n });
            let q = b.bin(Add, other, last);
            let (a, c) = (b.load(q, Ty::I64), b.load(other, Ty::I64));
            let r = b.bin(Add, a, c);
            b.ret(&[r]);
        });
    }
    let tls = |m: &mut Module, name: &str, value: u64| {
        let s = m.declare(name, Linkage::Local);
        m.define(s, Def::Data(Box::new(Data { bytes: value.to_le_bytes().to_vec(), align: 8, writable: true, tls: true, relocs: vec![] })));
        s
    };
    let (zero, five) = (tls(&mut m, "zero", 0), tls(&mut m, "five", 5));
    func(&mut m, "bump", Linkage::Export, sig(vec![], vec![Ty::I64], true), |b| {
        let [a, c] = [zero, five].map(|s| {
            let p = b.emit(Op::TlsAddr(s), Ty::I64);
            let v = b.load(p, Ty::I64);
            let one = b.iconst(Ty::I64, 1);
            let v = b.bin(Add, v, one);
            b.store(p, v);
            v
        });
        let shift = b.iconst(Ty::I64, 32);
        let high = b.bin(Shl, c, shift);
        let r = b.bin(Or, high, a);
        b.ret(&[r]);
    });
    let table = m.declare("table", Linkage::Export);
    let puts = m.declare("seven", Linkage::Import);
    let relocs = [DataReloc { at: 0, sym: puts, addend: 0 }, DataReloc { at: 8, sym: five, addend: 0 }];
    m.define(table, Def::Data(Box::new(Data { bytes: vec![0; 8], align: 8, writable: false, tls: false, relocs: relocs[..1].to_vec() })));
    func(&mut m, "through", Linkage::Export, sig(vec![], vec![Ty::I32], true), |b| {
        let t = address(b, table);
        let f = b.load(t, Ty::I64);
        pass_on(b, Callee::Ptr(f), sig(vec![], vec![Ty::I32], true), &[]);
    });
    let c = r#"#include <stdio.h>
#include <stdint.h>
#include <windows.h>
"#
    .to_string()
        + KEEPS
        + r#"
extern void clean(void);
extern uint64_t small(uint64_t), large(uint64_t), bump(void);
extern int through(void);
int seven(void) { return 7; }
static __thread int own = 3;
static DWORD WINAPI thread(void *n) {
  uint64_t r = 0;
  for (int i = 0; i < 1000; i++) r = bump(), own++;
  if (large((uintptr_t)n) != (uintptr_t)n + 0x0101010101010101 || own != 1003) return 1;
  return r != (1005ull << 32 | 1000);
}
int main(void) {
  for (int i = 0; i < 20; i++) floats[i] = 0x4000000000000000 + i * 977;
  if (keeps(clean)) return puts("registers"), 1;
  if (small(2) != 2 + 0x0101010101010101 || large(3) != 3 + 0x0101010101010101) return puts("frames"), 1;
  if (through() != 7) return puts("table"), 1;
  HANDLE t[8];
  for (int i = 0; i < 8; i++) t[i] = CreateThread(0, 1 << 20, thread, (void *)(uintptr_t)i, 0, 0);
  for (int i = 0; i < 8; i++) {
    DWORD code = 9;
    WaitForSingleObject(t[i], INFINITE);
    GetExitCodeThread(t[i], &code);
    if (code) return printf("thread %d: %lu\n", i, code), 1;
  }
  puts("ok");
}
"#;
    run("frames", &m, &c, false);
}

/// A personality like that of Rust, written in C.
const PERSONALITY: &str = r#"
typedef struct { uint64_t class; void (*cleanup)(int, void *); uintptr_t private[4]; } Exception;
int _Unwind_RaiseException(Exception *);
EXCEPTION_DISPOSITION _GCC_specific_handler(void *, void *, void *, void *, void *);
void *_Unwind_GetLanguageSpecificData(void *);
uintptr_t _Unwind_GetRegionStart(void *), _Unwind_GetIPInfo(void *, int *);
void _Unwind_SetGR(void *, int, uintptr_t), _Unwind_SetIP(void *, uintptr_t);
static uintptr_t number(const unsigned char **p) {
  uintptr_t n = 0, shift = 0, byte;
  do { byte = *(*p)++; n |= (byte & 127) << shift; shift += 7; } while (byte & 128);
  return n;
}
static int decide(int version, int phase, uint64_t class, Exception *e, void *frame) {
  const unsigned char *p = _Unwind_GetLanguageSpecificData(frame);
  int before = 0;
  uintptr_t start = _Unwind_GetRegionStart(frame), ip = _Unwind_GetIPInfo(frame, &before) - !before - start;
  p += 3;
  uintptr_t length = number(&p);
  const unsigned char *end = p + length;
  while (p < end) {
    uintptr_t from = number(&p), n = number(&p), pad = number(&p), action = number(&p);
    if (ip < from || ip >= from + n) continue;
    if (!pad) return 8;
    if (phase & 1) return action ? 6 : 8;
    _Unwind_SetGR(frame, 0, (uintptr_t)e);
    _Unwind_SetGR(frame, 1, 0);
    _Unwind_SetIP(frame, start + pad);
    return 7;
  }
  return 8;
}
EXCEPTION_DISPOSITION personality(void *record, void *frame, void *context, void *dispatcher) {
  return _GCC_specific_handler(record, frame, context, dispatcher, decide);
}
"#;

/// Panics through several functions: one catches, one on the way has something to do, others have
/// values in registers, which the unwinder has to give back, and C is in between.
#[test]
fn panics_unwind() {
    windows();
    let mut m = Module::default();
    m.personality = Some(m.declare("personality", Linkage::Import));
    let dirty = dirty(&mut m);
    let throw = m.declare("throw_it", Linkage::Import);
    let note = m.declare("note", Linkage::Import);
    let c_frame = m.declare("c_frame", Linkage::Import);
    let none = || sig(vec![], vec![], false);
    let none_c = || sig(vec![], vec![], true);
    let call = |b: &mut Builder, to: Sym, s: Sig, pad: u32| {
        b.f.push(b.at, Op::Call { callee: Callee::Sym(to), sig: Box::new(s), args: [].into(), pad }, None);
    };
    let inner = func(&mut m, "inner", Linkage::Local, none(), |b| {
        call(b, dirty, none(), 0);
        call(b, throw, none_c(), 0);
        b.ret(&[]);
    });
    // Values in the registers that calls keep, over the call that does not come back.
    let held = m.declare("held", Linkage::Local);
    m.define(held, Def::Data(Box::new(Data { bytes: (1..=12u64).flat_map(u64::to_le_bytes).collect(), align: 8, writable: true, tls: false, relocs: vec![] })));
    let holds = func(&mut m, "holds", Linkage::Local, none(), |b| {
        let base = address(b, held);
        let at = |b: &mut Builder, k: i64| {
            let n = b.iconst(Ty::I64, 8 * k);
            b.bin(Add, base, n)
        };
        let values: Vec<Value> = (0..12)
            .map(|k| {
                let p = at(b, k);
                b.load(p, Ty::I64)
            })
            .collect();
        call(b, inner, none(), 0);
        let sum = values.iter().skip(1).fold(values[0], |a, &x| b.bin(Add, a, x));
        b.store(base, sum);
        b.ret(&[]);
    });
    // A function with something to destroy, or that catches.
    let guarded = |m: &mut Module, name: &str, to: Sym, s: Sig, catches: bool| {
        let mut f = Function::new(sig(vec![], vec![Ty::I64], false));
        let (entry, body, pad) = (f.new_block(), f.new_block(), f.new_block());
        let mut b = Builder::new(&mut f, entry);
        let memory = b.emit(Op::Alloca { size: 40_000, align: 16 }, Ty::I64);
        let k = b.iconst(Ty::I64, 40);
        b.store(memory, k);
        b.effect(Op::Pads { body, pads: [(pad, catches)].into() });
        b.at = body;
        b.f.push(b.at, Op::Call { callee: Callee::Sym(to), sig: Box::new(s), args: [].into(), pad: 1 }, None);
        let zero = b.iconst(Ty::I64, 0);
        b.ret(&[zero]);
        b.at = pad;
        let exception = b.emit(Op::Caught, Ty::I64);
        b.f.push(b.at, Op::Call { callee: Callee::Sym(note), sig: Box::new(sig(vec![], vec![], true)), args: [].into(), pad: 0 }, None);
        if catches {
            let v = b.load(memory, Ty::I64);
            b.ret(&[v]);
        } else {
            b.effect(Op::Resume(exception));
        }
        let id = m.declare(name, Linkage::Local);
        m.define(id, Def::Func(Box::new(f)));
        id
    };
    let drops = guarded(&mut m, "drops", holds, none(), false);
    let passes = func(&mut m, "passes", Linkage::Export, none_c(), |b| {
        b.call(Callee::Sym(drops), sig(vec![], vec![Ty::I64], false), &[]);
        b.ret(&[]);
    });
    let _ = passes;
    let catches = guarded(&mut m, "catches", c_frame, none_c(), true);
    let _ = guarded(&mut m, "unused", inner, none(), false);
    func(&mut m, "entry", Linkage::Export, sig(vec![], vec![Ty::I64], true), |b| {
        pass_on(b, Callee::Sym(catches), sig(vec![], vec![Ty::I64], false), &[]);
    });
    func(&mut m, "walked", Linkage::Export, none_c(), |b| {
        call(b, holds, none(), 0);
        b.ret(&[]);
    });
    let c = r#"#include <stdio.h>
#include <stdint.h>
#include <string.h>
#include <windows.h>
"#
    .to_string()
        + KEEPS
        + PERSONALITY
        + r#"
extern void passes(void), walked(void);
extern uint64_t entry(void);
static Exception thrown = {1};
static int notes, walk, wrong = -1;
void note(void) { notes++; }
void c_frame(void) { volatile char space[100]; space[0] = 1; passes(); space[1] = 2; }
/* Goes up the stack as the unwinder does, to `keeps`, and tells what it finds there. */
static void look(void) {
  CONTEXT c;
  RtlCaptureContext(&c);
  for (int depth = 0; depth < 20; depth++) {
    DWORD64 base, frame;
    PRUNTIME_FUNCTION f = RtlLookupFunctionEntry(c.Rip, &base, 0);
    if (!f) return;
    if (base + f->BeginAddress == (DWORD64)keeps) {
      uint64_t found[7] = {c.Rbx, c.Rsi, c.Rdi, c.R12, c.R13, c.R14, c.R15};
      wrong = 0;
      for (int i = 0; i < 7; i++) wrong += found[i] != ints[i];
      wrong += 100 * (memcmp(&c.Xmm6, floats, 160) != 0);
      return;
    }
    PVOID handler;
    RtlVirtualUnwind(0, base, c.Rip, f, &c, &handler, &frame, 0);
  }
}
void throw_it(void) {
  if (walk) { look(); return; }
  _Unwind_RaiseException(&thrown);
  puts("nothing caught it");
  exit(1);
}
static DWORD WINAPI thread(void *n) {
  for (int i = 0; i < 200; i++)
    if (entry() != 40) return 1;
  return 0;
}
int main(void) {
  for (int i = 0; i < 20; i++) floats[i] = 0x4000000000000000 + i * 977;
  walk = 1;
  keeps(walked);
  if (wrong) return printf("unwind tables: %d\n", wrong), 1;
  walk = 0;
  for (int i = 0; i < 100; i++)
    if (entry() != 40) return puts("catching"), 1;
  if (notes != 200) return printf("cleanups: %d\n", notes), 1;
  HANDLE t = CreateThread(0, 0, thread, 0, 0, 0);
  DWORD code = 9;
  WaitForSingleObject(t, INFINITE);
  GetExitCodeThread(t, &code);
  if (code) return puts("thread"), 1;
  puts("ok");
}
"#;
    run("unwind", &m, &c, true);
}

/// Functions of libraries for which the linker is given nothing but the object of the imports.
#[test]
fn imports_without_libraries() {
    windows();
    for tool in [CC, "wine"] {
        if Command::new(tool).arg("--version").output().is_err() {
            return eprintln!("skipped: there is no {tool}");
        }
    }
    let libraries = [
        ("ntdll.dll".into(), vec!["RtlGetNtVersionNumbers".into(), "RtlNtStatusToDosError".into()]),
        ("version.dll".into(), vec!["GetFileVersionInfoSizeA".into()]),
    ];
    let dir = dir("imports");
    std::fs::write(dir.join("i.o"), ftl_x64::import_object(&libraries).unwrap()).unwrap();
    let c = r#"#include <stdio.h>
void RtlGetNtVersionNumbers(unsigned *, unsigned *, unsigned *);
unsigned long RtlNtStatusToDosError(long);
unsigned long GetFileVersionInfoSizeA(const char *, unsigned long *);
int main(void) {
  unsigned major = 0, minor = 0, build = 0;
  unsigned long ignored = 0;
  RtlGetNtVersionNumbers(&major, &minor, &build);
  if (major < 5 || RtlNtStatusToDosError(0) != 0) return 1;
  if (!GetFileVersionInfoSizeA("C:\\windows\\system32\\kernel32.dll", &ignored)) return 2;
  puts("ok");
}
"#;
    std::fs::write(dir.join("main.c"), c).unwrap();
    let cc = Command::new(CC).current_dir(&dir).args(["-O2", "main.c", "i.o", "-o", "t.exe"]).output().unwrap();
    assert!(cc.status.success(), "{}", String::from_utf8_lossy(&cc.stderr));
    let out = Command::new("wine").arg(dir.join("t.exe")).env("WINEDEBUG", "-all").output().unwrap();
    assert!(out.status.success() && out.stdout.starts_with(b"ok"), "{:?}", out.status);
}
