//! What programs are made for. It is told once, before anything else is done, and never changes in a process.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Target {
    Linux,
    /// With the C library and the linker of mingw.
    WindowsGnu,
    WindowsMsvc,
}

static CHOSEN: AtomicU8 = AtomicU8::new(Target::Linux as u8);

const ALL: [Target; 3] = [Target::Linux, Target::WindowsGnu, Target::WindowsMsvc];

impl Target {
    pub fn get() -> Target {
        ALL[CHOSEN.load(Ordering::Relaxed) as usize]
    }
    pub fn choose(self) {
        CHOSEN.store(self as u8, Ordering::Relaxed);
    }
    pub fn triple(self) -> &'static str {
        match self {
            Target::Linux => "x86_64-unknown-linux-gnu",
            Target::WindowsGnu => "x86_64-pc-windows-gnu",
            Target::WindowsMsvc => "x86_64-pc-windows-msvc",
        }
    }
    pub fn of_triple(t: &str) -> Option<Target> {
        ALL.into_iter().find(|x| x.triple() == t)
    }
    pub fn is_windows(self) -> bool {
        self != Target::Linux
    }
}
