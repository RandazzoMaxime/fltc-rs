# cargo ftlr clippy

    cargo ftlr clippy                       # options as for `cargo ftlr check`
    cargo ftlr clippy -- -D warnings        # -A, -W, -D, -F and --no-deps after `--`
    cargo ftlr clippy --message-format=json

Lints by an analysis of our own, in the way of [`check`](check.md): neither rustc nor clippy is run, an image is
kept, and after a change of a body only that body is looked at again. Errors of `check` come with them. A `deny`
gives exit code 101.

## The rules

All of them are in [clippy-rules.md](clippy-rules.md), which a test writes, with their group and level. Each family
is a file in `crates/ftl-lint/src/rules`. A lint that the command, a `[lints]` table or an attribute asks for and that
we do not have is named at the end of a run: it was not checked.

Levels come from the flags that cargo gives rustc (`[lints]`, `RUSTFLAGS`), those after `--`, and
`allow`/`warn`/`deny`/`forbid`/`expect` on crates, modules, items and statements. Groups count. `clippy.toml` gives the
thresholds and lists that the rules use (`config.rs`), `msrv`, and what is allowed in tests; `rust-version` of a
package is its `msrv`, and `#[clippy::msrv]` that of an item. Crates of the workspace get all lints and `cfg(clippy)`,
other local crates those of rustc.

## What it does not do

- The other lints of clippy and rustc, the other keys of `clippy.toml`, and `cfg_attr(clippy, ..)` in crates outside
  of the workspace.
- Suggestions that tools can apply, and `--fix`.
- What macros wrote is mostly passed over, so some lints miss what clippy finds in a local `macro_rules!`.
- Lints that need the view of the borrow checker (`redundant_clone`, much of `unnecessary_to_owned`).
- `unused_imports` goes by names, and does not look at `pub(..) use` or globs. `dead_code` goes by names for constants
  and statics; a field or variant is only said to be dead if its struct or enum is built, and nothing is said of a
  crate in which a body could not be typed. `deprecated` misses names in `use`.

## After a change

The file next to the image keeps for each crate the lines that were told of it and what its definitions left.
Only the crates in which something changed are read and told anew, and only their `Finish` passes run again.
A new or removed function goes the same way as a changed body, where [`check`](check.md) can take it in place.

## Adding a rule

A file in `crates/ftl-lint/src/rules` with a `RULES` is found by the build; nothing else changes.

```rust
static MY_LINT: Lint = lint("clippy::my_lint", Group::Style);
pub static RULES: &[Rule] = &[Rule { lints: &[&MY_LINT], pass: Pass::Body(my_lint) }];
```

A pass is `Item` (each definition: signatures, syntax), `Body` (the typed tree; `tree.spans` says where each
expression was written) or `Finish` (the whole crate, from the facts that other passes left with `Cx::fact`: a
rule that needs other bodies has to go this way, or it goes stale after a change). `Cx::emit` applies the levels.
Pass over what macros wrote (`Cx::from_macro`), and say nothing in doubt. Take message and conditions from
`clippy_lints`.

## How it is compared

    tools/clippy_app.py REFERENCE.json OURS.json [-v LINT]      # both from --message-format=json
    tools/clippy_ui.py rust-clippy/ target/release/cargo-ftlr [LINT ..] [-v]

On a desktop app (226 local crates, 4 cores), against clippy 1.101: 550 of the 560 warnings of the lints above
(98.2 %), 4 that clippy does not give. On the crates of this repository, with the further lints asked for, against the
real `cargo clippy`: more than 99 % of the places found. After a change of a body or a new
function in one crate, on a machine with other work: 0.65 to 0.85 s (clippy 2.2 to 11 s); nothing changed: 0.15 s; all anew with dependencies built: 55 to 90 s. The image is 4.1 GB.

On the tests of clippy for these rules (19 files that load, 4 that do not): 171 of 262 places found (65 %), 26 that
clippy does not give. Their corner cases are much wider than what the app has.
