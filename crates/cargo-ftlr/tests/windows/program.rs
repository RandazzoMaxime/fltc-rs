//! What a program for Windows asks of the standard library. Its output is the same on each run.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

struct Told(&'static str);
impl Drop for Told {
    fn drop(&mut self) {
        println!("dropped {}", self.0);
    }
}

thread_local! {
    static COUNT: RefCell<u32> = RefCell::new(0);
}

/// `windows-registry` has such keys.
mod keys {
    pub struct Key(pub usize);
    impl Drop for Key {
        fn drop(&mut self) {
            println!("drop {}", self.0);
        }
    }
    pub const CURRENT: &Key = &Key(7);
}

fn main() {
    println!("key {}", keys::CURRENT.0);
    // Run again by itself, to have a process to talk to.
    if std::env::args().nth(1).as_deref() == Some("child") {
        println!("child {}", std::env::var("GIVEN").unwrap_or_default());
        std::process::exit(3);
    }
    println!("hello {} {:>6.2} {:#x} {:?}", "windows", 3.14159, 255u32, ["é", "\n"]);
    let mut map = HashMap::new();
    for (k, w) in "one two three two one two".split(' ').enumerate() {
        map.entry(w).or_insert_with(Vec::new).push(k);
    }
    println!("{:?}", map.into_iter().collect::<BTreeMap<_, _>>());
    files();
    threads();
    panics();
    process();
    network();
    let start = Instant::now();
    std::thread::sleep(Duration::from_millis(20));
    println!("slept {}", start.elapsed() >= Duration::from_millis(15));
    println!("after 2020 {}", std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() > 1_577_836_800);
}

fn files() {
    let dir = std::env::temp_dir().join(format!("ftlr-windows-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("in")).unwrap();
    let file = dir.join("in").join("é.txt");
    std::fs::File::create(&file).unwrap().write_all(b"first\n").unwrap();
    std::fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"second\n").unwrap();
    println!("{:?}", std::fs::read_to_string(&file).unwrap());
    println!("{:?} {}", file.file_name().unwrap(), std::fs::metadata(&file).unwrap().len());
    let mut names: Vec<_> = std::fs::read_dir(dir.join("in")).unwrap().map(|e| e.unwrap().file_name()).collect();
    names.sort();
    println!("{names:?} {}", std::fs::read("no such file").unwrap_err().kind() == std::io::ErrorKind::NotFound);
    println!("{}", PathBuf::from(r"C:\a\b.rs").extension().unwrap().to_str().unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        println!("{:?}", std::ffi::OsStr::new("aé€").encode_wide().collect::<Vec<u16>>());
    }
}

fn threads() {
    let (send, receive) = mpsc::channel();
    let sum = Arc::new(Mutex::new(0));
    let all: Vec<_> = (0..4u32)
        .map(|k| {
            let (send, sum) = (send.clone(), sum.clone());
            std::thread::spawn(move || {
                COUNT.with_borrow_mut(|c| *c += k);
                *sum.lock().unwrap() += k;
                send.send(COUNT.with_borrow(|c| *c)).unwrap();
            })
        })
        .collect();
    all.into_iter().for_each(|t| t.join().unwrap());
    drop(send);
    let mut got: Vec<u32> = receive.iter().collect();
    got.sort();
    println!("{got:?} {} {}", *sum.lock().unwrap(), COUNT.with_borrow(|c| *c));
    let mut borrowed = [1, 2, 3];
    std::thread::scope(|s| {
        s.spawn(|| borrowed.iter_mut().for_each(|x| *x *= 10));
    });
    println!("{borrowed:?}");
}

/// A panic goes through the frames of C between the function that raises it and the one that catches it.
#[cfg(windows)]
fn through_c() {
    type Compare = extern "C-unwind" fn(*const u8, *const u8) -> i32;
    unsafe extern "C-unwind" {
        fn bsearch(key: *const u8, base: *const u8, count: usize, size: usize, compare: Compare) -> *const u8;
    }
    extern "C-unwind" fn compare(_: *const u8, _: *const u8) -> i32 {
        panic!("in a callback")
    }
    // Few and small frames are between the one that catches and `bsearch`.
    fn search() {
        static BYTES: [u8; 2] = [1, 2];
        // SAFETY: two elements of one byte, and `compare` reads none.
        unsafe { bsearch(BYTES.as_ptr(), BYTES.as_ptr(), 2, 1, compare) };
    }
    let caught = std::panic::catch_unwind(search);
    println!("through C {}", caught.is_err());
}

fn panics() {
    std::panic::set_hook(Box::new(|i| println!("panic: {:?}", i.payload_as_str())));
    let caught = std::panic::catch_unwind(|| {
        let _a = Told("outer");
        (|| {
            let _b = Told("inner");
            let v: Vec<u32> = vec![];
            v[std::hint::black_box(3)]
        })()
    });
    println!("caught {}", caught.is_err());
    println!("joined {}", std::thread::spawn(|| panic!("in a thread")).join().is_err());
    #[cfg(windows)]
    through_c();
    let _ = std::panic::take_hook();
}

fn process() {
    let out = Command::new(std::env::current_exe().unwrap()).arg("child").env("GIVEN", "word").output().unwrap();
    println!("{:?} {:?}", out.status.code(), String::from_utf8_lossy(&out.stdout));
}

fn network() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let mut s = listener.accept().unwrap().0;
        let mut asked = [0; 4];
        s.read_exact(&mut asked).unwrap();
        asked.reverse();
        s.write_all(&asked).unwrap();
    });
    let mut s = TcpStream::connect(at).unwrap();
    s.write_all(b"ping").unwrap();
    let mut back = String::new();
    s.read_to_string(&mut back).unwrap();
    server.join().unwrap();
    println!("{back}");
}
