# The ecosystem bench: real open source projects

`tools/ecosystem.py` builds well-known projects with ftlr and compares each step with rustc. It gives a score, which should only go up.

## Running it

`cargo-ftlr` (up to date), `cargo` and `rustc` come from `PATH`. Linux x86-64, Python 3.11, `git`, a C compiler and the libraries that the
projects ask for. On Ubuntu: `mesa-vulkan-drivers libvulkan1 python3-dev libsqlite3-dev perl`.

    tools/ecosystem.py list                          # the projects
    tools/ecosystem.py run ripgrep                   # one project; without a name, all of them
    tools/ecosystem.py run --shard 2/6               # one shard of six (shards start at 1)
    tools/ecosystem.py report target/ecosystem --markdown report.md

`run` writes to `--out` (`target/ecosystem` by default) and works in `--work` (`$TMPDIR/ftlr-ecosystem-UID` by default), which must not be
below a Cargo project. The sources and builds of a project are deleted after it, except with `--keep`. The exit code is 2 if a project could
not be prepared (network, repository).

## Reading the score

Five levels per project, each on its own:

| Level | Passes if |
|---|---|
| `check` | `cargo ftlr check` (tests included) accepts what `cargo check` accepts |
| `build` | programs and tests build |
| `smoke` | a small program gives the same output and the same exit code as with rustc |
| `test` | each test that passes with rustc passes, under the same name |
| `edit` | after a change in a function body, and after taking it back: the same result |

Score = levels passed / levels judged. `–` (skipped) and `⊘` (rustc fails too) do not count. A test whose verdict changes in a second run is
unstable and does not count. A level that fails is run once more, from nothing for ftlr: if it passes then, it is marked 🎲. That is a fault
of ftlr, grouped with the others: it does not count as passed, but is no regression. Times and memory are only a hint: a shared machine, a
single run.

`report` compares with [expected.json](expected.json) and exits with 1 on a **regression** (a level expected to pass that fails).
`--complete` also fails if projects are missing. Progress is written down by:

    tools/ecosystem.py accept target/ecosystem

A step back is only written down with `--allow-worse "reason"`, which is kept in `expected.json`. One lucky run is not progress: for a level
that was unstable, look at several runs first.

## Replaying a failure

The report groups failures by their first error: fix the group that touches the most projects first. For each failure, `results/NAME.json`
gives `error`, `excerpt`, `log` (the complete log in `logs/`) and `replay`, the exact command:

    tools/ecosystem.py run NAME --keep --work /tmp/w
    cd /tmp/w/NAME/src && CARGO_HOME=../../cargo-home CARGO_TARGET_DIR=../target FTLR_HOME=../ftlr-home \
      CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 cargo ftlr test ...

## Adding a project

An entry in [projects.toml](projects.toml):

- `name`, `repo`, `rev` (complete SHA, the tag in a comment), `size` (`small`, `medium`, `large`, to balance the shards);
- where needed `packages`, `features`, `no_default_features`, `targets` (`["--tests"]` by default), `env`, `timeout`, `submodules`;
- `skip = [{ test = "pattern", reason = "why" }]`: network, time of day, root rights, trybuild. Never because ftlr fails;
- `gpu = true` for a project that computes or draws on a GPU. Its commands only see lavapipe, the software GPU of Mesa
  (`mesa-vulkan-drivers`). Without it, `smoke` and `edit` are skipped, never passed;
- `smoke`: `{ bin = "x", runs = [["--version"]] }`, or `{ file = "x.rs", runs = [[]] }` for a library (the file in `smoke/` becomes an
  example of the package; `package` and `dir` name a member of a workspace);
- `edit = { file = "...", after = "signature", insert = "..." }`: the line is added at the start of the body that follows the marker, which is
  there only once in the file. By default `eprintln!("eco-edit");`; in a `no_std` crate, use
  `insert = "let _ = core::hint::black_box(0xec0u32);"`.

If the repository has no `Cargo.lock`, fix one in `locks/NAME.lock` (`cargo generate-lockfile`). Then `run NAME`: no level should be `⊘`, and
`accept` writes its state down.

## Your own list

With `ECO_LIST=DIR`, all commands use the list in `DIR` instead of this one: `projects.toml`, and where needed `locks/`, `smoke/` and
`expected.json`, which `accept` writes there. So you can hold ftlr against your own projects, public or not, without a word about them in
this repository:

    ECO_LIST=~/my-list tools/ecosystem.py run --out ~/my-list/out

`repo` can be the path of a local clone. Results name your projects and quote their errors: keep `--out` outside this repository, and do
not paste a report of private code into an issue.

## Safety

This bench runs code of others. The projects only get a short list of environment variables, never a secret, and their `HOME`, Cargo cache
and temporary files are in `--work`. **It is not a sandbox**: the code can read and write all that the user can. So the job that runs it must
have neither a secret nor a token that can write.

Tests of the bench itself, without network: `python3 -m unittest discover tools/ecosystem`.
