# Report of 2027-01-01 (2): faster Windows rebuilds, a smaller image

Follows the [report of the morning](2027-01-01-fields-clippy-windows.md). Same machine (Linux x86-64 VM, 4 cores, 15 GB), same app (999
crates, `dev` profile), ftlr built by `tools/pgo.sh`, load 1 to 2.

## Windows builds after a change

Target `x86_64-pc-windows-msvc`, from Linux, with `cargo xwin env`. Before this work, each build did everything again.

| Change | Before | Now |
|---|--:|--:|
| Body of a function, repeated | 93 s | 1.3 to 1.9 s |
| Function, constant, signature, `use`, struct and enum added | 93 s | 1.6 to 2.9 s |
| Field, `impl`, value of a constant, type of a field | 93 s | 2.9 to 3.9 s |
| Field removed, `impl` of a trait, variant | 93 s | 2.3 to 3.3 s |
| `derive` added | 93 s | 25 to 32 s |
| First build, with the image to write (1 run) | 93 s | 116 s |

Two series, one change after another; the first change after a long build takes 8 s, the time to read the image again. The times of rustc
after a change were not measured for this target.

How: the objects of earlier builds are linked as they are, the old code jumps to the new one in the `.exe`, and cargo is no longer called
when only `.rs` files have changed, also with `--target`. Linking takes about 0.5 s; writing into the `.exe` without linking is not done.

## The image to start from

| | Before | Now |
|---|--:|--:|
| Size on disk, Linux app | 5.4 GB | 4.7 GB |
| Space needed, first build | 10 GB | 6.9 GB (measured before the size went down) |
| Peak memory, first build | 6.9 to 7.0 GB | 6.5 to 6.6 GB |
| First build, Linux, one run per version | 93 s | 104 s |
| Build after a change, Linux | 0.46 to 0.48 s | 0.46 to 0.49 s |

The earlier report gave 7.3 GB for the image: measured directly, it is 5.4. **The goal of half the size is not met.** What was gained was a
leak: the optimizer's working copies stayed in the image. When there is not enough space, ftlr says so, and how much it takes. With two
versions of the image while the old one is replaced, count on about 10 GB of free space at the peak.

Dropped: compressing the image. It would go down to 2.4 GB, but a build after a change reads 1.2 GB of it, so about 0.8 s more (estimate)
on top of 0.5 s today.

## Errors found on the way, and fixed

- A panic that went through a C function (`qsort`) did not drop the values of the Rust function that called it, on Linux too.
- Without cargo, a file outside the package, watched by the `build.rs` of a macro's dependency, could change without being seen: the program
  stayed the old one. This was already so in the version of the morning.

## Verified

- `-msvc` app after seven changes made in place: two screens identical to the pixel to those of rustc's app, under Wine. Linux app:
  identical too.
- Test programs compared with rustc under Wine: 158 of 158 for `-msvc`, 159 of 159 for `-gnu`.
- About 2,000 random changes on the three targets, 0 differences after them. The judge saw the three kinds of faults put in on purpose.
- The test suite of the repository passes; hash of the replay `0f9e96428537dc27` (it changes because of the first fix above).

## Not verified

A real Windows, and WSL: above all an `.exe` that is still open, which Windows refuses to replace and Wine lets go.

## What was proposed next

1. A `derive` that is added, or a new type with a `derive`: 25 to 30 s, the last common slow case.
2. A try on a real Windows machine.
3. The image: no longer keep the text and trees of crates from crates.io, about 1 GB to look into.
