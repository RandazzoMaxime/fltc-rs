# Roadmap

The aim: to be the everyday compiler, and to leave to rustc what you ship.

The numbers aimed at are targets, not promises. "Today" refers to the measurements in the [README](README.md), on a desktop app of 999
crates.

## Steps, in order

### 1. Trust

- [ ] Try it on a real Windows: a complete app, panics through C++, an `.exe` still open during a build. The test programs already run
  there in CI.
- [x] Build 77 well-known open source projects every night, GPU, 3D and maps among them, run their tests, and compare with rustc: 337 of
  383 levels on 2027-01-02 ([docs/ci.md](docs/ci.md)).

**Done when** 95 % of these projects pass and each failure has its issue.

### 2. No common slow case left

- [ ] A `derive` that is added, and a new type that has one (20 to 40 s today).
- [ ] A variant that is removed or changed, the value of a `static`, a tuple struct.
- [ ] An `impl` of a trait whose methods are called everywhere: `Display`, `Clone`, `Default`.

**Done when** 95 % of real changes take less than 3 s, for Linux and for Windows.

### 3. Debugging

- [ ] Line numbers in backtraces and profilers.
- [ ] Variables in the debugger.
- [ ] Function names in `-msvc` backtraces.

**Done when** a breakpoint set in the editor stops in the right place.

### 4. A `check` to rely on

- [ ] Catch more errors, one family after another, measured on rustc's tests.
- [ ] Connect it to editors.

**Done when** 85 % of wrong programs are refused (62 % today), still with almost no correct one refused.

### 5. Lighter

- [ ] An image of 2 to 3 GB to start from (4.7 GB today), for example without the text and trees of crates from crates.io.
- [ ] Less memory for the first build (6.5 GB today).

**Done when** a large app builds on a 16 GB laptop without a second thought.

### 6. Cold builds

- [ ] Type-check and generate code on several threads. This is a bet: it touches the heart of the compiler.

**Done when** a cold build takes less than 60 s (93 to 104 s today).

### 7. Other machines

- [ ] Apple Silicon. This is the other bet: it takes a whole ARM code generator.
- [ ] Run ftlr directly on Windows. What is in the way is listed in [docs/windows.md](docs/windows.md#running-ftlr-on-windows).

**Done when** the same tests pass on each platform.

## Why this order

- A fast compiler that is wrong once is abandoned: trust comes before speed.
- Without line numbers, people go back to rustc at the first hard bug. A cold build, on the other hand, is rare.

## All along

- **Documentation**: correct [docs/README-ftlr.md](docs/README-ftlr.md), which still describes ftlr without borrow checking or warnings.
- **File size**: a limit on lines that CI enforces. The largest file has 4,300.
- **Speed**: a measurement in each PR, against the base and against an old version, so that small slowdowns are seen together.
- **Ties with [ftlr](https://github.com/netrondev/ftlr)**: offer it the fixes that are of general use.

## Out of scope

- Production builds: LLVM optimizes better, and rustc stays the reference.
- All clippy rules: the 587 present are enough, others are added when they are missed in use.
