# How ftlr works

This page is for people who want to change ftlr, or wonder where the speed comes from.

    cargo ftlr build
      └─ cargo, with cargo-ftlr in place of rustc
           ├─ a library      → a note of how to compile it, nothing more
           ├─ a program      → ftlr, with the notes of everything that it uses → one object file → cc
           └─ proc macros and build scripts are programs, too: cargo runs them as always

## Where the speed comes from

- **Nothing is compiled that the program does not use.** rustc compiles each crate by itself and cannot know what will
  be needed. ftlr looks at a whole program at once, starts with `main`, and makes a function when something calls it.
  Most of a dependency is never looked at beyond its names.
- **Generic code is compiled once per program**, not once per crate that uses it.
- **There is one intermediate representation** between types and machine code. rustc has several (HIR, THIR, MIR, LLVM
  IR, and LLVM's machine IR), each with conversions and checks.
- **Nothing is written in between.** There is no crate metadata to encode and decode, and only one or two object files to link.
- **The standard library is ready in memory.** The first run compiles what most programs use and writes the
  memory of the compiler to a file, *the image*. Every later run maps that file, copy on write, and goes on from there.
- **The data is simple.** Syntax trees and instructions are flat arrays with indices, and memory is hardly ever
  given back while the compiler runs.
- **Less is checked.** There is no borrow checker, and errors in a program are only found when they are in the way.
  This is a real part of the difference, so use `cargo check` next to ftlr.

What it costs: without a kept build, all programs that use a crate are compiled as a whole again when it changes.

## Kept builds

The memory of the compiler can be written to a file not only with the library in it, but with a whole program, too.
That is how ftlr builds quickly after a change (`kept.rs` in `cargo-ftlr`):

1. When a debug build has made all functions of a program, the compiler splits in two (`fork`). One half goes on and
   writes the object file as usual. The other one writes the memory to a file, an image, with a low priority and while
   nobody waits for it.
2. Next to the image is a list of the crates in it: a hash of each one's arguments, files and variables.
3. The next build compares that with what the crates are made of now. It starts from the image and compiles only crates
   that are different or new, and those that use them.
4. The object file of the first build stays, too. The linker gets it together with a small one that has only what is
   new: functions that the program did not need before, those of the changed crates, and what has to be written each
   time, such as statics with a section of their own.

The old version of a crate is still in the image. Nothing sees it any more: names and impls are only found in crates that a
crate uses, and those now are the new ones.

So a new dependency, or a function of a crate that nothing called before, costs only what is new, and an image also
serves other programs with the same crates, such as the tests of a package. There is a new image when the old one has
less in common with the program than it could have; it refers to the image of the library for whatever is the same there.

**Only bodies.** If nothing but what is between the braces of functions differs from what an image was made of
(comments and lines that move count as that, too), no crate is loaded again (`patch.rs` in `ftl-expand`, `redo.rs` in
`ftl-lower`). The new bodies are added to the trees of their files, so that every definition stays as it is. Made
again are those functions, all that the optimizer or lowering put their code into, and those that say where
something is that is in another line now. They keep their symbols: new code refers to the new functions. The old objects
are linked as they are, and then `cargo-ftlr` writes a jump to the new function into the program, at the start of the
old one (`jump.rs`). It finds both by hidden symbols, and writes under another name before the program gets its own.
If a symbol is missing or too far, the crates are compiled without the image; programs that link arguments strip have no
kept builds. Such a build leaves no image, so that the next one
compares with the same sources. For anything else, or in doubt, the compiler gives up early and the build runs as
described above: any other change outside of bodies, a `const fn` or `async fn`, an item in the body, `include_str!` of a
changed file, or a function that may panic now while callers that stayed expect none. A function that only says
another line than before counts as doing the same, whatever the optimizer finds out about it this time.

A function that returns `impl Trait` may change as long as the type behind it is the same. That is known once the
new body has its types (`hides_the_same` in `ftl-types`). Each typing numbers the closures anew, so a function whose
hidden type has a closure is typed twice (`rehide.rs` in `ftl-lower`): the first time tells which new closure takes the
place of which old one, the second gives it that number. Parameters, result and captures must be the same, and all code
made for such a closure is made again in its place. A future in that type is always another one.

**Items and signatures.** The same way takes some changes outside of bodies, as the old definitions all stay where
they are and new ones get new numbers (`patch.rs`, `items.rs` and `mentions.rs` in `ftl-expand`). Code can only mean
an item whose name it writes, so where nobody writes the name, nothing else has to be done:

- a function, constant, struct, enum or `use` that comes or goes, in a module or an `impl` without a trait, that no
  other code names (`new_fn` called from a changed body is named there, which is fine: that body is made again);
- a function with other parameters or another result: it and all functions that write its name are typed and made
  again. Before the objects are linked, `redo.rs` checks that no code that stays refers to it or is made for its type,
  as when it was passed to a generic function;
- a new `#[test]` or `#[cfg(test)]` item, which is not part of the program;
- an `impl S { .. }` without a trait that comes or goes. What writes `.name` or `::name` of a method that came is
  typed again (`patch.rs`); what names one of a method that went takes the whole way;
- another value of a constant: what writes its name is made again. One that is named outside of functions, as in an
  array length or in another constant, takes the whole way;
- variants that come to an enum that had two or more, all of which stay as they were (`new_variants` in
  `ftl-resolve`; those keep their definitions). As for the fields of a struct, the layout, what `derive` made
  and what writes the name of the enum or of a variant are made again. The whole way it is for a variant that
  goes or changes, discriminants, a `use` of all variants, an enum that had no fields and has now, and one
  that has none or a `repr` where the new ones do not come last, as their numbers can be seen;
- an `impl` of a trait that comes (`added_impl` in `ftl-types`). Code that compiled before could not rely
  on it: its type, a struct or enum of the same crate, had no impl of that trait. Only a method call that now
  finds another receiver first, or an inference that counts impls, may mean something else, so typed again is
  what writes `.name` or `::name` of an item of the trait, or of a trait that the type has now because of it
  (`ToString`, `ToOwned`, `Into`, `IntoIterator`, ..). The whole way it is for `Drop`, `Copy`, `Deref`,
  auto traits, `Fn*`, impls with type parameters, specialization, and where there is an impl of the trait for
  the type already, unless each names another type and none a number (`From<io::Error>` and
  `From<ParseError>`). So it is if more than 4000 functions write such a name;
- other fields in a struct with named fields (`refield.rs`, `users.rs`). Its `derive`s are made again, and typed
  again are they, what writes a name of the struct (also an alias, or `Self` in its impls) and what reaches a field
  that changed with a `.`. Lowering notes which structs each function and constant asked the layout of
  (`reshape.rs`), and those are made again, also the instances that are only for such a type. The whole way it is if
  auto traits, `Copy`, `Sized` or the need to drop may be others, if data that stays was made for the struct
  (vtables, statics), if a constant or a length names it (also one inside a body), for a future that holds it, and for a
  `const fn` that reads a changed field.

A function that is typed again as it is may have anything in it, such as items of its own: it is not resolved again, so
they do not come twice. Only a body with other tokens must have no items.

An `impl` of a trait that goes, variants, statics, other lists in `derive`, tuple structs and fields with `cfg` still take the whole
way. `tools/changes.py` makes
random changes of all kinds in four crates and compares each build with one without a kept build and, every so often,
with rustc.

**Grafts.** Linking a large program again takes longer than all the rest after a change (325 ms of 1.1 s in a
desktop app of 999 crates, 258 MB). So a program that has kept builds, and objects of 32 MB or more, is linked with a *reserve* (`graft.rs` in `cargo-ftlr`): 4 MB for code,
2 MB each for constants and data, 16384 empty unwind entries and symbols, and 32768 relative relocations. The next
build writes its new object straight into the program, in place of what the build before wrote:

- sections go into the reserve; names are found in the symbols of the program, functions of C libraries through the
  slot that the loader already fills; what the program has by a name stays where it is: data must be the same, and
  code gets a jump to the new one;
- the empty entries of the reserve in `.eh_frame_hdr` are turned to the new unwind tables, so that panics pass the new
  functions, and reserved symbols get their names, so that backtraces show them;
- a journal next to the program (`NAME.graft`) says which objects it was linked from and what every byte was. It is
  removed before the program is touched and written again after, so that a build that is stopped leads to a link.
  A second name of the program (`NAME.grafted`) keeps it while cargo removes the first one. A program that runs
  is copied first and keeps its file.

Whatever is not foreseen leads to the usual link: an object of the link that changed or is gone (a new image), a
function of a library that the program did not have, anything new that runs at the start or is a variable of threads,
other assembly or link arguments, or a full reserve. `FTLR_GRAFT=0` turns this off; `FTLR_TIMES` says why a build
linked (`no graft: ..`). Debuggers that read `.eh_frame` from the start do not see the unwind tables of grafts.

In that app a graft takes 28 to 39 ms. Smaller programs link fast enough, so they are left as they were. The reserve makes a program 10 MB larger; its cost in the link and at
the start is within the noise of the measurements.

**Windows.** The same goes for `-gnu` and `-msvc`, with COFF objects (`coff.rs`): what is in the object of an
earlier build is referred to from the start of its section, by a symbol `ftl.<section>.<object>`. A Windows program
has no symbols to find the jumps by, so the object that a patch writes has a table of them (`.ftlrj`: pairs of the
addresses of the old and the new function), which `cargo-ftlr` reads in the linked program and writes the jumps from.
There are no grafts: linking the same app takes 0.45 s with `lld-link`. Where the linker refuses a build that went
on from an image, the program is built from nothing.

An image cannot be used if a crate changed that defines functions for others by their names (`#[no_mangle]`), as those
others have them already. Images are only made if there is memory for all of the program at once, and room on the disk.
Cargo decides whether there are kept builds at all: they are off for `--release` and with
`incremental = false`.

**Room.** An image of the same app takes 4.7 GB on the disk (8.4 GB long, with holes; 2.4 GB after `check`). What
only the build needed is freed before, also what a program without images would leave to the system: the copies of
functions for the threads that optimize ahead took 0.7 GB of it. Most of the rest is syntax trees (1.4 GB), packed
functions and the text of all files. The
compiler asks for what it expects to write, which is the image that it goes on from and the memory that it holds, an
eighth more, and 1 GB that stay free (`room.rs`): about 7 GB for the first image of the app and 8 to 9 GB for a later
one. The old image stays until the new one is written, as the process that writes it has the old one mapped. Without
room or memory, and also if writing fails, which the next build finds noted beside the images, `cargo ftlr` warns once
per build that the next changes build slowly, why, and what to do. `FTLR_WAIT=1`, for tests, does not look at the
disk first.

The image is not compressed. A build after a changed body really reads about 1.3 GB of the app's image, in pieces of
64 KB spread all over it, which a compressor in the style of LZ4 (1.5 GB/s on a core) would have to unpack first:
much more than such a build takes. All of it packs to 44 %, and what such a build does not read is most of it, but
which part that is shows only after one has run.

## Another worktree

The first build or check of a program in a target directory starts from the image that the same program (name,
features, profile; for checks, nearly the same crates) left in another one, as of another git worktree (`adopt.rs` in
`cargo-ftlr`). The image and its objects get a second name in the new directory, so that the other one may remove
them. Its list says what it was made of without the names of directories:

- a crate is as before if its arguments, variables, the files that its build script wrote and the program of its
  macros are the same, with the names of the target directory and the workspace taken out. For a crate that uses
  macros, the files of its package that are not `.rs` count too, as a macro may read them without telling;
- its sources are compared by their contents, as a checkout has other times. Where only they differ, the crate is
  patched or compiled again, like after a change;
- a function that has the name of the workspace or the target directory in its code, by `env!` or `option_env!` of
  a variable with such a name, is made again by a patch, like one with another body. Its crate is taken as it is. The
  image notes those functions (`baked_in`), and every patch from it makes them again, so that later changes stay on
  the short way. A build from it that cannot patch compiles their crates;
- a crate is compiled again if it has such a name elsewhere: in a constant, a static, a type, a `const fn` or `async
  fn`, what a macro wrote, or a `file!()` or panic location that shows one. So are all crates that use it. Checks do
  that for every such name.

Build scripts and proc macros that have local crates are kept in `FTLR_HOME/programs` like those of crates whose
sources never change (`cache.rs`): the key has their arguments and variables without the names of the directories
and what is in their root files, and the entry says what else was read, which is compared by its contents. Such a
program is not kept if it has the name of the workspace or the target directory in it, if a crate of it is outside
of the workspace, or if it uses a local macro, which may read files without telling.

When the compiler loads such an image, it changes the paths that it has to those of the new place (`remap.rs` in
`ftl-expand`). `file!()` and panic locations of the workspace are relative, and stay as they are. A build that fails
with a taken image is done again without it. If some crate is another one, the first build writes an image of its own,
where the disk has room. `FTLR_ADOPT=0` turns this off, and `FTLR_TIMES` says which crates were not as before, and why.
A macro that reads files outside of its package without saying so is not noticed, as cargo would not notice it in the
same worktree either.

In that app (4 cores, loaded by other work), the first build in a new worktree took 66 s instead of 184 s, and the
first check 39 s, of which 35 s are cargo's. The target of under 15 s and 5 s is not reached: build scripts and the
macros of local crates were still compiled anew then. One crate with `env!("CARGO_MANIFEST_DIR")` in a function took all
crates that use it along then.

## Builds without cargo

Cargo takes a while to find out that almost nothing changed, and it compiles again what it has to note about every
crate above a changed one. So when it had a program compiled, the compiler leaves a record of how it was called and
what the build was made of (`direct.rs`). The next `build` or `run` with the same command and variables only looks at
those files. If nothing but `.rs` files changed that are compiled into that one program, the compiler is called as
cargo would call it. Anything else is for cargo: other files, files that came or went, what build scripts or proc
macros are made of or watch, commands that may build more than one program. Cargo then builds the program again,
as its own record of it was removed. The new record is written after the build has ended, by a copy of the
process that stays behind; the next build waits for it. `FTLR_DIRECT=explain` tells why cargo was needed, and `0` turns this off.

With `--target`, for a triple that ftlr builds for, build scripts and macros are made in the directory of the host
and all else in that of the target; both are looked at and locked, and a macro whose program is elsewhere keeps the
build with cargo. A runner (`runner` in a configuration, `.._RUNNER`) does not matter for `build`; `run` is left to
cargo then.


## Checking

`cargo ftlr check` loads all crates of a command in one process and only types what somebody works on, with the
checks of `ftl-check`. It has an image and patches of bodies like a kept build, but makes no code. What was
found is kept with the lints and settings that it was found with, and is not told again with others. See
[check.md](check.md), also for what it does not find.

## The parts

| Crate | Task |
|---|---|
| `cargo-ftlr` | the command `cargo ftlr`, what cargo calls in place of rustc, and the compiler's `main` |
| `ftl-check` | what rustc refuses and code generation does not have to know, for `cargo ftlr check` |
| `ftl-lint` | lints, for `cargo ftlr clippy`, see [clippy.md](clippy.md) |
| `ftl-syntax` | lexer and parser, with a flat tree |
| `ftl-expand` | finds the files of crates, applies `cfg`, expands macros, runs the programs of proc macros |
| `ftl-resolve` | what each name means |
| `ftl-types` | type inference and the selection of impls; lifetimes are ignored. Some types depend on the values of constants, which it asks `ftl-lower` for |
| `ftl-lower` | from typed bodies to instructions: patterns, destructors, closures, futures, trait objects; evaluates constants |
| `ftl-ir` | the instructions, and a checker for them |
| `ftl-opt` | the optimizer: about 15 passes, most of them after FTLC's |
| `ftl-x64` | register allocation, x86-64 code and ELF objects |
| `ftl-alloc` | the memory of the compiler, and the image |
| `rustc_codegen_ftl` | a different use of the same back end: [a plugin for rustc](../crates/rustc_codegen_ftl/README.md) in place of LLVM |
| `rustc-names` | asks rustc for the types that it finds, to compare |

The upper parts are new; the lower ones (`ftl-ir`, `ftl-opt`, `ftl-x64`) began as a port of
[FTLC](https://github.com/rysana-os/ftlc)'s C++. They differ where Rust needs it: panics that destructors see,
functions with addresses, and objects that a normal linker takes.

**Proc macros** are compiled by ftlr as programs that talk to the compiler through a pipe, with a `proc_macro` of our
own (`tools/proc_macro`). They run in processes of their own, so one that crashes does not take the compiler along.

**What only the build needs** (proc macros and build scripts) is compiled much more often than it runs. Unless a
profile optimizes it, only small functions are put into their callers and the expensive passes are left out
(`FTL_LIGHT`). Macros are mostly made of `syn`, `quote` and `proc_macro2`: the first macro with a set of these
leaves an image in `FTLR_HOME`, from which others with the same set go on. Only those crates are taken from it,
all others are read from their sources again.

A macro or build script that is made only of crates from the registry or from git is also kept linked in
`FTLR_HOME/programs`, and the next target directory that wants it gets a copy (`cache.rs`). The key is all that
goes into it: the arguments and variables of each crate with the target directory taken out, what build scripts
wrote, and the compiler. `FTLR_SHARED=0` turns both off.

**C** is compiled by `gcc` behind the back of build scripts (`c.rs`): `ftlr-cc` leaves a job and returns, and the
link of what needs the object waits for it. What tests the compiler (`-Werror`, or a source in `OUT_DIR`) is compiled
at once, as its result is read. At most one job less than there are processors compiles at a time.

**Constants** are evaluated by an interpreter of the same instructions that become machine code.

**Panics** unwind. Each function that has something to destroy has one block for that, which is entered from every
call that may panic, and flags on the stack that say what there is to destroy.

**Closures** capture only the parts of variables that they use, as rustc does since the edition 2021. That is not only
about size: what a closure captures decides when it is destroyed.

**Futures** keep what lives across an `.await` in a struct, where values that are never needed at the same time share
their space (`spaces.rs` in `ftl-lower`).

**Threads.** Loading, names and types use one thread, with a second one that finishes the functions they make. The
other cores optimize, on copies, the functions whose callees are finished already (`early.rs` in `ftl-opt`); a
program is therefore made in depth, so that what is called is complete early. The optimizer then goes over the module
in its own order and takes such a result only where it would have come to the same (`ahead.rs`), so the output does
not depend on threads. Functions that call each other in a circle, and all that call these, are left to the optimizer,
which also does again what was made with another size or number of calls than turned out. The rest of the optimizer
and machine code use all cores.

**Optimization levels.** A function of a crate that cargo builds with `opt-level` 0 or 1, also an instance of one of
its generic functions, only has small functions put in place of its calls and one round of cleaning. Those of other
crates and of the standard library get all passes.

## Windows code

`ftl_ir::Target` says what a program is made for. For Windows (`ftl-x64`, `ftl-lower`):

- **Calls.** Between themselves, functions of Rust keep the convention that they have on Linux. `extern "C"`,
  `"system"`, `"win64"` and `"efiapi"` follow the rules of Windows (`codegen/win64.rs`, `cabi.rs`), `"sysv64"`
  those of Linux. A function that is called by the rules of Windows saves rsi, rdi and xmm6 to xmm15.
- **Objects** are COFF (`coff.rs`), with `.pdata` and `.xdata` for every function (`pdata.rs`). The blocks for
  panics are described as on Linux, which is what rustc for mingw does, too.
- **Panics** need `runtime/unwind_windows.rs` linked into the program: the `_Unwind_*` functions on top of
  `RtlUnwindEx`, without libgcc.
- **Variables of threads** are found through `_tls_index`; the C library has the directory of them.
- **`raw-dylib`**: `ftl_x64::import_object` writes the import tables.

**The driver** (`cargo-ftlr`). The target comes from `--target` in what cargo gives each compiler; the library has
its records (`library-windows-*`, lines of `library.txt` marked for a system) and its image for each. `unit.rs`
links with `windows.rs`, where `ftl_x64::import_object` of the `raw-dylib` functions that are used comes along.

Not there: `panic = "abort"`, functions with `...` defined in Rust and `va_arg`, unwind tables for `asm!` wrappers,
`"sysv64"` function pointer types whose arguments are structs. `cargo test -p ftl-x64 --test windows` runs the
code under Wine, which on Ubuntu needs `/run/user/UID` to exist. [windows.md](windows.md) tells how to use all
of this. The helpers of compiler-builtins for 128 bits are `extern "C"` on Windows, and are called that way.

## Tests

| | What |
|---|---|
| `cargo test` | unit tests; two worktrees of one workspace (`tests/worktrees.rs`); the programs in `tests/programs`, which must print the same with rustc and with ftlr; a library for C (`tests/foreign`); a package with tests of all kinds (`tests/tested`); and a workspace that changes step by step, for kept builds; a program that is grafted step by step (`tests/graft.rs`); and one for Windows that changes step by step (`tests/kept_windows.rs`) |
| `tools/ui.py` | rustc's own run-pass tests |
| `tools/drops.py` | random programs: are values destroyed in the right order, also if any step panics? |
| `tools/lengths.py` | random functions: does the optimizer decide comparisons correctly? |
| `tools/changes.py` | random changes to four crates: is a build that goes on from another one the same as a whole one? `--target x86_64-pc-windows-msvc` or `-gnu` asks it of Windows programs, under Wine |

With `FTL_VERIFY=1`, the instructions of every function are checked when it is made and after each pass.

## Variables for work on the compiler

`FTLR_KEEP=1` keeps what cargo gives to the compiler (`NAME.ftlr` next to the program), so that it can be run again alone:

    ftlr LIBRARY NAME.ftlr -HASH OUTPUT.o       # LIBRARY: the directory `library` in ~/.cache/ftlr/VERSION
    ftlr LIBRARY FILE.rs OUTPUT.o               # a program in one file; link it with `cc OUTPUT.o -lgcc_s -lm`

After a build that goes on from an image the records stay anyway, without the object, and the next one writes only
those that differ.

| | |
|---|---|
| `FTL_VERIFY=1` | checks the instructions after each pass |
| `FTL_DUMP=NAME`, `FTL_DUMP_OPT=NAME` | prints a function as it is made, and as it is after the optimizer |
| `FTL_NOOPT=1`, `FTL_QUICK=1` | without the optimizer, or only with its cheap passes |
| `FTL_LIGHT=1`, `FTL_LIGHT=0` | optimizes new functions only a little, or fully; `cargo ftlr` sets 1 for proc macros and build scripts at `opt-level` 0 |
| `FTL_THREADS=N` | how many threads one compilation uses |
| `FTL_EARLY=0`, `N` | does not optimize ahead while functions are made, or with N threads |
| `FTLR_OPT=full`, `light` | the optimization level for everything but the standard library, whatever the crates say |
| `FTL_MACRO_LOG=FILE` | lists the calls of proc macros with their times; with `FTL_MACRO_SHOW=TEXT` also the answers where this text was given |
| `FTL_TYPES=1` | says more in errors about types |
| `FTL_LINT_ALL=1` | `cargo ftlr check` checks the crates from crates.io and git, too: rustc accepts them, so all that is told is false |
| `FTL_IMAGE=0` | does not use the image |
| `FTLR_ADOPT=0` | the first build in a target directory does not take the image of another one |
| `FTLR_GRAFT=0`, `1` | never writes into programs, or also into small ones; `die` stops in the middle of that, for tests |
| `FTLR_WAIT=1` | builds end only when the next one can go on from them, and tell whether they went on from an image |
| `FTLR_DIRECT=0` | always asks cargo; `explain` tells why it was needed |
| `FTLR_TIMES=FILE` | adds how long the steps of a build took to a file |
| `FTL_PROGRESS=1` | tells what the compiler is doing, for very large programs |
