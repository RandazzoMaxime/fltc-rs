"""Runs commands of third-party projects: filtered environment, time limit, memory peak."""
import os
import re
import signal
import subprocess
import threading
import time
from dataclasses import dataclass

# What the projects may see of our environment. Everything else, secrets first, stays here.
ALLOWED = ("PATH", "LANG", "LC_ALL", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN", "CC", "CXX",
           "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "no_proxy",
           "SSL_CERT_FILE", "CARGO_HTTP_CAINFO", "GIT_SSL_CAINFO", "CURL_CA_BUNDLE",
           "VK_ICD_FILENAMES", "VK_DRIVER_FILES", "FTLR_JOBS")
SECRET = re.compile(r"TOKEN|KEY|SECRET|PASSW|CREDENTIAL|^GITHUB_|^ACTIONS_", re.IGNORECASE)
MEMORY_LIMIT = int(os.environ.get("ECO_MEMORY_GB", "12")) << 30


def clean_env(source, extra):
    env = {k: v for k, v in source.items() if k in ALLOWED}
    # A proxy address may carry a password.
    env = {k: v for k, v in env.items() if not (k.lower().endswith("_proxy") and "@" in v)}
    env.update(extra)
    return {k: v for k, v in env.items() if not SECRET.search(k)}


@dataclass
class Done:
    code: int
    seconds: float
    peak: int  # bytes of all processes of the command together
    stopped: str | None  # why it was killed


def _session_rss(session):
    total, page = 0, os.sysconf("SC_PAGE_SIZE")
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/stat", "rb") as f:
                fields = f.read().rsplit(b")", 1)[1].split()
        except OSError:
            continue
        if int(fields[3]) == session:
            total += int(fields[21]) * page
    return total


def kill_sessions(sessions):
    """Kills what commands left behind, such as servers of tests or the background writer of ftlr."""
    for entry in os.listdir("/proc"):
        if entry.isdigit():
            try:
                with open(f"/proc/{entry}/stat", "rb") as f:
                    if int(f.read().rsplit(b")", 1)[1].split()[3]) in sessions:
                        os.kill(int(entry), signal.SIGKILL)
            except OSError:
                pass


def run(command, cwd, env, log, timeout, sessions, errors=None):
    """Runs a command with its output in the file `log` (`errors` takes stderr apart)."""
    start, peak, stopped = time.monotonic(), 0, None
    with open(log, "wb") as out:
        err = open(errors, "wb") if errors else subprocess.STDOUT
        try:
            child = subprocess.Popen(command, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                     stdout=out, stderr=err, start_new_session=True)
        except OSError as e:
            out.write(f"error: {e}\n".encode())
            return Done(127, 0.0, 0, None)
        finally:
            if errors:
                err.close()
        sessions.add(child.pid)
        finished = threading.Event()
        threading.Thread(target=lambda: (child.wait(), finished.set()), daemon=True).start()
        while not finished.wait(0.1):
            peak = max(peak, _session_rss(child.pid))
            if time.monotonic() - start > timeout:
                stopped = f"time limit passed ({timeout:.0f} s)"
            elif peak > MEMORY_LIMIT:
                stopped = f"memory limit passed ({MEMORY_LIMIT >> 30} GB)"
            if stopped:
                kill_sessions({child.pid})
                finished.wait(30)
                break
    return Done(child.returncode if child.returncode is not None else -9,
                time.monotonic() - start, peak, stopped)
