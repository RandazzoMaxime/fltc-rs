# fltc-rs

A Rust compiler without LLVM, to build large apps faster during development.

It is based on [ftlr](https://github.com/netrondev/ftlr) (commit `8da3080`): a complete Rust front end, proc macros included, and a
back end ported from [FTLC](https://github.com/rysana-os/ftlc). This repository adds speed after a change, its own `check` and
`clippy`, and programs for Windows.

## Numbers

A desktop app of 999 crates, with a user interface and GPU rendering, `dev` profile. Linux x86-64 VM, 4 cores, 15 GB, rustc 1.101.0.
"Top", "middle" and "bottom": a crate that 1, 27 or 128 others depend on.

| Build | rustc | ftlr | Speedup |
|---|--:|--:|--:|
| Cold | 520 s | 93 to 104 s | ×5 |
| In a new worktree | 520 s | 23 s | ×23 |
| Function body changed, top | 6.5 s | 0.46 s | ×14 |
| Middle | 10.7 s | 0.49 s | ×22 |
| Bottom | 25 s | 0.48 s | ×52 |
| For Windows (`-msvc`), cold | 376 s | 93 s | ×4 |
| For Windows (`-msvc`), body changed | not measured | 1.3 to 1.9 s | |

| Check | cargo | ftlr | Speedup |
|---|--:|--:|--:|
| `check`, cold | 159 s | 68 s | ×2.3 |
| `check`, body changed, top / middle / bottom | 1.7 / 3.7 / 7.9 s | 0.2 s | ×9 / ×18 / ×38 |
| `clippy`, cold | 155 s | 57 s | ×2.7 |
| `clippy`, body changed, top / bottom | 2.2 / 11 s | 0.38 / 0.30 s | ×6 / ×36 |

Adding a function, a struct, a field or an `impl` block takes 0.6 to 4 s to build and at most 1 s to `check`. Adding a `derive` still
takes 20 to 40 s to build.

**Verified.** The app opens, with screens identical to the pixel to those of rustc's binary, on Linux and under Wine. Its 3,323 tests
pass. About 4,000 random changes, compared with a full build: 0 differences. `clippy` finds 723 of the 731 warnings that the real one
gives for these rules, and adds none.

**Open source.** On 77 well-known projects, 337 of 383 levels give the same result as rustc (2027-01-02, [docs/ci.md](docs/ci.md)). A
`wgpu` computation and Vulkan commands through `ash`, on a GPU in software, are among them.

**Limits.** `check` refuses only 62 % of the wrong programs in rustc's tests. On a real Windows, only the test programs have run, not
yet the app. No debug information. The image that later builds start from takes 4.7 GB for this app, and up to 10 GB of free space.

Cold builds: one to five runs. Method and details: [2026-12-31](docs/reports/2026-12-31-large-app.md),
[2027-01-01](docs/reports/2027-01-01-fields-clippy-windows.md) and [its sequel](docs/reports/2027-01-01-windows-rebuilds-image.md).

## Use

    cargo install --profile dist --path crates/cargo-ftlr     # Rust 1.101 or later, Linux x86-64
    cargo ftlr build                                          # in the directory of an app; also run, test, check, clippy

- `tools/pgo.sh` gives a compiler that is about 18 % faster.
- `cargo ftlr check` takes the place of `cargo check` while you work, borrows included ([docs/check.md](docs/check.md)), and
  `cargo ftlr clippy` that of `cargo clippy`, with 587 rules ([docs/clippy.md](docs/clippy.md)). The real ones are still needed before
  merging, and what you ship is built with rustc.
- From Linux or WSL, `--target x86_64-pc-windows-msvc` or `-gnu` gives an `.exe` ([docs/windows.md](docs/windows.md)).

What comes next: [ROADMAP.md](ROADMAP.md). How it works: [docs/how-it-works.md](docs/how-it-works.md). Original manual:
[docs/README-ftlr.md](docs/README-ftlr.md). Licences: [NOTICE.md](NOTICE.md).
