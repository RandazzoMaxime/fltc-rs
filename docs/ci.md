# The checks

Everything runs on GitHub's free machines. Each check also runs locally, with the same command.

| Workflow | When | What it tells |
|---|---|---|
| `CI` | each PR, `main` | format, clippy, tests on Linux; programs run on a real Windows; progress of the port to Mac and Windows |
| `Speed` | PR that touches the compiler | the speed against that of the base, in turns on the same machine |
| `Ecosystem` | by hand, every night, or label `ecosystem` on a PR | the **score**: real open source projects, built and tested with rustc and with ftlr |
| `Nightly` | every night | `Ecosystem`, and random changes; a failure opens or adds to a `nightly` issue |
| `Release` | tag `v1.2.3`, or by hand to rehearse | all of the above, then the package, its installation on three systems, and a draft release |

## Systems

ftlr runs on Linux x86-64. This is what is checked elsewhere.

- **Windows, the programs it makes.** Built on Linux, they run on a real Windows and are compared with those of rustc, including those that
  were changed in place after a change of the source. `tools/ci/windows.py`.
- **Windows and Mac, ftlr itself.** It does not run there yet. `tools/ci/port.py` compiles, links and tests each crate there, and tells what
  stops it. What works is written down in `tools/ci/port.json`: less fails, more is added to it.

GitHub sometimes has no Mac to give. `all` then passes with a warning; run the job again to know.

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

Two runs of the same compiler already differ by 10 to 15 % on a shared machine: the alarm is at 25 %.

## Publishing a version

1. A PR changes `version` in `Cargo.toml` and `Cargo.lock`. Merge it.
2. Rehearse: *Actions → Release → Run workflow*. Everything runs, except for the publication.
3. `git tag v1.2.3 && git push origin v1.2.3` on the commit of `main`.
4. When everything is green, read the draft release again and publish it.

The package is optimized with a profile of its own work, and comes with its licences, its SHA-256 and an attestation of where it was built:
`gh attestation verify FILE --repo OWNER/REPOSITORY`.

## Repository settings

To be done once, by the owner:

- *Settings → Rules*: on `main`, require a PR and the check `all`; on `v*` tags, restrict who creates them.
- *Settings → Environments → release*: make yourself a reviewer, so that nothing leaves without an approval.
- *Settings → Actions → General*: require an approval before workflows of outside contributors run.
- Never connect a personal machine as a runner: a PR could run its code there.
