"""Where `tools/changes.py` runs what it builds: on this machine, or under Wine for a target of Windows."""

import os, shutil, subprocess
from pathlib import Path

WINDOWS = ["x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu"]


class Target:
    """The host if `triple` is None. Keeps one wineserver alive for the series, which makes a run quick."""

    def __init__(self, triple, dir, env):
        self.triple = triple
        self.env = env
        self.server = False
        if not triple:
            return
        # A server of a prefix that was given may serve others: it is not killed at the end.
        own = not env.get("WINEPREFIX")
        prefix = Path(env.get("WINEPREFIX") or dir / f"wine-{triple.rsplit('-', 1)[1]}")
        prefix.mkdir(parents=True, exist_ok=True)
        # No window of a debugger when a program crashes: it would wait forever.
        env.update(WINEPREFIX=str(prefix), WINEDEBUG="-all", WINEDLLOVERRIDES="winedbg.exe=d;mscoree,mshtml=")
        env.setdefault("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
        # The C compiler of the host is not one for Windows.
        env.pop("CC", None)
        env.pop("CXX", None)
        self.check()
        Path(env["XDG_RUNTIME_DIR"]).mkdir(mode=0o700, parents=True, exist_ok=True)
        # Ends by itself a minute after the last program, should the script be killed.
        # Fails if one already runs for this prefix, which does as well. It goes on in the background and
        # would keep a pipe open.
        subprocess.run(["wineserver", "-p60"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.server = own
        if not self.alive(600):
            raise SystemExit(f"Wine does not run with WINEPREFIX={prefix}")

    def alive(self, wait=60):
        """Whether Wine still starts a program; a server can get stuck, and then all programs hang."""
        try:
            return subprocess.run(["wine", "cmd", "/c", "exit 0"], env=self.env, capture_output=True, timeout=wait).returncode == 0
        except subprocess.TimeoutExpired:
            return False

    def check(self):
        """Says what is missing, all of it at once."""
        missing = [f"`{p}` is not on PATH (install Wine)" for p in ("wine", "wineserver") if not shutil.which(p, path=self.env.get("PATH"))]
        std = subprocess.run(["rustc", "--print", "target-libdir", "--target", self.triple], env=self.env, capture_output=True, text=True)
        if std.returncode != 0 or not Path(std.stdout.strip()).is_dir():
            missing.append(f"the standard library of {self.triple} is missing (rustup target add {self.triple})")
        var = self.triple.upper().replace("-", "_")
        if self.triple.endswith("msvc"):
            if not shutil.which("lld-link", path=self.env.get("PATH")):
                missing.append("`lld-link` is not on PATH (install lld)")
            if not (self.env.get(f"CARGO_TARGET_{var}_RUSTFLAGS") or self.env.get("LIB")):
                missing.append(f"the variables of `cargo xwin env` are not set: eval \"$(cargo xwin env --target {self.triple})\"")
        elif not shutil.which("x86_64-w64-mingw32-gcc", path=self.env.get("PATH")):
            missing.append("`x86_64-w64-mingw32-gcc` is not on PATH (install mingw-w64)")
        if missing:
            raise SystemExit(f"cannot build and run for {self.triple}:\n" + "".join(f"  - {m}\n" for m in missing))

    def cargo_args(self):
        return ["--target", self.triple] if self.triple else []

    def profile(self, built, kept=True):
        """Where cargo-ftlr (`kept`) or cargo puts the debug build under `built`."""
        top = built / "ftlr" if kept else built
        return (top / self.triple if self.triple else top) / "debug"

    def program(self, built, kept=True):
        return self.profile(built, kept) / ("app.exe" if self.triple else "app")

    def command(self, program):
        return ["wine", str(program)] if self.triple else [str(program)]

    def close(self):
        if self.server:
            subprocess.run(["wineserver", "-k"], env=self.env, capture_output=True)
