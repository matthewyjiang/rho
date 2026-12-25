#!/usr/bin/env python3
"""Check that the terminal has a decision for all the daemon offers.

Every request method, notification and session event in rho-protocol's schema
has one line in `scripts/protocol_in_terminal.txt`, whose head says how to
write it. The check cannot tell whether a line is true: whoever changes what
the terminal does changes its line too.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = Path("crates/rho-protocol/schema/protocol.json")
DECISIONS = Path("scripts/protocol_in_terminal.txt")
DECISION = re.compile(r"tui|(cli|no|gap): \S.*")
CHOICES = "tui | cli: <command> | no: <reason> | gap: <what a person misses>"


def protocol_names(schema: dict) -> set[str]:
    """The wire names, a session event's as `event/<type>`."""
    events = set()
    for variant in schema["$defs"]["SessionEvent"]["anyOf"]:
        # The catch-all for events a client doesn't know has no name.
        if not variant.get("x-rho-other"):
            events.add(f"event/{variant['properties']['type']['const']}")
    return {*schema["methods"], *schema["notifications"], *events}


def check(names: set[str], decisions: str) -> list[str]:
    """What is wrong with the `decisions` file's text; empty when nothing is."""
    problems = []
    decided = set()
    for number, line in enumerate(decisions.splitlines(), start=1):
        if not line or line.startswith("#"):
            continue
        name, _, decision = line.partition(" ")
        if name in decided:
            problems.append(f"line {number}: {name} has a line already")
        elif name not in names:
            problems.append(f"line {number}: the protocol has no {name}; remove the line")
        elif not DECISION.fullmatch(decision):
            problems.append(f"line {number}: write `{name} <decision>`, one of: {CHOICES}")
        decided.add(name)
    for name in sorted(names - decided):
        problems.append(f"add the line `{name} <decision>`, in name order, one of: {CHOICES}")
    return problems


def main() -> int:
    names = protocol_names(json.loads((ROOT / SCHEMA).read_text(encoding="utf-8")))
    problems = check(names, (ROOT / DECISIONS).read_text(encoding="utf-8"))
    for problem in problems:
        print(f"error: {DECISIONS.as_posix()}: {problem}", file=sys.stderr)
    if problems:
        return 1
    print(f"the terminal has a decision for all {len(names)} protocol names")
    return 0


if __name__ == "__main__":
    sys.exit(main())
