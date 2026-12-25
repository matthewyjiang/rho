from __future__ import annotations

import re
import unittest

from scripts import check_protocol_in_terminal

SCHEMA = {
    "methods": {"rho/a": {}},
    "notifications": {"rho/b": {}},
    "$defs": {
        "SessionEvent": {
            "anyOf": [
                {"properties": {"type": {"const": "c", "type": "string"}}},
                {"properties": {"type": {"type": "string"}}, "x-rho-other": True},
            ]
        }
    },
}
COMPLETE = "# head\n\nevent/c gap: seeing c\nrho/a tui\nrho/b cli: rho b\n"


class CheckTests(unittest.TestCase):
    def test_every_protocol_name_needs_one_well_formed_line(self) -> None:
        """Which name each broken file is refused for, and at which line."""
        names = check_protocol_in_terminal.protocol_names(SCHEMA)
        for text, refused in {
            COMPLETE: [],
            COMPLETE.replace("rho/a tui\n", ""): [(None, "rho/a")],
            COMPLETE.replace("rho/b cli: rho b\n", ""): [(None, "rho/b")],
            COMPLETE.replace("event/c gap: seeing c\n", ""): [(None, "event/c")],
            COMPLETE + "rho/gone tui\n": [("6", "rho/gone")],
            COMPLETE + "rho/a no: twice\n": [("6", "rho/a")],
            COMPLETE.replace("rho/a tui", "rho/a"): [("4", "rho/a")],
            COMPLETE.replace("rho/a tui", "rho/a later: x"): [("4", "rho/a")],
            COMPLETE.replace("gap: seeing c", "gap:"): [("3", "event/c")],
        }.items():
            with self.subTest(text=text):
                problems = check_protocol_in_terminal.check(names, text)
                found = [
                    (
                        (line := re.match(r"line (\d+)", problem)) and line[1],
                        re.search(r"(?:rho|event)/\w+", problem)[0],
                    )
                    for problem in problems
                ]
                self.assertEqual(found, refused)


if __name__ == "__main__":
    unittest.main()
