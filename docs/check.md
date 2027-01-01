# cargo ftlr check

    cargo ftlr check                       # options as for `cargo check`: -p, --workspace, --all-targets, ..
    cargo ftlr check --message-format=json # for editors and tools, in the form of cargo

It takes the place of `cargo check` while you work, with an analysis of its own: rustc is not run.

**What it checks**: syntax, macros (also procedural ones), names, types and trait bounds of all local crates, as
far as ftlr's type checker knows them, and the families in [`ftl-check`](../crates/ftl-check/src/lib.rs). Errors
come with the codes and places of rustc where it has them.

**What it does not check**: lints and warnings (see [clippy.md](clippy.md)), a large part of what rustc refuses
(its own tests of errors tell how much: `tools/check_ui.py`), and crates from crates.io or git, which are taken
as they are. Procedural macros and build scripts of local crates are compiled as for a build, which finds their
type errors but no more. If a changed function returns `impl Trait`, it is compared with what it hid before; if that is
the same type, those that call it are not checked again. A program that passes may still fail to build with rustc. A program that rustc accepts should never
be refused; if it is, that is a mistake in ftlr.

With `--target x86_64-pc-windows-gnu` or `-msvc` it checks for Windows: what `cfg` leaves for that target, against
the standard library for it. One target at a time.

## How it works

1. `cargo check` runs with `cargo-ftlr` in place of rustc: libraries only leave their note, procedural macros and
   build scripts are compiled as for a build.
2. One process loads all crates of the command, and checks the bodies and items of the local ones, each once. No
   code is made (`checking.rs` in `cargo-ftlr`).
3. Before the bodies are typed, a copy of the process writes what is loaded to an image in `target/ftlr/check/`,
   with what was found next to it.
4. After a change, cargo is not asked while only sources of local crates differ (`direct.rs`). The run goes on
   from the image: if only bodies of functions changed, only those are checked (`patch.rs`, which also takes what
   [how-it-works.md](how-it-works.md#kept-builds) lists); otherwise the changed
   crates and those that use them. What was found before in the others is told again.

`FTLR_DIRECT=0` always asks cargo, `FTLR_KEPT=0` keeps no images.

The bodies of functions of crates from crates.io and git are not read, as nothing of them is checked, except
where something else may depend on them (`const fn`, `async fn`, `impl` in the signature, or an `impl` inside).

## How long it takes

A workspace of 230 local crates with 1.1 million lines (some 1,000 crates in all), on 4 cores with nothing else to do:

| | |
|---|--:|
| nothing built before on this machine | 68 s, most of it procedural macros and build scripts |
| an empty target directory | 11 s |
| nothing changed | 0.04 s |
| after a change of a body, in any crate | 0.2 s |
| after a new function, constant, struct or `use`, or another signature | 0.3 to 0.7 s |
| after another value of a constant | 0.4 s |
| after an `impl` without a trait | 1.5 s |
| after other fields, where the change is not taken in place, or an `impl` of a trait that goes | 5 to 11 s: the crate and those that use it |

In a new worktree, the first check starts from the image of another one, see
[how-it-works.md](how-it-works.md#another-worktree).

For each command there is one image, of 2.3 GB for that workspace (syntax trees and text of all crates), which
counts against `FTLR_KEPT`. Without room on the disk for it and about 1 GB more, or without the memory, it is not made,
a warning says why, and each check loads all again.
