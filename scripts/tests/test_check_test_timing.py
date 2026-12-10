from __future__ import annotations

import unittest

from scripts.check_test_timing import check_text

TEST_FILE = "crates/x/src/thing_tests.rs"


def rules(path: str, source: str) -> list[tuple[str, int]]:
    return [(f.rule, f.line) for f in check_text(path, source)]


class RuleTests(unittest.TestCase):
    def test_each_rule_flags_and_its_marker_exempts(self) -> None:
        cases = [
            ("timing/sleep", "tokio::time::sleep(Duration::from_millis(50)).await;"),
            ("timing/elapsed-assert", "assert!(started.elapsed() < Duration::from_secs(2));"),
            ("timing/short-deadline", "timeout(Duration::from_millis(200), rx).await;"),
            ("timing/short-deadline", "Step::WaitQuiet { quiet_for: SETTLE, timeout: T },"),
        ]
        for rule, line in cases:
            with self.subTest(line=line):
                self.assertEqual(rules(TEST_FILE, f"fn t() {{\n    {line}\n}}\n"), [(rule, 2)])
                exempt = f"fn t() {{\n    // timing-ok: poll interval of a tripwire helper\n    {line}\n}}\n"
                self.assertEqual(rules(TEST_FILE, exempt), [])

    def test_a_marker_without_a_reason_is_an_error_and_exempts_nothing(self) -> None:
        source = "fn t() {\n    thread::sleep(D); // timing-ok:\n}\n"
        self.assertEqual(rules(TEST_FILE, source), [("timing/marker", 2), ("timing/sleep", 2)])

    def test_an_elapsed_value_bound_earlier_is_still_caught(self) -> None:
        source = "fn t() {\n    let took = start.elapsed();\n    assert!(\n        took < PROMPTLY,\n    );\n}\n"
        self.assertEqual(rules(TEST_FILE, source), [("timing/elapsed-assert", 3)])

    def test_a_deadline_of_a_second_or_more_passes(self) -> None:
        self.assertEqual(rules(TEST_FILE, "timeout(Duration::from_millis(10_000), rx)\n"), [])


class ScopeTests(unittest.TestCase):
    def test_product_code_is_scanned_only_inside_cfg_test_modules(self) -> None:
        source = (
            "fn product() { std::thread::sleep(BACKOFF); }\n"
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    fn t() { std::thread::sleep(D); }\n"
            "}\n"
        )
        self.assertEqual(rules("crates/x/src/thing.rs", source), [("timing/sleep", 4)])

    def test_strings_and_comments_are_not_code(self) -> None:
        source = 'fn t() {\n    let s = "thread::sleep(x)"; // sleep(y)\n    run(r#"sleep(1)"#);\n}\n'
        self.assertEqual(rules(TEST_FILE, source), [])


if __name__ == "__main__":
    unittest.main()
