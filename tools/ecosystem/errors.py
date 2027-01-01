"""Reads logs of cargo: results of tests, first useful error, and what makes two errors alike."""
import re

ANSI = re.compile(r"\x1b\[[0-9;]*m")
RUNNING = re.compile(r"^\s+Running (?:(unittests) )?(\S+) \((.+?)\)\s*$")
TEST = re.compile(r"\btest (.+?) \.\.\. (ok|FAILED|ignored\b.*)$")
UNFINISHED = re.compile(r"^test (.+?) has been running for over")
FAILED_TARGET = re.compile(r"^\s+`(?:-p \S+ )?(--\S+(?: \S+)?)`\s*$")
# In this order: the most telling line of a log.
USEFUL = [re.compile(p) for p in (
    r"(rust-lld|ld(\.\w+)?): error: |undefined reference to", r"error\[E\d+\]", r"^(ftlr|ftl)\b.*(error|panic|not supported|cannot)", r"panicked at",
    r"internal compiler error", r"SIGSEGV|SIGILL|SIGABRT|SIGBUS|SIGFPE|stack overflow",
    r"undefined (reference|symbol)", r"^error(?!: (could not compile|test failed|\d+ targets? failed))",
    r"^thread '.*' panicked", r"^error")]


def read_log(path):
    try:
        with open(path, "rb") as f:
            return ANSI.sub("", f.read().decode("utf-8", "replace"))
    except OSError:
        return ""


def parse_tests(log):
    """The verdict of each test by name, prefixed with its target."""
    results, target = {}, "?"
    for line in log.splitlines():
        if m := RUNNING.match(line):
            stem = re.sub(r"-[0-9a-f]{16}$", "", m[3].rsplit("/", 1)[-1])
            target = f"{stem} {m[2]}"
            results[f"{target}::[exécutable]"] = "ok"
        elif m := TEST.search(line):
            name = f"{target}::{m[1]}"
            results[name] = "ignored" if m[2].startswith("ignored") else m[2]
        elif m := UNFINISHED.match(line):
            results.setdefault(f"{target}::{m[1]}", "unfinished")
        elif line.startswith("error: test failed") or "process didn't exit successfully" in line:
            results[f"{target}::[exécutable]"] = "FAILED"
    return results


def first_error(log, stopped=None):
    """The first useful error of a log in one line, and an excerpt around it."""
    lines = log.splitlines()
    at = None
    for pattern in USEFUL:
        at = next((i for i, line in enumerate(lines) if pattern.search(line)), None)
        if at is not None:
            break
    if at is None:
        message, excerpt = (lines[-1] if lines else "aucune sortie"), lines[-30:]
    else:
        message, excerpt = lines[at], lines[max(0, at - 3):at + 27]
        # Since Rust 1.65 the message of a panic is on the line after the place.
        if "panicked at" in message and message.rstrip().endswith(":") and at + 1 < len(lines):
            message = f"{message} {lines[at + 1]}"
    if stopped:
        message, excerpt = stopped, lines[-30:]
    return message.strip()[:400], "\n".join(line[:300] for line in excerpt)


def signature(message):
    """What is left of an error without names, places and numbers."""
    s = re.sub(r"thread '[^']*'( \(\d+\))?", "thread", message)
    s = re.sub(r"panicked at \S+:\d+:\d+:", "panicked at PLACE:", s)
    s = re.sub(r"`[^`]*`|\"[^\"]*\"", "_", s)
    s = re.sub(r"(?<![\w.])/[^\s:'\")]+", "PATH", s)
    s = re.sub(r"\b[\w./-]+\.rs(:\d+)*", "FILE", s)
    s = re.sub(r"\b_R\w+|\b[0-9a-f]{8,}\b|0x[0-9a-fA-F]+", "H", s)
    return re.sub(r"\d+", "N", s).strip()[:160]
