"""The guard, on a small repository that is made worse in each of the ways it is there for."""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import guard  # noqa: E402

PROJECT = '[[project]]\nname = "{}"\nrepo = "r"\nrev = "{}"\n'
START = {
    "tools/ecosystem/expected.json": json.dumps({"projects": {"a": {"levels": {"build": "pass", "test": "fail"}, "tests_passed": 9}}}),
    "tools/ecosystem/projects.toml": PROJECT.format("a", "1"),
    "tools/ci/port.json": json.dumps({"darwin": {"x": "link"}}),
    "tools/ci/speed.json": json.dumps({"anchor": "1", "most": {"build": 1.0}}),
    "tools/ci/guard.py": "old",
    "crates/x/src/lib.rs": "#[test]\nfn one() {}\n#[test]\n#[should_panic]\nfn two() {}\n",
    "crates/x/tests/t.rs": "#[test]\nfn all() {\n    assert!(f());\n    assert!(g());\n}\n",
    "tests/programs/src/bin/p.rs": "fn main() {\n    println!(\"1\");\n}\n",
    "tests/programs/not-on-windows.txt": "a\n",
    "README.md": "x",
}


class Guard(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(d.name)
        self.git("init", "-q")
        self.base = self.commit(START)

    def git(self, *args):
        who = ["-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false"]
        return subprocess.run(["git", *who, *args], check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, files):
        for path, text in files.items():
            path = Path(path)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.unlink() if text is None else path.write_text(text)
        self.git("add", "-A")
        self.git("commit", "-qm", "x", "--allow-empty")
        return self.git("rev-parse", "HEAD")

    def found(self, **files):
        """What is weaker after a change of one file, `path` and `text`."""
        return list(guard.weaker(self.base, self.commit({files["path"]: files["text"]})))

    def test_what_is_better_passes(self):
        better = {
            "tools/ecosystem/expected.json": json.dumps({"projects": {
                "a": {"levels": {"build": "pass", "test": "pass"}, "tests_passed": 10}, "b": {"levels": {"build": "fail"}}}}),
            "tools/ecosystem/projects.toml": PROJECT.format("a", "1") + PROJECT.format("b", "2"),
            "tools/ci/port.json": json.dumps({"darwin": {"x": "test"}, "windows": {"x": "check"}}),
            "tools/ci/speed.json": json.dumps({"anchor": "1", "most": {"build": 0.9}}),
            "crates/x/src/lib.rs": START["crates/x/src/lib.rs"] + "#[test]\nfn three() {}\n",
            "tests/programs/src/bin/p.rs": "fn main() {\n    println!(\"1\");\n    println!(\"2\");\n}\n",
            "tests/programs/src/bin/q.rs": "fn main() {}\n",
            "README.md": "y",
        }
        self.assertEqual(list(guard.weaker(self.base, self.commit(better))), [])

    def test_what_is_weaker_is_found(self):
        score = "tools/ecosystem/expected.json"
        for name, path, text in [
            ("a level less", score, json.dumps({"projects": {"a": {"levels": {"build": "flaky"}, "tests_passed": 9}}})),
            ("a project less", score, json.dumps({"projects": {}})),
            ("fewer tests", score, json.dumps({"projects": {"a": {"levels": {"build": "pass"}, "tests_passed": 8}}})),
            ("no score", score, None),
            ("no score to read", score, "{"),
            ("a skipped test", "tools/ecosystem/projects.toml", PROJECT.format("a", "1") + 'skip = [{ test = "t", reason = "r" }]\n'),
            ("another revision", "tools/ecosystem/projects.toml", PROJECT.format("a", "2")),
            ("no project", "tools/ecosystem/projects.toml", ""),
            ("less of the port", "tools/ci/port.json", json.dumps({"darwin": {"x": "check"}})),
            ("slower", "tools/ci/speed.json", json.dumps({"anchor": "1", "most": {"build": 1.1}})),
            ("another anchor", "tools/ci/speed.json", json.dumps({"anchor": "2", "most": {"build": 1.0}})),
            ("nothing to be as fast as", "tools/ci/speed.json", json.dumps({"anchor": "1", "most": {}})),
            ("the guard itself", "tools/ci/guard.py", "new"),
            ("a new workflow", ".github/workflows/x.yml", "on: push"),
            ("a test less", "crates/x/src/lib.rs", "#[test]\nfn one() {}\n"),
            ("an ignored test", "crates/x/src/lib.rs", "#[test]\nfn one() {}\n#[test]\n#[ignore]\n#[should_panic]\nfn two() {}\n"),
            ("a commented test", "crates/x/src/lib.rs", "#[test]\nfn one() {}\n// #[test]\n"),
            ("a file of tests less", "crates/x/src/lib.rs", None),
            ("a test that asserts less", "crates/x/tests/t.rs", "#[test]\nfn all() {\n    assert!(f());\n}\n"),
            ("a program less", "tests/programs/src/bin/p.rs", None),
            ("a program that says less", "tests/programs/src/bin/p.rs", "fn main() {\n}\n"),
            ("an exception more", "tests/programs/not-on-windows.txt", "a\nb\n"),
        ]:
            with self.subTest(name):
                self.assertEqual(len(self.found(path=path, text=text)), 1)
                self.git("reset", "-q", "--hard", self.base)

    def test_what_the_base_got_since_does_not_count(self):
        branch = self.commit({"README.md": "y"})
        self.git("checkout", "-q", "-B", "later", self.base)
        later = self.commit({"crates/x/src/lib.rs": START["crates/x/src/lib.rs"] + "#[test]\nfn three() {}\n"})
        self.assertEqual(list(guard.weaker(later, branch)), [])


if __name__ == "__main__":
    unittest.main()
