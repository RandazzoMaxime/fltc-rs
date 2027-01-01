"""Fetches one project and judges its five levels, rustc being the reference."""
import fcntl
import glob
import os
import re
import shutil
import subprocess
import time
from pathlib import Path

from common import FAIL, FLAKY, LEVELS, LIST, PASS, REFERENCE, SCHEMA, SKIP, write_json
from errors import first_error, parse_tests, read_log
from proc import clean_env, kill_sessions, run

PROJECT_LIMIT = 2700
COMMAND_LIMIT = 900
MARKER = 'eprintln!("eco-edit");'
ICD_FOLDERS = ("/usr/share/vulkan/icd.d", "/usr/local/share/vulkan/icd.d", "/etc/vulkan/icd.d")
NO_GPU = "no software GPU: lavapipe is not installed (package mesa-vulkan-drivers)"


def find_lavapipe(folders=ICD_FOLDERS):
    """The Vulkan driver of Mesa that renders on the processor, if it is installed."""
    return next((str(p) for folder in folders for p in sorted(Path(folder).glob("lvp_icd*.json"))), None)


class Project:
    def __init__(self, config, work, out, toolchain):
        self.config, self.name = config, config["name"]
        self.root = work / self.name
        self.src, self.target = self.root / "src", self.root / "target"
        self.cargo_home = work / "cargo-home"
        self.logs = out / "logs" / self.name
        self.result_path = out / "results" / f"{self.name}.json"
        self.toolchain = toolchain
        self.lavapipe = find_lavapipe() if config.get("gpu") else None
        self.sessions = set()
        self.deadline = 0
        self.result = {"schema": SCHEMA, "kind": "ecosystem-result", "name": self.name,
                       "repo": config["repo"], "rev": config["rev"], "toolchain": toolchain,
                       "levels": {}, "tests": {}, "measures": {}, "notes": []}

    def env(self):
        tmp = self.root / "tmp"
        tmp.mkdir(parents=True, exist_ok=True)
        extra = {"HOME": str(self.root / "home"), "CARGO_HOME": str(self.cargo_home),
                 "CARGO_TARGET_DIR": str(self.target), "FTLR_HOME": str(self.root / "ftlr-home"),
                 "TMPDIR": str(tmp), "CARGO_TERM_COLOR": "never", "FTL_MEMORY": "10",
                 "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_PROFILE_TEST_DEBUG": "0",
                 "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
                 "RUSTUP_TOOLCHAIN": self.toolchain["name"]}
        # Always the software GPU, also where there is a real one: the same pixels everywhere.
        if self.lavapipe:
            extra.update({"VK_DRIVER_FILES": self.lavapipe, "VK_ICD_FILENAMES": self.lavapipe})
        extra.update(self.config.get("env", {}))
        return clean_env(os.environ, extra)

    def run(self, command, log, errors=None, timeout=None):
        left = max(5, self.deadline - time.monotonic())
        timeout = min(timeout or self.config.get("timeout", COMMAND_LIMIT), left)
        return run(command, self.src, self.env(), self.logs / log, timeout, self.sessions,
                   self.logs / errors if errors else None)

    def selection(self):
        args = [a for p in self.config.get("packages", []) for a in ("-p", p)]
        if features := self.config.get("features"):
            args += ["--features", ",".join(features)]
        if self.config.get("no_default_features"):
            args.append("--no-default-features")
        return args

    def cargo(self, ftlr, *args):
        return ["cargo", *(["ftlr"] if ftlr else []), *args]

    def replay(self, command):
        line = " ".join(f"'{a}'" if " " in a else a for a in command)
        return (f"python3 tools/ecosystem.py run {self.name} --keep --work WORK, then: "
                f"cd WORK/{self.name}/src && CARGO_HOME=WORK/cargo-home CARGO_TARGET_DIR=../target "
                f"FTLR_HOME=../ftlr-home CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 {line}")

    def judge(self, level, verdict, reason=None, **more):
        self.result["levels"][level] = {"verdict": verdict, **({"reason": reason} if reason else {}), **more}

    def failure(self, level, done, log, command, prefix="", text=None):
        message, excerpt = first_error(text if text is not None else read_log(self.logs / log), done.stopped)
        self.judge(level, FAIL, None, error=prefix + message, excerpt=excerpt,
                   log=f"logs/{self.name}/{log}", replay=self.replay(command))

    def measure(self, key, done):
        # The first measure stays: a second attempt does not start from nothing.
        self.result["measures"].setdefault(f"{key}_s", round(done.seconds, 2))
        if done.peak:
            self.result["measures"].setdefault(f"{key}_mb", done.peak >> 20)

    # Preparation.

    def prepare(self):
        """Gets the sources at the pinned commit and all dependencies. An error here is not a verdict."""
        shutil.rmtree(self.root, ignore_errors=True)
        shutil.rmtree(self.logs, ignore_errors=True)
        for d in (self.src, self.root / "home", self.logs, self.cargo_home):
            d.mkdir(parents=True, exist_ok=True)
        git = [["git", "init", "-q"], ["git", "remote", "add", "origin", self.config["repo"]],
               ["git", "fetch", "-q", "--depth", "1", "origin", self.config["rev"]],
               ["git", "checkout", "-q", "FETCH_HEAD"]]
        for i, command in enumerate(git):
            if self.run(command, f"git{i}.log").code:
                return "git: " + first_error(read_log(self.logs / f"git{i}.log"))[0]
        if self.config.get("submodules"):
            if self.run(["git", "submodule", "update", "--init", "--recursive", "--depth", "1"], "submodules.log").code:
                return "submodules: " + first_error(read_log(self.logs / "submodules.log"))[0]
        lock = LIST / "locks" / f"{self.name}.lock"
        if lock.exists():
            shutil.copy(lock, self.src / "Cargo.lock")
        elif not (self.src / "Cargo.lock").exists():
            self.result["notes"].append("no fixed Cargo.lock: the dependencies can change")
        if file := self.config.get("smoke", {}).get("file"):
            package = self.src / self.config["smoke"].get("dir", "")
            to = package / "examples" / "eco_smoke.rs"
            to.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(LIST / "smoke" / file, to)
            manifest = (package / "Cargo.toml").read_text(encoding="utf-8")
            if re.search(r"^autoexamples\s*=\s*false", manifest, re.MULTILINE):
                (package / "Cargo.toml").write_text(manifest + '\n[[example]]\nname = "eco_smoke"\n', encoding="utf-8")
        locked = ["--locked"] if lock.exists() else []
        if self.run(["cargo", "fetch", *locked], "fetch.log").code:
            return "cargo fetch: " + first_error(read_log(self.logs / "fetch.log"))[0]
        if self.run(["cargo", "ftlr", "setup"], "setup.log").code:
            return "cargo ftlr setup: " + first_error(read_log(self.logs / "setup.log"))[0]
        return None

    def settle(self):
        """Waits until ftlr has written what it writes in the background."""
        for lock in glob.glob(f"{self.target}/ftlr/*/incremental/*.ftlr/image-*.lock"):
            with open(lock) as f:
                for _ in range(600):
                    try:
                        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        break
                    except BlockingIOError:
                        time.sleep(0.2)

    # Levels.

    def build(self):
        # With the tests: ftlr makes no code for a library until a program uses it.
        args = ["build", *self.selection(), "--bins", *self.config.get("targets", ["--tests"])]
        ref = self.run(self.cargo(False, *args), "build-rustc.log")
        self.measure("rustc_cold", ref)
        if ref.code:
            return self.judge("build", REFERENCE, first_error(read_log(self.logs / "build-rustc.log"), ref.stopped)[0])
        command = self.cargo(True, *args)
        ftlr = self.run(command, "build-ftlr.log")
        self.measure("ftlr_cold", ftlr)
        self.settle()
        if ftlr.code:
            return self.failure("build", ftlr, "build-ftlr.log", command)
        self.judge("build", PASS)

    def check(self):
        args = ["check", *self.selection(), *self.config.get("targets", ["--tests"])]
        ref = self.run(self.cargo(False, *args), "check-rustc.log")
        if ref.code:
            return self.judge("check", REFERENCE, first_error(read_log(self.logs / "check-rustc.log"), ref.stopped)[0])
        command = self.cargo(True, *args)
        ftlr = self.run(command, "check-ftlr.log")
        if ftlr.code:
            return self.failure("check", ftlr, "check-ftlr.log", command)
        self.judge("check", PASS)

    def probe_build(self, ftlr, log):
        """Builds the program of the smoke test; returns the result and where the program is."""
        smoke = self.config["smoke"]
        kind, name = ("bin", smoke["bin"]) if "bin" in smoke else ("example", smoke.get("example", "eco_smoke"))
        args = self.selection()
        if "package" in smoke:
            args = ["-p", smoke["package"], *args[2 * len(self.config.get("packages", [])):]]
        command = self.cargo(ftlr, "build", *args, f"--{kind}", name)
        done = self.run(command, log)
        base = self.target / "ftlr" / "debug" if ftlr else self.target / "debug"
        return done, base / ("examples" if kind == "example" else "") / name, command

    def probe_run(self, program, tag):
        """What the program says and returns, without what differs between the two builds."""
        all = []
        for i, args in enumerate(self.config["smoke"].get("runs", [["--version"]])):
            log = f"smoke-{tag}-{i}.out"
            done = self.run([str(program), *args], log, errors=f"smoke-{tag}-{i}.err", timeout=120)
            out = read_log(self.logs / log).replace(str(self.target / "ftlr"), "TARGET")
            err = read_log(self.logs / f"smoke-{tag}-{i}.err")
            all.append((done.stopped or done.code, out.replace(str(self.target), "TARGET"), "eco-edit" in err))
        return all

    def smoke(self):
        if "smoke" not in self.config:
            return self.judge("smoke", SKIP, "no program to run")
        if self.config.get("gpu") and not self.lavapipe:
            return self.judge("smoke", SKIP, NO_GPU)
        done, program, command = self.probe_build(False, "smoke-build-rustc.log")
        if done.code:
            return self.judge("smoke", REFERENCE, first_error(read_log(self.logs / "smoke-build-rustc.log"))[0])
        reference = self.probe_run(program, "rustc")
        if self.probe_run(program, "rustc-again") != reference:
            return self.judge("smoke", SKIP, "unstable: the output changes between two runs with rustc")
        if isinstance(reference[0][0], str):
            return self.judge("smoke", REFERENCE, reference[0][0])
        self.reference_output = reference
        done, program, command = self.probe_build(True, "smoke-build-ftlr.log")
        self.settle()
        if done.code:
            return self.failure("smoke", done, "smoke-build-ftlr.log", command)
        got = self.probe_run(program, "ftlr")
        if got != reference:
            i = next(i for i, (a, b) in enumerate(zip(got, reference)) if a != b)
            text = (f"command {i}: code {got[i][0]} instead of {reference[i][0]}\n"
                    + read_log(self.logs / f"smoke-ftlr-{i}.err")[-3000:]
                    + "\n--- ftlr\n" + got[i][1][:1500] + "\n--- rustc\n" + reference[i][1][:1500])
            message = (f"output or code other than with rustc (code {got[i][0]}, expected {reference[i][0]}): "
                       + first_error(text)[0])
            return self.judge("smoke", FAIL, error=message[:400], excerpt=text[:5000],
                              log=f"logs/{self.name}/smoke-ftlr-{i}.out", replay=self.replay(command))
        self.judge("smoke", PASS)

    def test_command(self, ftlr, extra=(), targets=None):
        targets = targets if targets is not None else self.config.get("targets", ["--tests"])
        skips = [a for s in self.config.get("skip", []) for a in ("--skip", s["test"])]
        if any(s.get("exact") for s in self.config.get("skip", [])):
            skips.insert(0, "--exact")
        tail = [*extra, *(["--", *skips] if skips else [])]
        return self.cargo(ftlr, "test", *self.selection(), *targets, "--no-fail-fast", *tail)

    def run_tests(self, ftlr, log, targets=None):
        command = self.test_command(ftlr, targets=targets)
        done = self.run(command, log)
        return done, parse_tests(read_log(self.logs / log)), command

    def test(self):
        ref, reference, _ = self.run_tests(False, "test-rustc.log")
        good = {n for n, v in reference.items() if v == "ok"}
        if not good:
            why = first_error(read_log(self.logs / "test-rustc.log"), ref.stopped)[0]
            return self.judge("test", REFERENCE, why)
        done, got, command = self.run_tests(True, "test-ftlr.log")
        flaky = None
        if not got:
            # The tests did not even build: once more, as a level.
            flaky = first_error(read_log(self.logs / "test-ftlr.log"), done.stopped)[0]
            shutil.rmtree(self.target / "ftlr", ignore_errors=True)
            done, got, command = self.run_tests(True, "test-ftlr.log")
        differ = {n for n in good if got.get(n) != "ok"}
        unstable = set()
        if differ and got:
            # Once more with both, so that a test that changes by itself is no regression.
            _, reference2, _ = self.run_tests(False, "test-rustc-again.log")
            _, got2, _ = self.run_tests(True, "test-ftlr-again.log")
            unstable = {n for n in differ if reference2.get(n) != "ok" or got2.get(n) == "ok"}
            differ -= unstable
        ref_failed = sorted(n for n, v in reference.items() if v in ("FAILED", "unfinished"))
        self.result["tests"] = {
            "compared": len(good - unstable), "passed": len(good - unstable - differ),
            "failed": sorted(n for n in differ if n in got),
            "missing": sorted(n for n in differ if n not in got),
            "reference_failed": ref_failed, "unstable": sorted(unstable)}
        if ref_failed:
            self.result["notes"].append(f"{len(ref_failed)} failures with rustc, not counted")
        if not differ:
            if done.stopped:
                return self.failure("test", done, "test-ftlr.log", command)
            if flaky:
                return self.judge("test", FLAKY, error=flaky, log=f"logs/{self.name}/test-ftlr.log", replay=self.replay(command))
            return self.judge("test", PASS)
        log = read_log(self.logs / "test-ftlr.log")
        if not got:
            return self.failure("test", done, "test-ftlr.log", command, "the tests do not build: ")
        # Name the first failing test and show what it printed.
        worst = sorted(differ, key=lambda n: (n.endswith("[executable]"), got.get(n) is None, n))[0]
        short = worst.split("::", 1)[1]
        marker = f"---- {short} stdout ----"
        text = log[log.index(marker):][:3000] if marker in log else log
        self.failure("test", done, "test-ftlr.log", command, f"{len(differ)}/{len(good)} tests, ", text)

    def edit(self):
        edit = self.config.get("edit")
        if not edit:
            return self.judge("edit", SKIP, "no change described")
        if self.config.get("gpu") and "smoke" in self.config and not self.lavapipe:
            return self.judge("edit", SKIP, NO_GPU)
        path = self.src / edit["file"]
        old = path.read_text(encoding="utf-8") if path.exists() else ""
        if old.count(edit["after"]) != 1:
            return self.judge("edit", SKIP, f"marker missing or repeated in {edit['file']}")
        # The body starts after the first brace at the end of a line, as signatures may take several.
        brace = re.compile(r"\{[ \t]*\n").search(old, old.index(edit["after"]))
        if not brace:
            return self.judge("edit", SKIP, f"no body after the marker in {edit['file']}")
        new = old[:brace.end()] + edit.get("insert", MARKER) + "\n" + old[brace.end():]
        if "smoke" in self.config:
            return self.edit_with(path, old, new, self.edit_smoke)
        return self.edit_with(path, old, new, self.edit_tests)

    def edit_smoke(self, ftlr, tag):
        done, program, command = self.probe_build(ftlr, f"edit-{tag}.log")
        return done, None if done.code else self.probe_run(program, f"edit-{tag}"), command

    def edit_tests(self, ftlr, tag):
        done, got, command = self.run_tests(ftlr, f"edit-{tag}.log", targets=["--lib"])
        return done, got or None, command

    def edit_with(self, path, old, new, build):
        # Both compilers start from the unchanged source.
        for ftlr in (False, True):
            done, before, command = build(ftlr, f"before-{'ftlr' if ftlr else 'rustc'}")
            self.settle()
            if before is None:
                if not ftlr:
                    return self.judge("edit", REFERENCE, "rustc fails before the change")
                return self.failure("edit", done, "edit-before-ftlr.log", command, "before the change: ")
            if not ftlr:
                original = before
        try:
            path.write_text(new, encoding="utf-8")
            ref, expected, _ = build(False, "changed-rustc")
            self.measure("rustc_edit", ref)
            if expected is None:
                return self.judge("edit", REFERENCE, "rustc refuses the change")
            done, got, command = build(True, "changed-ftlr")
            self.measure("ftlr_edit", done)
            self.settle()
        finally:
            path.write_text(old, encoding="utf-8")
        for step, value, want in (("changed", got, expected), ("reverted", None, original)):
            if step == "reverted":
                done, value, command = build(True, "reverted-ftlr")
                self.settle()
            if value != want:
                log = f"edit-{step}-ftlr.log"
                prefix = "after the change: " if step == "changed" else "after taking it back: "
                if value is None:
                    return self.failure("edit", done, log, command, prefix)
                return self.judge("edit", FAIL, error=prefix + "result other than that of a full build",
                                  excerpt=f"got: {str(value)[:2000]}\nexpected: {str(want)[:2000]}",
                                  log=f"logs/{self.name}/{log}", replay=self.replay(command))
        self.judge("edit", PASS)

    def attempt(self, level):
        """Judges a level; a failure gets a second try from nothing, which tells chance from a regression."""
        getattr(self, level)()
        first = self.result["levels"][level]
        if level == "test" or first["verdict"] != FAIL:
            return
        shutil.rmtree(self.target / "ftlr", ignore_errors=True)
        getattr(self, level)()
        if self.result["levels"][level]["verdict"] == PASS:
            self.result["levels"][level] = {**first, "verdict": FLAKY}

    def go(self, keep):
        start = time.monotonic()
        self.deadline = start + PROJECT_LIMIT
        try:
            error = self.prepare()
            if error:
                self.result["infrastructure"] = error
                for level in LEVELS:
                    self.judge(level, SKIP, "could not be prepared: " + error)
            else:
                # `build` first, so that its time is that of a build from nothing.
                for level in ("build", "check", "smoke", "test", "edit"):
                    self.deadline = max(self.deadline, time.monotonic() + 60)
                    self.attempt(level)
                    verdict = self.result["levels"][level]["verdict"]
                    print(f"  {self.name}: {level}: {verdict}", flush=True)
        finally:
            kill_sessions(self.sessions)
            self.result["seconds"] = round(time.monotonic() - start, 1)
            if self.target.exists():
                du = subprocess.run(["du", "-sm", str(self.root)], capture_output=True, text=True)
                self.result["measures"]["disk_mb"] = int(du.stdout.split()[0]) if du.stdout else 0
            write_json(self.result_path, self.result)
            if not keep:
                shutil.rmtree(self.root, ignore_errors=True)
        return self.result
