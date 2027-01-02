# The checks

Everything runs on GitHub's free machines. Each check also runs locally, with the same command.

| Workflow | When | What it tells |
|---|---|---|
| `CI` | each PR to `staging` | format, clippy, tests on Linux; **ftlr compiled by itself**, with the same tests; programs run on a real Windows; progress of the port to Mac and Windows |
| `Speed` | PR to `staging` that touches the compiler | the speed and memory against the base, and against an old version that stays the same |
| `Guard` | each PR to `staging` | whether the PR weakens what it is judged by |
| `Ecosystem` | by hand, or label `ecosystem` on a PR | the **score**: real open source projects, built and tested with rustc and with ftlr |
| `Nightly` | every day at 4 in the morning (Paris) on `staging`, started by `Daily`, or by hand | `CI`, `Ecosystem`, and random changes; in the morning a failure opens or adds to a `nightly` issue |
| `Release` | PR from `staging` to `main`, then the merge; by hand to rehearse | all of `Nightly`, then the package and its installation on three systems; after the merge, the version is published |

## Branches

- **`staging`** is where work goes: each PR targets it, and is merged by squashing.
- **`main`** is what is published. Only `staging` goes there, by a PR that is merged with a **merge commit**: after a squash, the two branches would
  no longer have a common history. Each merge publishes a version.

## Systems

ftlr runs on Linux x86-64. This is what is checked elsewhere.

- **Windows, the programs it makes.** Built on Linux, they run on a real Windows and are compared with those of rustc, including those that
  were changed in place after a change of the source. `tools/ci/windows.py`.
- **Windows and Mac, ftlr itself.** It does not run there yet. `tools/ci/port.py` compiles, links and tests each crate there, and tells what
  stops it. What works is written down in `tools/ci/port.json`: less fails, more is added to it.

GitHub sometimes has no Mac to give. On a PR to `staging`, `all` then passes with a warning; run the job again to know.

### `-msvc` programs

They need Microsoft's libraries, which `cargo xwin` downloads under Microsoft's licence. This check stays off until the owner of the
repository has accepted it for CI: *Settings → Secrets and variables → Actions → Variables*, create `MICROSOFT_LICENSE` with the value
`accepted`. The libraries are neither kept in a cache nor published.

## Measuring yourself

    python3 tools/ecosystem.py list
    python3 tools/ecosystem.py run ripgrep --out results      # one project
    python3 tools/ecosystem.py report results                 # the score, and the failures grouped by cause

Details: [tools/ecosystem/README.md](../tools/ecosystem/README.md). The reference score is in `tools/ecosystem/expected.json`; it can only go up.

    tools/ci/project.sh /tmp/project
    python3 tools/ci/speed.py /tmp/project OLD NEW            # two directories with cargo-ftlr and ftlr

Versions take turns on one machine, as machines differ, and what is short is repeated. The same compiler then agreed with itself within 2 % in
nine runs. The alarm against the base is at 10 %. Small steps back would pass one by one: `tools/ci/speed.json` names an old version, the anchor, and how
much of its time and memory ftlr may take at most. `--anchor DIR --accept` lowers that when ftlr is clearly better; it never goes up without
the owner.

## What guards the checks

Who improves the compiler is not to change how it is judged. `Guard` fails when a PR

- expects less in `expected.json`, `port.json` or `speed.json`, or takes out or sets up differently a project of the bench;
- takes out or ignores a test, makes one assert less, or takes lines out of a test program;
- changes a workflow, a tool that judges, or `AGENTS.md`.

What only adds or improves passes. For the rest, the owner reads the PR and gives it the label `owner-approved`; a new commit takes the label away.
`Guard` runs as the base has it, and only reads the PR. `tools/ci/guard.py BASE HEAD` says the same locally.

It cannot tell who uses an account: **an agent that works under the owner's account can give the label itself.** Give it an account of its own, with
write access and without the right to change settings.

## Publishing a version

1. On `staging`, a PR raises `version` in `Cargo.toml` and `Cargo.lock` (`cargo update --workspace` does the second). A version that is already
   published is refused.
2. Open a PR from `staging` to `main`. `Release` runs everything, except for the publication; `ready` stands for the whole.
3. Merge it with a merge commit. On `main` the package is made and installed once more, then the tag and the release are made. The checks
   run again only if the files are not exactly those that passed in the PR.

If GitHub had no Mac to give, `ready` fails: run the failed jobs again. The same holds after the merge; until then nothing is published.

The package is optimized with a profile of its own work, and comes with its licences, its SHA-256 and an attestation of where it was built:
`gh attestation verify FILE --repo OWNER/REPOSITORY`.

## Repository settings

To be done once, by the owner:

- *Settings → Actions → Policies*: a policy for the workflow `.github/workflows/guard.yml` that allows the event `pull_request_target`. GitHub
  has blocked this event in public repositories since December 2026: without the policy, `Guard` ends as `startup_failure`. Do this before
  `guard` is required, or nothing can be merged any more.
- *Settings → Rules*, one rule per branch, each with its target branch:
  - `staging`: require a PR, and the checks `all` and `guard`, with branches up to date before merging;
  - `main`: require a PR, and the check `ready`; allow merge commits only.
- *Settings → Rules*, on `v*` tags: block updates and deletions. Do not restrict their creation, or the release cannot make them.
- *Settings → Environments → release*: with yourself as a reviewer, each publication waits for your approval. Without one, it is automatic.
- *Settings → Actions → General*: require an approval before workflows of outside contributors run.
- Never connect a personal machine as a runner: a PR could run its code there.
