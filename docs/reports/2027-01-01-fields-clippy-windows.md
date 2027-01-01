# Report of 2027-01-01: fields, `impl` blocks, clippy, worktrees, Windows

Follows the [report of 2026-12-31](2026-12-31-large-app.md). Same machine (Linux x86-64 VM, 4 cores, 15 GB), same app (999 crates, `dev`
profile), ftlr built by `tools/pgo.sh`, idle machine. The times of rustc are those of 2026-12-31, those of clippy are of the same evening.

## Speed

| | rustc, cargo | ftlr on 2026-12-31 | ftlr now | Speedup over rustc |
|---|--:|--:|--:|--:|
| Cold build (1 run) | 520 s | 99 s | 93 s | ×5.6 |
| Build, new worktree (1 run) | 520 s | 75 s | 23 s | ×23 |
| Build, body changed at the top / middle / bottom of the crates | 6.5 / 10.7 / 25 s | 0.49 / 0.47 / 0.46 s | 0.44 / 0.49 / 0.45 s | ×15 / ×22 / ×56 |
| clippy, cold (1 run) | 155 s | | 57 s | ×2.7 |
| clippy, body changed at the top / bottom | 2.2 / 11 s | | 0.38 / 0.30 s | ×6 / ×36 |

The goal of ×10 is still missed for cold builds, and for clippy in a crate at the top. In a new worktree, the first change takes 7 s (the
image is read from disk), the next ones about 1.5 s.

Other changes, one after another. Build: 2 to 3 series, with the disk almost full during the last two. Check: 2 series.

| Change | Build on 2026-12-31 | Build | Check |
|---|--:|--:|--:|
| Function, constant added; call | 0.6 to 0.7 s | 0.6 to 1.1 s | 0.3 to 0.4 s |
| Signature changed, `use` added | 1.0 s | 0.9 to 2.3 s | 0.4 to 0.5 s |
| Struct and enum added | 1.0 s | 1.6 to 1.9 s | 0.6 s |
| Field added, removed, of another type | 22 to 39 s | 0.9 to 4.3 s | 0.7 to 1.0 s |
| `impl` block added | 22 to 39 s | 1.5 to 3.8 s | 1.0 s |
| Value of a constant | | 1.6 to 3.9 s | 1.0 to 1.1 s |
| `impl Neg for S` added | | 2.1 to 2.6 s | 0.7 s |
| Variant added to an enum | | 2.0 to 2.5 s (7.2 s once) | 0.7 s |
| `impl Display for S` added | | 26 s | not measured |
| `derive` added, or new type with a `derive` | | 21 to 39 s | 5 s |

## clippy

587 rules ([list](../clippy-rules.md)). On the app, 723 of the 731 warnings that the real clippy gives for these rules, 0 too many, 1 of a
rule that we do not have. Missing are `explicit_auto_deref` (3), `dead_code` (2), and three single ones.

## Windows

`cargo ftlr build` builds the whole app for `x86_64-pc-windows-msvc` and for `-gnu`. Empty target, idle machine, one run, rustc without
debug information:

| | rustc | ftlr | Speedup |
|---|--:|--:|--:|
| `-msvc` | 376 s | 93 s | ×4.0 |
| `-gnu` | not measured | 74 s | |

Under Wine, with software Vulkan, two screens are identical to the pixel to those of rustc's `-msvc` binary. Test programs that do what
they do with rustc: 157 of 157 for `-msvc`, 158 of 158 for `-gnu`; 3 and 4 are left out, for reasons given in [windows.md](../windows.md).

## Verified

- 3,323 tests of the app's crates pass, 0 failures (code of the evening, before variants and the last rules were added).
- The app's screen is identical to the pixel after the changes made in place, and when built in a new worktree.
- `tools/changes.py`: about 2,100 random changes, including fields, `impl`, closures and variants, compared with a full build and partly
  with rustc: 0 differences.
- A second desktop app compiles (2 min 07), opens, and `check` finds no error in either.
- The test suite of the repository passes.

## Limits

- Windows: nothing has run on a real Windows, and panics in the middle of Microsoft's C++ code are the first thing to try there. Fast
  builds after a change came later, see [report (2)](2027-01-01-windows-rebuilds-image.md). For `-msvc`, backtraces have no function names.
  ftlr itself runs on Linux or WSL.
- The slow path: `derive`, a variant removed or changed, an `impl` removed, and traits whose methods are called everywhere (`Display`,
  `Clone`, `Default`).
- `check` and clippy do not see everything: the real ones stay the judges before merging.
- `cargo ftlr build` does not refuse an incomplete `match`; `check` tells it.
- The image to start from needs 10 GB of free space (less since then, see report (2)). Without it, a slow change makes all the next ones
  slow.

## What was proposed next

1. A new type with `derive`, and a `derive` that is added: the most common slow case.
2. Windows: try the `.exe` on a real machine.
3. Cold builds: typing and generation on several threads.
