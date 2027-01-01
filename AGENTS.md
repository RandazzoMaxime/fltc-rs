# Working on fltc-rs

A Rust compiler without LLVM, called through `cargo ftlr`. What it does: [README.md](README.md). What comes next: [ROADMAP.md](ROADMAP.md).
How it works: [docs/how-it-works.md](docs/how-it-works.md). The checks: [docs/ci.md](docs/ci.md).

## Branches

Start from `staging`, and make each PR one to `staging`. `main` is what is published: only `staging` goes there, and each merge makes a release.

## The loop

1. **Choose**: the last run of the morning on `staging` gives a score and the failures grouped by cause (Actions tab, `Nightly` workflow). Take the cause that
   touches the most projects. A wrong program comes before a refusal, a refusal before slowness.
2. **Reproduce** it locally: `python3 tools/ecosystem.py run NAME`, then reduce it to the smallest program that shows the fault.
3. **Write the test first**: a program in `tests/programs/src/bin/`, which `cargo test` compares with rustc. See it fail.
4. **Fix the cause**, not the project.
5. **Verify**: `cargo fmt`, `cargo clippy --release --all-targets -- -D warnings`, `cargo test --release`, then
   `python3 tools/changes.py --steps 40 --seed N --rustc 10` if builds after a change are concerned.
6. **Keep the progress**: `python3 tools/ecosystem.py accept DIR` only goes up.
7. **One PR per subject**, with the score before and after. The `ecosystem` label runs all projects on the PR.

## What is not done

- Weakening a check to make it pass: removing a test or a project, lowering `tools/ecosystem/expected.json` or `tools/ci/port.json`, adding an
  exception without its reason. `Guard` finds it, and only the owner gives the label `owner-approved`. Ask for a step back that is wanted.
- Making a program wrong, or hiding an error, to go faster: in the slightest doubt, a build after a change does everything again.
- Recognizing a project by its name in the compiler.
- Merging your own work, pushing to `main` or `staging`, opening a PR to `main`, raising the version, unless the maintainer asked
  for it.

## Public repository

- No secret, no path of a machine, no name of a private project, no link to an agent session: not in files, commit messages or PRs.
- No Microsoft file (CRT, SDK), neither in the repository nor in an artifact.

## Style

- Everything in English: code, comments, documents, messages of the tools, commits, PRs and issues. Short sentences, commits in the
  imperative.
- `unsafe` only where it is needed, with `// SAFETY:`. No new dependency without discussing it.
