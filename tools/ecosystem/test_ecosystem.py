"""Tests of the bench itself, without network: python3 -m unittest discover tools/ecosystem"""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import report  # noqa: E402
from common import load_projects, shard, write_json  # noqa: E402
from errors import first_error, parse_tests, signature  # noqa: E402
from levels import NO_GPU, Project, find_lavapipe  # noqa: E402
from proc import clean_env, run  # noqa: E402


def result(name, error=None, **levels):
    all = {k: {"verdict": v, **({"error": error} if v == "fail" and error else {})} for k, v in levels.items()}
    return {"schema": 1, "kind": "ecosystem-result", "name": name, "rev": "a" * 40,
            "toolchain": {"rustc": "rustc 1.0"}, "levels": all, "tests": {}, "measures": {}}


def expected(**projects):
    return {"schema": 1, "projects": {n: {"rev": "a" * 40, "levels": v} for n, v in projects.items()}}


class Shards(unittest.TestCase):
    def test_every_project_in_exactly_one_lot_and_lots_alike(self):
        projects = [{"name": f"p{i}", "size": ("small", "medium", "large")[i % 3]} for i in range(30)]
        parts = [shard(projects, f"{i}/4") for i in range(1, 5)]
        self.assertEqual(sorted(p["name"] for part in parts for p in part), sorted(p["name"] for p in projects))
        weights = [sum({"small": 1, "medium": 3, "large": 8}[p["size"]] for p in part) for part in parts]
        self.assertLessEqual(max(weights) - min(weights), 8)
        self.assertEqual(parts, [shard(list(reversed(projects)), f"{i}/4") for i in range(1, 5)])

    def test_lots_are_numbered_from_one(self):
        for bad in ("0/2", "3/2", "a/b", "1"):
            with self.assertRaises(ValueError):
                shard([], bad)

    def test_the_list_is_well_formed(self):
        self.assertGreaterEqual(len(load_projects()), 40)


class Comparison(unittest.TestCase):
    def test_regression_progress_and_warning(self):
        results = {"a": result("a", build="fail", test="pass", edit="reference_fail")}
        old = expected(a={"build": "pass", "test": "fail", "edit": "pass"})
        regressions, progress, warnings = report.compare(results, old)
        self.assertEqual([r[1] for r in regressions], ["build"])
        self.assertEqual([r[1] for r in progress], ["test"])
        self.assertEqual([r[1] for r in warnings], ["edit"])

    def test_score_counts_only_what_is_judged(self):
        results = {"a": result("a", build="pass", check="fail", smoke="skip", test="reference_fail")}
        self.assertEqual(report.score(results), (1, 2))


class Accept(unittest.TestCase):
    def test_keeps_progress_and_refuses_a_step_back(self):
        old = expected(a={"build": "pass", "test": "fail"})
        new = report.accept({"a": result("a", build="pass", test="pass")}, old)
        self.assertEqual(new["projects"]["a"]["levels"], {"build": "pass", "test": "pass"})
        with self.assertRaises(ValueError):
            report.accept({"a": result("a", build="fail", test="pass")}, old)

    def test_a_step_back_is_written_with_its_reason(self):
        old = expected(a={"build": "pass"})
        new = report.accept({"a": result("a", build="fail")}, old, "nouvelle version", "2000-01-01")
        self.assertEqual(new["projects"]["a"]["levels"]["build"], "fail")
        self.assertEqual(new["worse"][0]["reason"], "nouvelle version")

    def test_a_skipped_level_does_not_erase_a_success(self):
        old = expected(a={"build": "pass"}, b={"build": "pass"})
        new = report.accept({"a": result("a", build="skip")}, old)
        self.assertEqual(new["projects"]["a"]["levels"]["build"], "pass")
        self.assertIn("b", new["projects"])

    def test_results_are_read_from_folders(self):
        with tempfile.TemporaryDirectory() as d:
            write_json(Path(d) / "x" / "a.json", result("a", build="pass"))
            write_json(Path(d) / "other.json", {"kind": "other"})
            self.assertEqual(list(report.load_results([d])), ["a"])


class Errors(unittest.TestCase):
    def test_alike_errors_are_one_group_the_widest_first(self):
        results = {
            "a": result("a", "error[E0308]: mismatched types: expected `u8` at src/a.rs:3:1", build="fail"),
            "b": result("b", "3/4 tests, error[E0308]: mismatched types: expected `Foo` at src/b.rs:90:7", test="fail"),
            "c": result("c", "error: linking failed", build="fail"),
        }
        groups = report.group_failures(results)
        self.assertEqual([sorted(g["projects"]) for _, g in groups], [["a", "b"], ["c"]])

    def test_where_it_happened_does_not_part_failures(self):
        said = "error: mismatched types: expected `A`, found `B`"
        groups = report.group_failures({
            n: result(n, where + said, build="fail") for n, where in
            (("a", ""), ("b", "the tests do not build: "), ("c", "12/40 tests, "), ("d", "after the change: "), ("e", "after taking it back: "))})
        self.assertEqual([sorted(g["projects"]) for _, g in groups], [list("abcde")])

    def test_panics_alike(self):
        a = "thread 'main' (123) panicked at src/x.rs:1:2: index out of bounds: the len is 3"
        b = "thread 'tests::y' (9) panicked at src/y.rs:40:9: index out of bounds: the len is 12"
        self.assertEqual(signature(a), signature(b))

    def test_first_useful_error(self):
        log = "Compiling x\nwarning: y\nerror[E0425]: cannot find value\n --> a.rs:1\nerror: could not compile `x`"
        self.assertEqual(first_error(log)[0], "error[E0425]: cannot find value")
        self.assertEqual(first_error(log, "time limit passed (1 s)")[0], "time limit passed (1 s)")

    def test_verdicts_by_name(self):
        log = ("     Running unittests src/lib.rs (target/debug/build/a/0/out/a-0123456789abcdef)\n"
               "test x::one ... ok\ntest two - should panic ... FAILED\ntest three ... ignored, slow\n"
               "     Running tests/t.rs (target/debug/build/a/1/out/t-0123456789abcdee)\n"
               "error: test failed, to rerun pass `--test t`\n")
        got = parse_tests(log)
        self.assertEqual(got["a src/lib.rs::x::one"], "ok")
        self.assertEqual(got["a src/lib.rs::two - should panic"], "FAILED")
        self.assertEqual(got["a src/lib.rs::three"], "ignored")
        self.assertEqual(got["t tests/t.rs::[executable]"], "FAILED")


class SecondTry(unittest.TestCase):
    def attempt(self, *verdicts):
        with tempfile.TemporaryDirectory() as d:
            project = Project({"name": "p", "repo": "r", "rev": "a" * 40}, Path(d), Path(d), {})
            todo = iter(verdicts)

            def build():
                verdict = next(todo)
                project.judge("build", verdict, **({"error": "boom"} if verdict == "fail" else {}))

            project.build = build
            project.attempt("build")
            return project.result["levels"]["build"]

    def test_a_failure_by_chance_is_a_fault_but_no_regression(self):
        got = self.attempt("fail", "pass")
        self.assertEqual(got, {"verdict": "flaky", "error": "boom"})
        entry = result("a", build="pass")
        entry["levels"]["build"] = got
        self.assertEqual(report.score({"a": entry}), (0, 1))
        self.assertIn("`boom`", report.markdown({"a": entry}, {}))
        expected = {"projects": {"a": {"rev": "r", "levels": {"build": "pass"}}}}
        regressions, progress, warnings = report.compare({"a": entry}, expected)
        self.assertEqual((regressions, progress, len(warnings)), ([], [], 1))
        self.assertEqual(report.accept({"a": entry}, expected)["projects"]["a"]["levels"], {"build": "pass"})

    def test_a_failure_twice_stays_one(self):
        self.assertEqual(self.attempt("fail", "fail")["verdict"], "fail")


class SoftwareGpu(unittest.TestCase):
    CONFIG = {"name": "p", "repo": "r", "rev": "a" * 40, "gpu": True,
              "smoke": {"file": "x.rs"}, "edit": {"file": "src/lib.rs", "after": "fn f()"}}

    def test_without_lavapipe_the_gpu_levels_are_skipped(self):
        with tempfile.TemporaryDirectory() as d:
            project = Project(self.CONFIG, Path(d), Path(d), {})
            project.lavapipe = None
            for level in ("smoke", "edit"):
                project.attempt(level)
                self.assertEqual(project.result["levels"][level], {"verdict": "skip", "reason": NO_GPU})

    def test_the_driver_is_found_by_its_file(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertIsNone(find_lavapipe([d]))
            (Path(d) / "lvp_icd.x86_64.json").write_text("{}")
            self.assertEqual(find_lavapipe(["/nowhere", d]), str(Path(d) / "lvp_icd.x86_64.json"))


class OwnList(unittest.TestCase):
    def test_the_projects_and_the_score_are_those_of_the_own_list(self):
        tool = Path(__file__).resolve().parents[1] / "ecosystem.py"
        public = Path(__file__).with_name("expected.json").read_bytes()
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "projects.toml").write_text(
                f'[[project]]\nname = "mine"\nrepo = "/mine"\nrev = "{"a" * 40}"\nsize = "small"\n')
            write_json(Path(d) / "out/results/mine.json", result("mine", build="pass"))

            def call(*args):
                return subprocess.run([sys.executable, tool, *args], env={**os.environ, "ECO_LIST": d},
                                      capture_output=True, text=True, check=True).stdout
            self.assertEqual([line.split()[0] for line in call("list").splitlines()], ["mine"])
            call("accept", f"{d}/out")
            self.assertIn('"mine"', (Path(d) / "expected.json").read_text())
        self.assertEqual(Path(__file__).with_name("expected.json").read_bytes(), public)


class Safety(unittest.TestCase):
    def test_secrets_do_not_reach_the_projects(self):
        source = {"PATH": "/bin", "GITHUB_TOKEN": "t", "AWS_SECRET_ACCESS_KEY": "s", "ACTIONS_RUNTIME_URL": "u",
                  "HTTPS_PROXY": "http://user:password@host", "NO_PROXY": "localhost"}
        env = clean_env(source, {"GITHUB_ENV": "x", "API_KEY": "k", "HOME": "/w"})
        self.assertEqual(env, {"PATH": "/bin", "NO_PROXY": "localhost", "HOME": "/w"})

    def test_a_command_that_takes_too_long_is_stopped(self):
        with tempfile.TemporaryDirectory() as d:
            done = run(["sh", "-c", "sleep 30 & sleep 30"], d, {"PATH": "/usr/bin:/bin"}, Path(d) / "log", 0.5, set())
            self.assertIn("time limit passed", done.stopped)
            self.assertLess(done.seconds, 10)


if __name__ == "__main__":
    unittest.main()
