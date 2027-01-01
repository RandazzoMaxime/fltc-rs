"""What `tools/changes.py` adds to each crate, in a module `probe`: code where unwinding, the C runtime,
threads, large frames, calling conventions and tables of addresses meet, which is where a program that is
patched in place can go wrong, above all for Windows. Each part of each crate changes on its own, so
that new code calls old code and old code calls new code.
"""

FRAMES = [300, 5000, 9000, 70_000, 140_000]
# Sizes of the structs that go through `extern "C"`.
SIZES = [1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 16, 17, 24, 31, 32, 33, 40]

KINDS = {
    "probe_chain": 6,
    "probe_panic": 4,
    "probe_frame": 3,
    "probe_sort": 4,
    "probe_tls": 3,
    "probe_abi": 4,
    "probe_wide": 3,
    "probe_table": 4,
    "probe_raw": 2,
}


def new(rng):
    return {
        "link": rng.randrange(1, 9), "guards": 1, "at": rng.randrange(0, 11), "frame": rng.choice(FRAMES),
        "sort": rng.randrange(2, 9), "boom": rng.randrange(8, 40), "tls": rng.randrange(2, 9),
        "bump": rng.randrange(2, 9), "seen": rng.randrange(1, 60), "abi": rng.sample(SIZES, 4), "k": rng.randrange(1, 60), "wide": rng.randrange(1, 60),
        "ops": [1, 2, 3], "shape": rng.randrange(1, 30), "raw": rng.randrange(2, 50), "len": False,
    }


def change(rng, kind, p):
    if kind == "probe_chain":
        if rng.random() < 0.7:
            p["link"] = p["link"] % 9 + 1
        else:
            p["guards"] = rng.choice([n for n in range(4) if n != p["guards"]])
    elif kind == "probe_panic":
        p["at"] = rng.choice([n for n in range(12) if n != p["at"]])
    elif kind == "probe_frame":
        p["frame"] = rng.choice([n for n in FRAMES if n != p["frame"]])
    elif kind == "probe_sort":
        if rng.random() < 0.5:
            p["sort"] = p["sort"] % 9 + 2
        else:
            p["boom"] = rng.randrange(8, 40)
    elif kind == "probe_tls":
        # Mostly a body only; now and then what is in `thread_local!`, which is an item.
        key = "bump" if rng.random() < 0.7 else "tls"
        p[key] = p[key] % 9 + 2
    elif kind == "probe_abi":
        which = rng.random()
        if which < 0.4:
            p["seen"] += 1
        elif which < 0.8:
            p["k"] += 1
        else:
            p["abi"][rng.randrange(4)] = rng.choice([n for n in SIZES if n not in p["abi"]])
    elif kind == "probe_wide":
        # `wide` is `extern "C"`, `widely` calls it through the Rust convention.
        p["wide" if rng.random() < 0.5 else "seen"] += 1
    elif kind == "probe_table":
        which = rng.randrange(3)
        if which == 0:
            rng.shuffle(p["ops"])
        elif which == 1:
            p["shape"] += 1
        else:
            p["ops"] = p["ops"] + [len(p["ops"]) + 1] if len(p["ops"]) < 6 else p["ops"][:3]
    elif kind == "probe_raw":
        if rng.random() < 0.6:
            p["raw"] += 1
        else:
            p["len"] = not p["len"]
    else:
        raise ValueError(kind)


BASE = """
pub struct Said(pub &'static str, pub u64);
impl Drop for Said {
    fn drop(&mut self) {
        println!("drop {} {}", self.0, self.1);
    }
}
pub trait Shape: Sync {
    fn say(&self, x: u64) -> u64;
}
"""


def source(c, p, prev):
    """The module `probe` of crate `c`; `prev` is the crate below, if there is one."""
    s = "#![allow(unused, improper_ctypes_definitions, clashing_extern_declarations)]\n"
    s += "use std::cell::{Cell, RefCell};\nuse std::hint::black_box;\nuse std::rc::Rc;\n"
    s += BASE if prev is None else "pub use base::probe::{Said, Shape};\n"
    s += chain(c, p, prev) + sort(c, p) + threads(c, p, prev) + abi(p) + wide(p, prev) + tables(c, p) + raw(p)
    return s


def chain(c, p, prev):
    guards = "".join(f'    let _g{i} = Said("{c} guard{i}", x.wrapping_mul({i + 2}));\n' for i in range(p["guards"]))
    below = f"{prev}::probe::chain(x + {p['link']})" if prev else f"x.wrapping_mul({p['link']}) + frame(x % 13)"
    return f"""
#[inline(never)]
pub fn frame(x: u64) -> u64 {{
    let _g = Said("{c} frame", x);
    let mut big = [0u8; {p['frame']}];
    for i in (0..big.len()).step_by(97) {{
        big[i] = (i as u64 ^ x) as u8;
    }}
    let big = black_box(big);
    if x == {p['at']} {{
        panic!("frame of {c} {{x}}");
    }}
    big.iter().map(|&b| b as u64).sum::<u64>() + big.len() as u64
}}
#[inline(never)]
pub fn chain(x: u64) -> u64 {{
{guards}    let v = vec![x; {1 + p['link'] % 3}];
    if x % 17 == {p['at']} {{
        panic!("link of {c} {{x}} at {{}}", line!());
    }}
    let r = {below};
    r.wrapping_add(v.len() as u64 * {p['link']}).wrapping_add(line!() as u64)
}}
"""


def sort(c, p):
    return f"""
extern "C-unwind" {{
    fn qsort(base: *mut u8, n: usize, size: usize, order: unsafe extern "C-unwind" fn(*const u8, *const u8) -> i32);
    fn bsearch(key: *const u8, base: *const u8, n: usize, size: usize, order: unsafe extern "C-unwind" fn(*const u8, *const u8) -> i32) -> *const u8;
}}
type Order = Rc<dyn Fn(u64, u64) -> std::cmp::Ordering>;
thread_local! {{ static ORDER: RefCell<Option<Order>> = const {{ RefCell::new(None) }}; }}
unsafe extern "C-unwind" fn by_order(a: *const u8, b: *const u8) -> i32 {{
    // SAFETY: both point to elements of a slice of `u64`.
    let (a, b) = unsafe {{ (*(a as *const u64), *(b as *const u64)) }};
    let order = ORDER.with(|o| o.borrow().clone()).unwrap();
    order(a, b) as i32
}}
pub fn sorted(x: u64) -> u64 {{
    // Dropped when a panic of the closure comes back through `qsort`.
    let _g = Said("{c} sorted", x);
    let order: Order = Rc::new(move |a, b| {{
        if a + b + x == {p['boom']} {{
            let _g = Said("{c} order", a);
            panic!("order of {c} {{x}}");
        }}
        (a % {p['sort']}, a).cmp(&(b % {p['sort']}, b))
    }});
    ORDER.with(|o| *o.borrow_mut() = Some(order));
    let mut v: Vec<u64> = (0..9).map(|i| (i * 7 + x) % 23).collect();
    let key = v[(x % 9) as usize];
    // SAFETY: the pointers and sizes are those of `v` and `key`; `by_order` reads `u64`.
    let found = unsafe {{
        qsort(v.as_mut_ptr().cast(), v.len(), 8, by_order);
        let at = bsearch((&key as *const u64).cast(), v.as_ptr().cast(), v.len(), 8, by_order);
        if at.is_null() {{ 99 }} else {{ (at as usize - v.as_ptr() as usize) as u64 / 8 }}
    }};
    v.iter().fold(found, |a, &b| a.wrapping_mul(29).wrapping_add(b))
}}
"""


def threads(c, p, prev):
    other = f"{prev}::probe::bump(j)" if prev else "j"
    return f"""
thread_local! {{
    pub static COUNT: Cell<u64> = const {{ Cell::new({p['tls']}) }};
    pub static LOG: RefCell<Vec<u64>> = RefCell::new(vec![{p['tls']} + 1]);
}}
pub fn bump(x: u64) -> u64 {{
    COUNT.with(|c| c.set(c.get().wrapping_mul({p['bump']}).wrapping_add(x)));
    LOG.with(|l| l.borrow_mut().push(x));
    COUNT.get().wrapping_add(LOG.with(|l| l.borrow().iter().sum::<u64>()))
}}
pub fn threads(x: u64) -> u64 {{
    let all: Vec<_> = (0..4u64)
        .map(|i| std::thread::spawn(move || (0..5).fold(0u64, |a, j| a.wrapping_mul(31).wrapping_add(bump(x + i + j)).wrapping_add({other}))))
        .collect();
    let mine = bump(x);
    all.into_iter().fold(mine, |a, t| a.wrapping_mul(37).wrapping_add(t.join().unwrap()))
}}
"""


def abi(p):
    s, calls = "", []
    for slot, n in enumerate(p["abi"]):
        s += f"""
#[repr(C)]
#[derive(Clone, Copy)]
pub struct R{slot}(pub [u8; {n}]);
#[inline(never)]
pub extern "C" fn pass{slot}(a: R{slot}, k: u64, f: f64, b: R{slot}, g: f32) -> R{slot} {{
    let mut r = a;
    for i in 0..r.0.len() {{
        r.0[i] = r.0[i].wrapping_mul(3).wrapping_add(b.0[r.0.len() - 1 - i]).wrapping_add((k + f as u64 + g as u64 + {p['k']}) as u8);
    }}
    r
}}
"""
        calls.append(f"{{ let f = black_box(pass{slot} as extern \"C\" fn(R{slot}, u64, f64, R{slot}, f32) -> R{slot}); "
                     f"let r = f(R{slot}(std::array::from_fn(|i| i as u8 + x as u8)), x, 2.5, R{slot}([{slot + 5}; {n}]), 7.0); "
                     f"for b in r.0 {{ h = h.wrapping_mul(131).wrapping_add(b as u64); }} }}")
    # Fields of other classes than bytes.
    s += f"""
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Mix(pub f32, pub u32);
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Two(pub f64, pub f32, pub u8);
pub extern "C" fn mixed(a: Mix, b: Two, c: Mix, d: f64) -> Two {{
    Two(b.0 + a.0 as f64 + d + {p['k']}.0, c.0 + b.1, (a.1 + c.1) as u8 ^ b.2)
}}
"""
    body = "\n    ".join(calls)
    s += f"""
pub fn passed(x: u64) -> u64 {{
    let mut h = 0u64;
    {body}
    let f = black_box(mixed as extern "C" fn(Mix, Two, Mix, f64) -> Two);
    let t = f(Mix(1.5, x as u32), Two(2.25, 3.5, 7), Mix(0.5, 9), x as f64);
    h.wrapping_mul({p['seen']}).wrapping_add(t.0.to_bits()).wrapping_add(t.1.to_bits() as u64).wrapping_add(t.2 as u64)
}}
"""
    return s


def wide(p, prev):
    other = f"{prev}::probe::wide(a ^ 5, b, c, d, e, f)" if prev else "a.wrapping_mul(3)"
    return f"""
#[inline(never)]
pub extern "C" fn wide(a: i128, b: f32, c: u128, d: f64, e: i128, f: f32) -> i128 {{
    let g = b as f64 * d + f as f64 / 4.0 + {p['wide']}.5;
    (a ^ e).wrapping_add(c as i128).wrapping_add(g as i128).wrapping_mul({p['wide']} + (1 << 70))
}}
#[inline(never)]
pub fn widely(x: u64) -> (i128, f32, u128, f64) {{
    let a = (x as i128 - 7) << 90;
    let r = black_box(wide as extern "C" fn(i128, f32, u128, f64, i128, f32) -> i128)(a, 1.5, u128::MAX / (x as u128 + 2), -2.25, -a / 3, x as f32);
    let below = {{ let (b, c, d, e, f) = (1.25f32, r as u128, x as f64 + 0.5, r >> 3, -8.0f32); let a = r; {other} }};
    (r.wrapping_add(below).wrapping_add({p['seen']}), r as f32 * 0.5, (r as u128) / ({p['wide']}u128 << 66 | 3), (below as f64).sqrt())
}}
"""


def tables(c, p):
    ops = "".join(f"fn op{i}(x: u64) -> u64 {{ x.wrapping_mul({i * 2 + 1}).wrapping_add({p['shape'] % 7 + i}) }}\n" for i in sorted(p["ops"]))
    names = ", ".join(f"op{i}" for i in p["ops"])
    return f"""
{ops}pub static OPS: [fn(u64) -> u64; {len(p['ops'])}] = [{names}];
pub struct Tri(pub u64);
impl Shape for Tri {{
    fn say(&self, x: u64) -> u64 {{ x * self.0 + {p['shape']} }}
}}
pub struct Quad;
impl Shape for Quad {{
    fn say(&self, x: u64) -> u64 {{
        let _g = Said("{c} quad", x);
        if x == {p['at'] + 3} {{ panic!("quad of {c}"); }}
        x << 2
    }}
}}
pub static SHAPES: [&dyn Shape; 3] = [&Tri(3), &Quad, &Tri(5)];
pub static NAMED: (&str, fn(u64) -> u64, extern "C" fn(Mix, Two, Mix, f64) -> Two) = ("{c}", op{p['ops'][0]}, mixed);
pub fn tabled(x: u64) -> u64 {{
    let mut r = OPS.iter().fold(x, |a, f| black_box(*f)(a));
    for s in black_box(&SHAPES) {{
        r = r.wrapping_mul(31).wrapping_add(s.say(x % 16));
    }}
    r.wrapping_add((NAMED.1)(x)).wrapping_add((NAMED.2)(Mix(1.0, 2), Two(0.5, 1.0, 3), Mix(2.0, 4), 1.0).0 as u64 + NAMED.0.len() as u64)
}}
"""


def raw(p):
    # A patch may bring an import that the program did not have, or drop its last use.
    more = " + lstrlenA(b\"four\\0\".as_ptr()) as u64" if p["len"] else ""
    return f"""
#[cfg(windows)]
#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {{
    fn MulDiv(a: i32, b: i32, c: i32) -> i32;
    fn lstrlenA(s: *const u8) -> i32;
}}
#[cfg(windows)]
pub fn raw(x: u64) -> u64 {{
    // SAFETY: plain calls of the system; the string ends with a zero.
    unsafe {{ MulDiv(x as i32, {p['raw']}, 3) as u64{more} }}
}}
#[cfg(not(windows))]
pub fn raw(x: u64) -> u64 {{
    (x * {p['raw']} + 1) / 3{" + 4" if p["len"] else ""}
}}
"""


# In `app`: runs all of the above in all crates, and says what comes of it.
MAIN = """
fn said<T: std::fmt::Debug>(what: &str, x: u64, f: impl FnOnce() -> T) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => println!("{what} {x} {v:?}"),
        Err(e) => println!("{what} {x} panicked: {}", e.downcast_ref::<String>().map_or("?", |s| s)),
    }
}
fn probes() {
    std::panic::set_hook(Box::new(|_| {}));
"""


def main_source(crates):
    s = MAIN
    for d in crates:
        p = "probe" if d == crates[-1] else f"{d}::probe"
        s += f"""    for x in 0..17 {{
        said("{d} chain", x, || {p}::chain(x));
        said("{d} frame", x, || {p}::frame(x));
    }}
    for x in 0..6 {{
        said("{d} sorted", x, || {p}::sorted(x));
        said("{d} tabled", x, || {p}::tabled(x * 3));
    }}
    said("{d} threads", 0, || {p}::threads(3));
    said("{d} passed", 0, || {p}::passed(9));
    said("{d} widely", 0, || {p}::widely(11));
    said("{d} raw", 0, || {p}::raw(1000));
"""
    return s + "    let _ = std::panic::take_hook();\n}\n"
