#!/usr/bin/env python3
"""Fail on timing-dependent patterns in Rust test code.

Tests must not synchronize on wall-clock time. This check scans test code
(`*_tests.rs`, `tests.rs`, `tests/**`, `test_support*`, the rho-tui-pty
harness crate, and `#[cfg(test)]` modules of other source files) and reports:

- timing/sleep: a real sleep or timer.
- timing/elapsed-assert: an assertion that reads elapsed or current time.
- timing/short-deadline: a literal deadline under 1 s, or a negative wait.
- timing/marker: a `timing-ok` marker without a reason.

Exempt a line with `// timing-ok: <one-line reason>` on it or just above it.

Usage, from the repo root: python3 scripts/check_test_timing.py [FILE_OR_DIR ...]
With no paths it checks every tracked `*.rs` file; a path that does not exist fails.
"""

from __future__ import annotations

import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

FIXES = {
    "timing/sleep": "wait on an event, channel or condition behind a tripwire "
    "deadline, or use a paused/fake clock",
    "timing/elapsed-assert": "assert the behavior; bound the wait with a tripwire "
    "`timeout` instead",
    "timing/short-deadline": "use the tripwire deadline constant; replace a negative "
    "wait with a positive wait on what should appear",
    "timing/marker": "give the marker a reason: `// timing-ok: <one-line reason>`",
}

SLEEP = re.compile(
    r"\b(?:thread::sleep|sleep_until|sleep|Timer::after|async_io::Timer)\s*\("
    r"|\basync_io::Timer\b"
)
SLEEP_DEF = re.compile(r"\bfn\s+(?:sleep|sleep_until)\s*\(")
ASSERT = re.compile(r"\b(?:debug_)?(?:prop_)?assert(?:_eq|_ne)?!\s*[\(\[\{]")
NOW_OR_ELAPSED = re.compile(
    r"\.elapsed\(\)"
    r"|\b(?:Instant|SystemTime)::now\(\)\s*[<>]"
    r"|[<>]=?\s*(?:\w+::)*(?:Instant|SystemTime)::now\(\)"
)
ELAPSED = re.compile(r"\.(?:elapsed|duration_since|saturating_duration_since)\(")
LET_BINDING = re.compile(r"\blet\s+(?:mut\s+)?([a-z_][a-z0-9_]*)\b[^=;]*=([^;]*)")
DEADLINE_CALL = re.compile(r"\b(?:timeout|recv_timeout|WaitTimeout)\s*\(")
SHORT_LITERAL = re.compile(
    r"Duration::from_(?:millis\((\d[\d_]*)\)|micros\(\d|nanos\(\d"
    r"|secs_f(?:32|64)\((0?\.\d+|0)\)|secs\((0)\))"
)
RAW_STRING = re.compile(r'b?r(#*)"')
CHAR_LITERAL = re.compile(r"'(?:\\[^']{1,10}|[^'\\\n])'")
NEGATIVE_WAIT = re.compile(r"(?<!fn )\b(?:WaitQuiet|wait_for_quiet)\s*[({]")
MARKER = re.compile(r"//\s*timing-ok\b:?(.*)$")
CFG_TEST = re.compile(r"#\[cfg\((?:all\([^\]]*)?\btest\b[^\]]*\]")
MOD_OPEN = re.compile(r"\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{")


@dataclass(frozen=True)
class Finding:
    rule: str
    path: str
    line: int
    what: str

    def render(self) -> str:
        return f"{self.rule}: {self.path}:{self.line}: {self.what}\n  fix: {FIXES[self.rule]}"


def is_test_path(path: str) -> bool:
    parts = path.split("/")
    name = parts[-1]
    return (
        name.endswith("_tests.rs")
        or name == "tests.rs"
        or name.startswith("test_support")
        or "tests" in parts[:-1]
        or "ui_tests" in parts[:-1]
        or path.startswith("crates/rho-tui-pty/")
    )


def strip_code(text: str) -> str:
    """Blank comments, strings and char literals, keeping line structure."""
    out: list[str] = []
    i, n = 0, len(text)

    def blank(segment: str) -> str:
        return re.sub(r"[^\n]", " ", segment)

    while i < n:
        c = text[i]
        if text.startswith("//", i):
            end = text.find("\n", i)
            end = n if end < 0 else end
            out.append(blank(text[i:end]))
            i = end
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            out.append(blank(text[i:j]))
            i = j
        elif (m := RAW_STRING.match(text, i)) and (
            i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
        ):
            close = '"' + m.group(1)
            end = text.find(close, m.end())
            end = n if end < 0 else end + len(close)
            out.append(blank(text[i:end]))
            i = end
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            out.append(blank(text[i : j + 1]))
            i = j + 1
        elif c == "'" and (m := CHAR_LITERAL.match(text, i)):
            out.append(blank(m.group(0)))
            i = m.end()
        else:
            out.append(c)
            i += 1
    return "".join(out)


def cfg_test_lines(code: str) -> set[int]:
    """1-based lines inside `#[cfg(test)] mod … { … }` blocks."""
    lines: set[int] = set()
    for attr in CFG_TEST.finditer(code):
        if "not(" in attr.group(0):
            continue
        opened = MOD_OPEN.match(code, attr.end())
        if not opened:
            continue
        depth, j = 1, opened.end()
        while j < len(code) and depth:
            depth += {"{": 1, "}": -1}.get(code[j], 0)
            j += 1
        first = code.count("\n", 0, attr.start()) + 1
        last = code.count("\n", 0, j) + 1
        lines.update(range(first, last + 1))
    return lines


def macro_span(code_lines: list[str], start: int, col: int) -> tuple[str, int]:
    """Text of the macro call starting at code_lines[start][col:], and its last index."""
    depth, text = 0, []
    for index in range(start, len(code_lines)):
        segment = code_lines[index][col:] if index == start else code_lines[index]
        for k, ch in enumerate(segment):
            if ch in "([{":
                depth += 1
            elif ch in ")]}":
                depth -= 1
                if depth == 0:
                    text.append(segment[: k + 1])
                    return "".join(text), index
        text.append(segment + "\n")
    return "".join(text), len(code_lines) - 1


def short_deadline(line: str) -> str | None:
    if NEGATIVE_WAIT.search(line):
        return "negative wait (waits for nothing to happen)"
    call = DEADLINE_CALL.search(line)
    if not call:
        return None
    for literal in SHORT_LITERAL.finditer(line, call.end()):
        millis = literal.group(1)
        if millis is not None and int(millis.replace("_", "")) >= 1000:
            continue
        return f"deadline `{literal.group(0)}` is under 1 s"
    return None


def check_text(path: str, text: str) -> list[Finding]:
    raw_lines = text.split("\n")
    code = strip_code(text)
    code_lines = code.split("\n")
    in_scope = (
        set(range(1, len(raw_lines) + 1)) if is_test_path(path) else cfg_test_lines(code)
    )
    if not in_scope:
        return []

    def marker(index: int) -> re.Match[str] | None:
        return MARKER.search(raw_lines[index]) if 0 <= index < len(raw_lines) else None

    def exempt(index: int) -> bool:
        return any(m and m.group(1).strip() for m in (marker(index), marker(index - 1)))

    timed_names: set[str] = set()
    findings: list[Finding] = []
    for index, line in enumerate(code_lines):
        number = index + 1
        if number not in in_scope:
            continue
        m = marker(index)
        if m and not m.group(1).strip():
            findings.append(Finding("timing/marker", path, number, "`timing-ok` marker has no reason"))

        hits: list[tuple[str, str]] = []
        if SLEEP.search(line) and not SLEEP_DEF.search(line):
            hits.append(("timing/sleep", "real sleep or timer"))
        if binding := LET_BINDING.search(line):
            name, value = binding.groups()
            if ELAPSED.search(value) or any(
                re.search(rf"\b{t}\b", value) for t in timed_names
            ):
                timed_names.add(name)
        if call := ASSERT.search(line):
            span, _ = macro_span(code_lines, index, call.start())
            if NOW_OR_ELAPSED.search(span) or any(
                re.search(rf"\b{t}\b", span) for t in timed_names
            ):
                hits.append(("timing/elapsed-assert", "assertion reads elapsed or current time"))
        if what := short_deadline(line):
            hits.append(("timing/short-deadline", what))
        if hits and not exempt(index):
            findings.extend(Finding(rule, path, number, what) for rule, what in hits)
    return findings


def tracked_rust_files() -> list[str]:
    output = subprocess.run(
        ["git", "ls-files", "*.rs"], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout
    return output.split()


def named_rust_files(arguments: list[str]) -> list[str]:
    """Repo-relative `.rs` files under each named file or directory; a missing path is an error."""
    files: list[str] = []
    for argument in arguments:
        target = Path(argument).resolve()
        if not target.exists():
            raise SystemExit(f"check_test_timing: no such file or directory: {argument}")
        found = [target] if target.is_file() else sorted(target.rglob("*.rs"))
        files.extend(file.relative_to(ROOT).as_posix() for file in found)
    return files


def main(argv: list[str]) -> int:
    paths = named_rust_files(argv) if argv else tracked_rust_files()
    findings: list[Finding] = []
    for path in paths:
        findings.extend(check_text(path, (ROOT / path).read_text(encoding="utf-8")))
    for finding in findings:
        print(finding.render())
    if findings:
        counts: dict[str, int] = {}
        for finding in findings:
            counts[finding.rule] = counts.get(finding.rule, 0) + 1
        summary = ", ".join(f"{rule} {count}" for rule, count in sorted(counts.items()))
        print(f"\n{len(findings)} timing finding(s): {summary}", file=sys.stderr)
        print("Exempt a legitimate use with `// timing-ok: <reason>`.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
