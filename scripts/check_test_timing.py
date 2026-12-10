#!/usr/bin/env python3
"""Fail on timing-dependent patterns in Rust test code.

Tests must not synchronize on wall-clock time. This check scans test code and
reports:

- timing/sleep: a real sleep or timer.
- timing/elapsed-assert: an assertion whose condition reads elapsed or current time.
- timing/short-deadline: a literal deadline under 1 s, or a negative wait.
- timing/marker: a `timing-ok` marker without a reason.

Test code is `*_tests.rs`, `tests.rs`, `tests/**`, `ui_tests/**`,
`test_support*`, the rho-tui-pty harness crate, files starting with
`#![cfg(test)]`, items gated on `test` (or a `test-support` feature), and the
files of `mod x;` declarations that are gated or sit in test code (within the
same crate, and not also reached from product code). A `#[test]`-like
attribute outside that scope fails the check, so scope gaps can't hide tests.

In a `#[tokio::test(start_paused = true)]` function, tokio sleeps are exempt
(they run on tokio's paused clock), and so are elapsed asserts when the file
doesn't use `std::time::Instant`. `thread::sleep` and `Timer::after` are still
flagged there.

Known gaps (not flagged): `duration_since` or subtraction on real instants
outside an assertion's `let` chain; `park_timeout`/`wait_timeout`/
`timeout_at`/`interval`; deadlines held in non-`const` variables; `.sleep(`
method calls (fake clocks) and `async_io::Timer` other than `Timer::after`;
gated statements and blocks inside product fns; gated traits, consts and
statics; const generics `{ N }` in gated fn signatures;
`cfg_attr(test, path = ..)`; the
children of a file that both product and test code declare (treated as test
files); and C-string literals (`cr""`). A `mod x;` nested inside an inline
module in test code is not resolved: it fails the check as a missing file.

Exempt a line with `// timing-ok: <one-line reason>` on it, or on a
comment-only line just above it.

Usage, from the repo root: python3 scripts/check_test_timing.py [FILE_OR_DIR ...]
With no paths it checks every tracked `*.rs` file; a path that does not exist fails.
"""

from __future__ import annotations

import os
from bisect import bisect_right
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath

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

SLEEP = re.compile(r"(?<![.\w])(?:thread::sleep|sleep_until|sleep|Timer::after)\s*\(")
SLEEP_DEF = re.compile(r"\bfn\s+(?:sleep|sleep_until)\s*\(")
ASSERT = re.compile(r"\b(?:debug_)?(?:prop_)?assert(_eq|_ne)?!\s*[\(\[\{]")
NOW_OR_ELAPSED = re.compile(
    r"\.elapsed\(\)"
    r"|\b(?:Instant|SystemTime)::now\(\)\s*[<>]"
    r"|[<>]=?\s*(?:\w+::)*\b(?:Instant|SystemTime)::now\(\)"
)
ELAPSED = re.compile(r"\.(?:elapsed|duration_since|saturating_duration_since)\(")
LET_BINDING = re.compile(r"\blet\s+(?:mut\s+)?([a-z_]\w*)\s*(?::[^=;]*)?=(?!=)([^;]*)")
# Calls whose first argument is a deadline `Duration`.
DEADLINE_CALL = re.compile(r"(?<!\w)(?<!fn )(?:timeout|recv_timeout|WaitTimeout::new)\s*\(")
# `WaitTimeout::millis(<u64>, ..)` takes plain milliseconds.
WAIT_MILLIS = re.compile(r"\bWaitTimeout::millis\s*\(")
INT_SUFFIX = r"(?:_?(?:u|i)(?:8|16|32|64|128|size))?"
INT_LITERAL = re.compile(rf"(\d[\d_]*){INT_SUFFIX}")
# A bare `Duration::from_<unit>(<literal>)`, compared whole against the deadline argument.
DURATION_LITERAL = re.compile(
    r"(?:(?:std|core)::time::)?Duration::from_(millis|micros|nanos|secs|secs_f32|secs_f64)"
    rf"\(\s*(\d[\d_]*(?:\.[\d_]*)?){INT_SUFFIX}(?:_?f(?:32|64))?\s*\)"
)
UNIT_SECONDS = {"secs": 1, "secs_f32": 1, "secs_f64": 1, "millis": 1e-3, "micros": 1e-6, "nanos": 1e-9}
# Comments, strings, raw strings and char literals, leftmost first. Block comments don't nest.
LITERAL = re.compile(
    r"//[^\n]*|/\*.*?\*/"
    r'|(?<![\w])b?r(#*)".*?"\1'
    r'|"(?:\\.|[^"\\])*"'
    r"|'(?:\\[^']{1,10}|[^'\\\n])'",
    re.S,
)
NEGATIVE_WAIT = re.compile(r"(?<!fn )\b(?:WaitQuiet|wait_for_quiet)\s*[({]")
MARKER = re.compile(r"//\s*timing-ok:(.*)$")
BARE_MARKER = re.compile(r"//\s*timing-ok\s*$")
COMMENT_ONLY = re.compile(r"^\s*//")
# The head of an item an attribute applies to, up to where its body or `;` is searched.
ITEM_HEAD = re.compile(
    r"(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|unsafe|const|extern(?:\s+\"\s*\")?)\s+)*"
    r"(?:mod\s+(\w+)|fn\b|impl\b|macro_rules!\s*\w+)"
)
CFG_ATTR = re.compile(r"#\[\s*cfg\s*\((.*)\)\s*\]$", re.S)
INNER_CFG = re.compile(r"\A\s*(?:#!\[[^\]]*\]\s*)*?#!\[\s*cfg\s*\((.*?)\)\s*\]", re.S)
CFG_TOKEN = re.compile(r'\s*(?:(\w+)|("[^"]*")|([(),=]))')
TEST_FEATURES = {"test-support", "test_support"}
DURATION_CONST = re.compile(
    r"\bconst\s+([A-Z_][A-Z0-9_]*)\s*:\s*(?:\w+::)*Duration\s*=\s*([^;]*);"
)
FN_START = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s")
PAUSED_TEST = re.compile(r"#\[\s*tokio::test\s*\([^\]]*\bstart_paused\s*=\s*true[^\]]*\]")
FN_KEYWORD = re.compile(r"\bfn\b")
REAL_SLEEP = re.compile(r"\b(?:thread::sleep|Timer::after)\s*\(")
STD_INSTANT = re.compile(r"\bstd::time::(?:Instant\b|\{[^}]*\bInstant\b)")
TEST_ATTR = re.compile(r"#\[\s*(?:tokio::test|test|rstest|test_case)\b")
PATH_ATTR = re.compile(r'#\[\s*path\s*=\s*"([^"]+)"\s*\]')
MOD_DECL = re.compile(r"(?:pub(?:\([^)]*\))?\s+)?\bmod\s+(\w+)\s*;")


@dataclass(frozen=True)
class Finding:
    rule: str
    path: str
    line: int
    what: str

    def render(self) -> str:
        return f"{self.rule}: {self.path}:{self.line}: {self.what}\n  fix: {FIXES[self.rule]}"


@dataclass(frozen=True)
class ModDecl:
    """A `mod name;` declaration: its line, `#[path]`, and whether test gates it."""

    name: str
    line: int
    path_attr: str | None
    gated: bool


@dataclass
class Source:
    """One file, lexed once: raw and masked text, gated line ranges and `mod x;` declarations."""

    path: str
    text: str
    code: str
    gated_lines: set[int]
    decls: list[ModDecl]
    paused_lines: set[int] = field(default_factory=set)
    comment_cols: dict[int, int] = field(default_factory=dict)
    whole: bool = False
    product_reached: bool = False
    scope: set[int] = field(default_factory=set)

    @property
    def line_count(self) -> int:
        return self.code.count("\n") + 1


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


def mask(text: str) -> tuple[str, dict[int, int]]:
    """Blank comments, strings and char literals, keeping line structure.

    Also returns, per 1-based line, the column where its first `//` comment starts.
    """
    out: list[str] = []
    comment_cols: dict[int, int] = {}
    last, line = 0, 1
    for m in LITERAL.finditer(text):
        before, literal = text[last : m.start()], m.group(0)
        out.append(before)
        line += before.count("\n")
        if literal.startswith("//"):
            line_start = text.rfind("\n", 0, m.start()) + 1
            comment_cols.setdefault(line, m.start() - line_start)
        out.append("\n".join(" " * len(part) for part in literal.split("\n")))
        line += literal.count("\n")
        last = m.end()
    out.append(text[last:])
    return "".join(out), comment_cols


def strip_code(text: str) -> str:
    return mask(text)[0]


def cfg_requires_test(predicate: str) -> bool:
    """Whether a `cfg(...)` predicate only holds in test builds (test or a test-support feature)."""
    tokens = [next(t for t in m.groups() if t) for m in CFG_TOKEN.finditer(predicate)]

    def parse(pos: int) -> tuple[bool, int]:
        name = tokens[pos]
        pos += 1
        if pos < len(tokens) and tokens[pos] == "(":
            values, pos = [], pos + 1
            while tokens[pos] != ")":
                value, pos = parse(pos)
                values.append(value)
                if tokens[pos] == ",":
                    pos += 1
            pos += 1
            if name == "all":
                return any(values), pos
            if name == "any":
                return bool(values) and all(values), pos
            return False, pos
        if pos < len(tokens) and tokens[pos] == "=":
            return name == "feature" and tokens[pos + 1].strip('"') in TEST_FEATURES, pos + 2
        return name == "test", pos

    try:
        value, pos = parse(0)
    except (IndexError, StopIteration):
        return False
    return value and pos == len(tokens)


def matching_close(code: str, start: int) -> int:
    """Offset just past the bracket closing the one at `start`."""
    opening = code[start]
    closing = {"[": "]", "{": "}", "(": ")"}[opening]
    depth, j = 0, start
    while j < len(code):
        if code[j] == opening:
            depth += 1
        elif code[j] == closing:
            depth -= 1
            if depth == 0:
                return j + 1
        j += 1
    return j


def item_body(code: str, start: int) -> int | None:
    """Offset of the `{` opening the item body after `start`, or None at a depth-0 `;`."""
    depth, j = 0, start
    while j < len(code):
        ch = code[j]
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        elif depth == 0 and ch == "{":
            return j
        elif depth == 0 and ch in ";}":
            return None
        j += 1
    return None


def line_finder(code: str):
    """A function from an offset in `code` to its 1-based line."""
    starts = [m.end() for m in re.finditer("\n", code)]
    return lambda offset: bisect_right(starts, offset) + 1


def parse_source(path: str, text: str) -> Source:
    """Lex `path` once and collect its gated line ranges and `mod x;` declarations."""
    code, comment_cols = mask(text)
    line_of = line_finder(code)
    gated_lines: set[int] = set()
    decls: list[ModDecl] = []
    i = 0
    while (i := code.find("#[", i)) >= 0:
        attrs, j = [], i
        while code.startswith("#[", j):
            end = matching_close(code, j + 1)
            attrs.append(text[j:end])
            j = end
            while j < len(code) and code[j].isspace():
                j += 1
        gated = any(
            (cfg := CFG_ATTR.match(attr)) and cfg_requires_test(cfg.group(1)) for attr in attrs
        )
        if head := ITEM_HEAD.match(code, j):
            body = item_body(code, head.end())
            if gated and body is not None:
                gated_lines.update(range(line_of(i), line_of(matching_close(code, body))))
                gated_lines.add(line_of(matching_close(code, body) - 1))
            if head.group(1) and body is None:
                explicit = next((m.group(1) for a in attrs if (m := PATH_ATTR.search(a))), None)
                decls.append(ModDecl(head.group(1), line_of(j), explicit, gated))
        i = j if j > i else i + 2
    seen = {d.line for d in decls}
    for m in MOD_DECL.finditer(code):
        if line_of(m.start()) not in seen:
            decls.append(ModDecl(m.group(1), line_of(m.start()), None, False))
    paused_lines: set[int] = set()
    for attr in PAUSED_TEST.finditer(code):
        if (fn := FN_KEYWORD.search(code, attr.end())) and (body := item_body(code, fn.end())) is not None:
            paused_lines.update(range(line_of(attr.start()), line_of(matching_close(code, body) - 1) + 1))
    source = Source(path, text, code, gated_lines, decls, paused_lines, comment_cols)
    if (inner := INNER_CFG.match(code)) and cfg_requires_test(text[inner.start(1) : inner.end(1)]):
        source.whole = True
    return source


def crate_dir(path: str) -> str:
    parts = path.split("/")
    return "/".join(parts[:2]) if parts[0] == "crates" and len(parts) > 2 else ""


OTHER_CRATE = "<other crate>"


def resolve_decl(path: str, decl: ModDecl, root: Path = ROOT) -> str | None:
    """Repo-relative file of a `mod x;` in `path`: OTHER_CRATE if it leaves the crate, None if missing."""
    here = PurePosixPath(path)
    if decl.path_attr:
        candidates = [here.parent / decl.path_attr]
    else:
        # Crate roots and `mod.rs` files resolve `mod x;` in their own directory.
        owns_dir = here.name in ("mod.rs", "lib.rs", "main.rs") or here.parent.name in (
            "tests",
            "examples",
            "benches",
            "bin",
        )
        base = here.parent if owns_dir else here.parent / here.stem
        candidates = [base / f"{decl.name}.rs", base / decl.name / "mod.rs"]
    for candidate in candidates:
        resolved = os.path.normpath(candidate)
        if (root / resolved).is_file():
            return resolved if crate_dir(resolved) == crate_dir(path) else OTHER_CRATE
    return None


def own_scope(source: Source) -> set[int]:
    """1-based lines of `source` that are test code by its own path and contents."""
    if source.whole or is_test_path(source.path):
        return set(range(1, source.line_count + 1))
    return set(source.gated_lines)


def call_arguments(code_lines: list[str], index: int, open_col: int) -> list[str]:
    """Top-level arguments of the call or macro whose bracket is at code_lines[index][open_col]."""
    args, depth, current = [], 0, []
    for row in range(index, len(code_lines)):
        segment = code_lines[row][open_col:] if row == index else "\n" + code_lines[row]
        for ch in segment:
            if ch in "([{":
                depth += 1
                if depth == 1:
                    continue
            elif ch in ")]}":
                depth -= 1
                if depth == 0:
                    args.append("".join(current))
                    return [a.strip() for a in args]
            elif ch == "," and depth == 1:
                args.append("".join(current))
                current = []
                continue
            if depth >= 1:
                current.append(ch)
    args.append("".join(current))
    return [a.strip() for a in args]


def short_deadline(code_lines: list[str], index: int, consts: dict[str, str]) -> str | None:
    line = code_lines[index]
    if NEGATIVE_WAIT.search(line):
        return "negative wait (waits for nothing to happen)"
    for call in WAIT_MILLIS.finditer(line):
        first = call_arguments(code_lines, index, call.end() - 1)[0]
        if (literal := INT_LITERAL.fullmatch(first)) and int(literal.group(1).replace("_", "")) < 1000:
            return f"deadline `WaitTimeout::millis({first})` is under 1 s"
    for call in DEADLINE_CALL.finditer(line):
        argument = call_arguments(code_lines, index, call.end() - 1)[0]
        argument = consts.get(argument, argument)
        literal = DURATION_LITERAL.fullmatch(argument)
        if not literal:
            continue
        unit, value = literal.groups()
        if float(value.replace("_", "")) * UNIT_SECONDS[unit] >= 1:
            continue
        return f"deadline `{' '.join(argument.split())}` is under 1 s"
    return None


def check_source(source: Source, in_scope: set[int]) -> list[Finding]:
    path = source.path
    raw_lines = source.text.split("\n")
    code_lines = source.code.split("\n")

    def marker(index: int) -> re.Match[str] | None:
        if not 0 <= index < len(raw_lines):
            return None
        m = MARKER.search(raw_lines[index])
        col = source.comment_cols.get(index + 1)
        return m if m and col is not None and m.start() >= col else None

    def exempt(index: int) -> bool:
        own = marker(index)
        above = marker(index - 1) if index > 0 and COMMENT_ONLY.match(raw_lines[index - 1]) else None
        return any(m and m.group(1).strip() for m in (own, above))

    consts = dict(DURATION_CONST.findall(source.code))
    timed_names: set[str] = set()
    paused_elapsed_ok = not STD_INSTANT.search(source.code)
    findings: list[Finding] = []
    for index, line in enumerate(code_lines):
        number = index + 1
        if number not in in_scope:
            continue
        m = marker(index)
        bare = BARE_MARKER.search(raw_lines[index])
        bare_in_comment = bare and source.comment_cols.get(number, len(raw_lines[index])) <= bare.start()
        if (m and not m.group(1).strip()) or bare_in_comment:
            findings.append(Finding("timing/marker", path, number, "`timing-ok` marker has no reason"))

        if FN_START.match(line):
            timed_names.clear()
        paused = number in source.paused_lines
        hits: list[tuple[str, str]] = []
        if (REAL_SLEEP.search(line) or not paused) and SLEEP.search(line) and not SLEEP_DEF.search(line):
            hits.append(("timing/sleep", "real sleep or timer"))
        if binding := LET_BINDING.search(line):
            name, value = binding.groups()
            if ELAPSED.search(value) or any(re.search(rf"\b{t}\b", value) for t in timed_names):
                timed_names.add(name)
        if not (paused and paused_elapsed_ok) and (call := ASSERT.search(line)):
            arguments = call_arguments(code_lines, index, call.end() - 1)
            condition = " , ".join(arguments[: 2 if call.group(1) else 1])
            if NOW_OR_ELAPSED.search(condition) or ELAPSED.search(condition) or any(
                re.search(rf"\b{t}\b", condition) for t in timed_names
            ):
                hits.append(("timing/elapsed-assert", "assertion reads elapsed or current time"))
        if what := short_deadline(code_lines, index, consts):
            hits.append(("timing/short-deadline", what))
        if hits and not exempt(index):
            findings.extend(Finding(rule, path, number, what) for rule, what in hits)
    return findings


def check_text(path: str, text: str) -> list[Finding]:
    """Findings for one file on its own, without following its `mod x;` declarations."""
    source = parse_source(path, text)
    return check_source(source, own_scope(source))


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


def load_sources(paths: list[str], root: Path = ROOT) -> dict[str, Source]:
    """Lex every file once, then settle which files are test code through `mod x;` declarations."""
    sources: dict[str, Source] = {}

    def load(path: str) -> Source:
        if path not in sources:
            sources[path] = parse_source(path, (root / path).read_text(encoding="utf-8"))
        return sources[path]

    for path in paths:
        load(path)
    # Test closure: files of gated declarations, or of any declaration in test code.
    reached: set[str] = set()
    queue = list(sources.values())
    while queue:
        source = queue.pop()
        scope = own_scope(source) if source.path not in reached else None
        for decl in source.decls:
            if not (decl.gated or scope is None or decl.line in scope):
                continue
            target = resolve_decl(source.path, decl, root)
            if target is None:
                raise SystemExit(
                    f"check_test_timing: {source.path}:{decl.line}: "
                    f"cannot find the file of test module `{decl.name}` "
                    "(a `mod x;` nested in an inline module is not supported)"
                )
            if target == OTHER_CRATE:
                continue
            if target not in reached:
                reached.add(target)
                queue.append(load(target))
    # A reached file that product code also declares is not a whole test file.
    for source in list(sources.values()):
        if source.path in reached:
            continue
        scope = own_scope(source)
        for decl in source.decls:
            if not decl.gated and decl.line not in scope:
                target = resolve_decl(source.path, decl, root)
                if target not in (None, OTHER_CRATE):
                    load(target).product_reached = True
    for source in sources.values():
        if source.path in reached and not source.product_reached:
            source.whole = True
        source.scope = own_scope(source)
    return sources


def unscanned_tests(sources: dict[str, Source]) -> list[str]:
    """Locations of `#[test]`-like attributes outside the scanned scope."""
    unscanned: list[str] = []
    for path, source in sorted(sources.items()):
        if attrs := list(TEST_ATTR.finditer(source.code)):
            line_of = line_finder(source.code)
            unscanned.extend(
                f"{path}:{line}" for m in attrs if (line := line_of(m.start())) not in source.scope
            )
    return unscanned


def main(argv: list[str]) -> int:
    sources = load_sources(named_rust_files(argv) if argv else tracked_rust_files())
    findings: list[Finding] = []
    unscanned = unscanned_tests(sources)
    test_files = test_lines = 0
    for path, source in sorted(sources.items()):
        if source.scope:
            test_files += 1
            test_lines += len(source.scope)
            findings.extend(check_source(source, source.scope))
    print(f"check_test_timing: scanned {test_lines} test lines in {test_files} files", file=sys.stderr)
    if not test_files or not test_lines:
        print("check_test_timing: scanned no test code; check the paths", file=sys.stderr)
        return 1
    if unscanned:
        print("check_test_timing: tests outside the scanned scope:", file=sys.stderr)
        for location in unscanned:
            print(f"  {location}", file=sys.stderr)
        return 1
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
