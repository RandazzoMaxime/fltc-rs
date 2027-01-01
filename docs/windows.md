# Windows

ftlr runs on Linux (and WSL) and makes programs **for** Windows. It does not run **on** Windows yet.

## In WSL

    sudo apt install mingw-w64
    rustup target add x86_64-pc-windows-gnu
    cargo ftlr build --target x86_64-pc-windows-gnu
    ./target/ftlr/x86_64-pc-windows-gnu/debug/myprogram.exe    # WSL starts it on Windows

Do not set `CC` to the compiler of Linux: build scripts then compile their C for the wrong system, with rustc as
well. `CC_x86_64_pc_windows_gnu` names one for Windows.

## For `-msvc`

The libraries and headers of Microsoft are needed, which [cargo-xwin](https://github.com/rust-cross/cargo-xwin)
fetches, under Microsoft's licence, and `lld-link`, `clang` and `clang-cl` of LLVM:

    sudo apt install lld clang
    cargo install cargo-xwin
    eval "$(cargo xwin env --target x86_64-pc-windows-msvc)"
    cargo ftlr build --target x86_64-pc-windows-msvc

ftlr takes the linker and the `-Lnative=` that this sets; without `-C linker` it runs `lld-link`.

- Panics do not use the C++ exceptions of Microsoft: `runtime/panic_msvc.rs` stands where `panic_unwind` is, on
  the same unwinder as `-gnu`. The sources of the standard library are not changed.
- What gcc brings for `-gnu` (`__udivti3`, ..) comes from `compiler_builtins` of the standard library.
- `asm!` is assembled by clang.
- `-C target-feature=+crt-static` links `libcmt`; `cfg(target_feature = "crt-static")` does not hold in the
  crates, though.

## What works

Tried under Wine 9, not on Windows itself.

- `std`, panics with unwinding and backtraces of the panic message, threads, files, processes, `raw-dylib`,
  `asm!`, static libraries of build scripts (`NAME.lib` or `libNAME.a`), `#![windows_subsystem]`.
- Of the programs in `tests/programs`, all that can be compared say and return what they do with rustc: 158 for
  `-gnu`, 157 for `-msvc`. Left out: `assembly` reads the registers of System V and is wrong with rustc, too;
  `overflow_in_the_library` prints paths of the library, which have `\` in a toolchain built on Windows and `/`
  from ftlr; `variable_arguments` is refused; and for `-msvc`, `traits_and_enums` calls `printf`, which rustc
  cannot link there either. `cargo test -p cargo-ftlr --test windows` compares them, and says what it skips.
- A command line tool of some hundred crates answers under Wine for `-msvc` as it does for `-gnu`, and that as rustc's does.
- A desktop app of 999 crates opens with Vulkan on lavapipe, for both targets; two of its
  screens are those of the `-msvc` build of rustc to the pixel. For `-gnu` it needs
  `RUSTFLAGS="-C link-arg=-lucrtbase"`: `crash-handler` calls `_invoke_watson`, which the older C runtime of
  mingw on Ubuntu lacks. Wine lacks `icuuc.dll`, which Windows has; the try had one with `u_strlen` only. Nothing
  more of it was tried.

## Builds after a change

Kept builds work for both targets, as on Linux (see [how-it-works.md](how-it-works.md)), and a build after a change
of `.rs` files goes without cargo. In the same app (`-msvc`, 4 cores, idle) a change of the body of a function
takes 1.3 to 1.9 s, of which ftlr needs 0.4 s and `lld-link` 0.5 s; other changes that are taken in place take 1.6
to 3.9 s, the most for a field or an impl. A program that is running cannot be written over on Windows: close it
before the next build.

A build goes the whole way for a `cdylib` or `staticlib`, and with link arguments other than libraries, folders of
libraries, files and the few that leave the sections of the code as they are (so that nothing folds or removes code).

## What is missing

- `panic = "abort"`, `cdylib`, `staticlib`, functions
  with `...` written in Rust, unwind tables for the wrappers of `asm!`, `"sysv64"` function pointer types whose
  arguments are structs.
- For `-msvc`, backtraces have no names of functions and no lines: the PDB has only what other objects can name.
- For `-msvc`, an exception of C++ that crosses frames of Rust does not drop their values, and a panic that
  crosses frames of C++ does not run their destructors. A `catch (...)` that takes a panic (`/EHa`) ends it
  without a word, where rustc aborts.

## Running ftlr on Windows

Not possible today. What stands in the way, in the order in which to take it:

| | Where | What |
|---|---|---|
| 1 | `ftl-alloc/src/lib.rs` | memory comes from `mmap` and `mremap` at fixed addresses, and `/proc/meminfo`, `/proc/self/statm` say how much there is. Windows has `VirtualAlloc` with a wanted address; there is no `mremap`, so growing has to copy. |
| 2 | `cargo-ftlr`: `main.rs`, `unit.rs`, `c.rs`, `cache.rs`, `kept.rs`, `jump.rs`, `graft.rs` | `std::os::unix`: replacing the process (`exec`), file metadata, bytes of paths, writing at a place, symbolic links (`ftlr-cc`, `ftlr-ar`: copies or hard links instead). |
| 3 | `cargo-ftlr`: `ftlr.rs`, `direct.rs`, `share.rs`; `ftl-lower/src/known.rs`; `ftl-check/src/borrows/build.rs` | `fork`, `_exit`, `nice`. Without `fork` every program is a process of its own that maps the image, and parallel work is done by threads. |
| 4 | `ftl-alloc/src/image.rs` | the image: a file mapped copy on write at the address it was written from, and `/proc/self/pagemap` to find what changed. `MapViewOfFileEx` can do the first, `VirtualQuery` or write watching the second. Until then every run compiles the library. |
| 5 | `cargo-ftlr/src/graft.rs` | grafts for PE, should the link of a program be too slow. |

The file locks (`File::lock`, `try_lock`) are those of the standard library and work on Windows.

With 1 to 3 ftlr would run, slowly; 4 gives it its speed.
