from __future__ import annotations

import contextlib
import io
import tempfile
import unittest
from pathlib import Path

from scripts.check_test_timing import (
    check_source,
    check_text,
    load_sources,
    main,
    own_scope,
    parse_source,
    unscanned_tests,
)

TEST_FILE = "crates/x/src/thing_tests.rs"


def rules(path: str, source: str) -> list[tuple[str, int]]:
    return [(f.rule, f.line) for f in check_text(path, source)]


def flagged_files(files: dict[str, str]) -> list[str]:
    """Files with findings once `files` are written to a temp repo and their modules followed."""
    with tempfile.TemporaryDirectory(prefix="rho-td-") as root:
        for name, text in files.items():
            (Path(root) / name).parent.mkdir(parents=True, exist_ok=True)
            (Path(root) / name).write_text(text)
        sources = load_sources(list(files), Path(root))
    return sorted(path for path, source in sources.items() if check_source(source, source.scope))


class RuleTests(unittest.TestCase):
    def test_each_rule_flags_and_its_marker_exempts(self) -> None:
        cases = [
            ("timing/sleep", "tokio::time::sleep(Duration::from_millis(50)).await;"),
            ("timing/elapsed-assert", "assert!(started.elapsed() < Duration::from_secs(2));"),
            ("timing/elapsed-assert", "assert!(Instant::now() < deadline);"),
            ("timing/short-deadline", "timeout(Duration::from_millis(200), rx).await;"),
            ("timing/short-deadline", "Step::WaitQuiet { quiet_for: SETTLE, timeout: T },"),
            ("timing/short-deadline", "h.wait_for_text(t, WaitTimeout::millis(200, \"x\"));"),
            ("timing/short-deadline", "WaitTimeout::new(Duration::from_millis(100), \"x\")"),
        ]
        for rule, line in cases:
            with self.subTest(line=line):
                self.assertEqual(rules(TEST_FILE, f"fn t() {{\n    {line}\n}}\n"), [(rule, 2)])
                exempt = f"fn t() {{\n    // timing-ok: poll interval of a tripwire helper\n    {line}\n}}\n"
                self.assertEqual(rules(TEST_FILE, exempt), [])

    def test_a_long_wait_timeout_passes(self) -> None:
        self.assertEqual(rules(TEST_FILE, "WaitTimeout::millis(5_000, \"x\")\n"), [])

    def test_only_an_assertions_condition_is_read(self) -> None:
        cases = [
            ('assert!(done, "took {:?}", t.elapsed());\n', []),
            ('assert_eq!(a, b, "took {:?}", t.elapsed());\n', []),
            ('assert_eq!(t.elapsed(), IDLE, "idle");\n', [("timing/elapsed-assert", 1)]),
        ]
        for source, expected in cases:
            with self.subTest(source=source):
                self.assertEqual(rules(TEST_FILE, source), expected)

    def test_method_sleeps_and_timer_imports_are_not_real_sleeps(self) -> None:
        source = "use async_io::Timer;\nfn t() {\n    clock.sleep(D);\n}\n"
        self.assertEqual(rules(TEST_FILE, source), [])

    def test_a_paused_clock_test_may_sleep_and_assert_elapsed(self) -> None:
        body = "async fn t() {\n    tokio::time::sleep(D).await;\n    assert_eq!(s.elapsed(), D);\n}\n"
        self.assertEqual(rules(TEST_FILE, "#[tokio::test(start_paused = true)]\n" + body), [])
        self.assertEqual(
            rules(TEST_FILE, "#[tokio::test]\n" + body),
            [("timing/sleep", 3), ("timing/elapsed-assert", 4)],
        )

    def test_the_paused_clock_exemption_covers_only_the_paused_fn(self) -> None:
        paused = "#[tokio::test(start_paused = true)]"
        cases = [
            (f"{paused} async fn a() {{}}\n#[tokio::test]\nasync fn b() {{\n    tokio::time::sleep(D).await;\n}}\n", [("timing/sleep", 4)]),
            (f"{paused}\nasync fn a() {{}}\nconst fn c() {{}}\nfn d() {{ tokio::time::sleep(D); }}\n", [("timing/sleep", 4)]),
            (f"{paused}\nasync fn a() {{\n    std::thread::sleep(D);\n}}\n", [("timing/sleep", 3)]),
            (
                f"use std::time::Instant;\n{paused}\nasync fn a() {{\n    assert!(s.elapsed() < D);\n}}\n",
                [("timing/elapsed-assert", 4)],
            ),
        ]
        for source, expected in cases:
            with self.subTest(source=source):
                self.assertEqual(rules(TEST_FILE, source), expected)

    def test_duration_since_in_a_condition_is_caught(self) -> None:
        source = "assert!(Instant::now().duration_since(start) < X);\n"
        self.assertEqual(rules(TEST_FILE, source), [("timing/elapsed-assert", 1)])

    def test_a_marker_inside_a_string_exempts_nothing(self) -> None:
        source = 'fn t() {\n    thread::sleep(D); let s = "// timing-ok: not a comment";\n}\n'
        self.assertEqual(rules(TEST_FILE, source), [("timing/sleep", 2)])

    def test_a_marker_without_a_reason_is_an_error_and_exempts_nothing(self) -> None:
        source = "fn t() {\n    thread::sleep(D); // timing-ok:\n}\n"
        self.assertEqual(rules(TEST_FILE, source), [("timing/marker", 2), ("timing/sleep", 2)])

    def test_an_elapsed_value_bound_earlier_is_still_caught(self) -> None:
        source = "fn t() {\n    let took = start.elapsed();\n    assert!(\n        took < PROMPTLY,\n    );\n}\n"
        self.assertEqual(rules(TEST_FILE, source), [("timing/elapsed-assert", 3)])

    def test_now_matches_only_the_real_clock_types(self) -> None:
        self.assertEqual(rules(TEST_FILE, "assert!(FakeInstant::now() < deadline);\n"), [])

    def test_a_deadline_of_a_second_or_more_passes(self) -> None:
        self.assertEqual(rules(TEST_FILE, "timeout(Duration::from_millis(10_000), rx)\n"), [])

    def test_short_deadline_reads_only_the_first_argument_of_a_call(self) -> None:
        cases = [
            ("timeout(\n    Duration::from_millis(200u64),\n    rx,\n)\n", [("timing/short-deadline", 1)]),
            ("timeout(TRIPWIRE, wait(Duration::from_millis(5)))\n", []),
            ("timeout(Duration::from_micros(5_000_000), rx)\n", []),
            ("timeout(Duration::from_micros(500), rx)\n", [("timing/short-deadline", 1)]),
            ("timeout(Duration::from_secs_f64(0.5), rx)\n", [("timing/short-deadline", 1)]),
            ("timeout(Duration::from_millis(500) * 4, rx)\n", []),
            ("let d = client.timeout();\n", []),
            ("fut.timeout(Duration::from_millis(100)).await;\n", [("timing/short-deadline", 1)]),
            (
                "const T: Duration = Duration::from_millis(100);\nfn t() { timeout(T, rx); }\n",
                [("timing/short-deadline", 2)],
            ),
            ("fn timeout(d: Duration) { run(Duration::from_millis(5)) }\n", []),
        ]
        for source, expected in cases:
            with self.subTest(source=source):
                self.assertEqual(rules(TEST_FILE, source), expected)

    def test_elapsed_names_come_from_plain_lets_in_the_same_function(self) -> None:
        cases = [
            "fn t() {\n    if let Some(took) = start.elapsed().checked_sub(D) {}\n    assert!(took > X);\n}\n",
            "fn a() {\n    let took = start.elapsed();\n}\nfn b() {\n    assert!(took > X);\n}\n",
        ]
        for source in cases:
            with self.subTest(source=source):
                self.assertEqual(rules(TEST_FILE, source), [])

    def test_a_bare_sleep_after_a_use_is_caught(self) -> None:
        source = "use tokio::time::sleep;\nfn t() {\n    sleep(D);\n}\n"
        self.assertEqual(rules(TEST_FILE, source), [("timing/sleep", 3)])


class MarkerPlacementTests(unittest.TestCase):
    def test_a_marker_needs_its_colon(self) -> None:
        source = "fn t() {\n    // timing-ok markers are explained elsewhere\n    thread::sleep(D);\n}\n"
        self.assertEqual(rules(TEST_FILE, source), [("timing/sleep", 3)])

    def test_a_marker_above_exempts_only_from_a_comment_only_line(self) -> None:
        source = "fn t() {\n    a(); // timing-ok: a reason\n    thread::sleep(D);\n}\n"
        self.assertEqual(rules(TEST_FILE, source), [("timing/sleep", 3)])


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

    def test_braces_in_literals_do_not_end_a_test_module_early(self) -> None:
        source = (
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    const A: &str = \"}\"; const B: char = '}'; const C: &str = r#\"}\"#;\n"
            "    fn t() { std::thread::sleep(D); }\n"
            "}\n"
        )
        self.assertEqual(rules("crates/x/src/thing.rs", source), [("timing/sleep", 4)])

    def test_only_cfgs_that_require_test_count_as_test_code(self) -> None:
        cases = [
            ("#[cfg(all(unix, test))]", [("timing/sleep", 3)]),
            ("#[cfg(any(test, feature = \"x\"))]", []),
            ("#[cfg(not(test))]", []),
            ("#[cfg(all(\n    unix,\n    test,\n))]", [("timing/sleep", 6)]),
            ("#[cfg(test)]\n#[expect(\n    dead_code,\n    reason = \"a ] b\"\n)]", [("timing/sleep", 7)]),
            ("#[cfg(any(test, feature = \"test-support\"))]", [("timing/sleep", 3)]),
            ("#[cfg(feature = \"other\")]", []),
        ]
        for attr, expected in cases:
            with self.subTest(attr=attr):
                source = f"{attr}\nmod m {{\n    fn t() {{ thread::sleep(D); }}\n}}\n"
                self.assertEqual(rules("crates/x/src/thing.rs", source), expected)

    def test_a_cfg_test_module_declaration_is_followed_to_its_file(self) -> None:
        sleep = "fn f() { thread::sleep(D); }\n"
        files = {
            "crates/a/src/thing.rs": (
                "#[cfg(test)]\nmod a;\n"
                "#[cfg(test)]\nmod b;\n"
                "#[cfg(test)]\n#[path = \"elsewhere.rs\"]\nmod c;\n"
            ),
            "crates/a/src/thing/a.rs": sleep,
            "crates/a/src/thing/b/mod.rs": sleep,
            "crates/a/src/elsewhere.rs": sleep,
            "crates/a/tests/it.rs": "mod support;\n",
            "crates/a/tests/support/mod.rs": sleep,
        }
        self.assertEqual(
            flagged_files(files),
            [
                "crates/a/src/elsewhere.rs",
                "crates/a/src/thing/a.rs",
                "crates/a/src/thing/b/mod.rs",
                "crates/a/tests/support/mod.rs",
            ],
        )

    def test_a_missing_test_module_file_fails(self) -> None:
        with self.assertRaises(SystemExit):
            flagged_files({"crates/a/src/lib.rs": "#[cfg(test)]\nmod gone;\n"})

    def test_a_missing_path_fails(self) -> None:
        with self.assertRaises(SystemExit) as raised:
            main(["no/such/dir"])
        self.assertNotEqual(raised.exception.code, 0)

    def test_scanning_no_test_code_fails(self) -> None:
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(main([str(Path(__file__).parent)]), 1)

    def test_a_gated_module_is_found_after_tricky_product_code(self) -> None:
        gated = "#[cfg(test)]\nmod tests {\n    fn t() { thread::sleep(D); }\n}\n"
        cases = [
            "struct A { name: &'static str }\n",
            "const L: usize = 1 << 20;\n",
            "fn f() { cx.spawn(async move |cx| work(cx).await); }\n",
            "struct B { cb: fn(u8) -> u8, r#type: u8 }\n",
            "struct C {\n    #[cfg(test)]\n    probe: u8,\n}\n",
            "enum E {\n    #[cfg(test)]\n    Probe,\n}\n",
            "fn g(x: u8) -> u8 {\n    match x {\n        #[cfg(test)]\n        0 => 1,\n        _ => 2,\n    }\n}\n",
            "#[cfg(test)]\nmacro_rules! m {\n    () => {};\n}\n",
        ]
        for prefix in cases:
            with self.subTest(prefix=prefix):
                sleep_line = prefix.count("\n") + 3
                self.assertEqual(rules("crates/x/src/thing.rs", prefix + gated), [("timing/sleep", sleep_line)])

    def test_a_gated_field_variant_or_arm_leaves_the_next_impl_out_of_scope(self) -> None:
        source = (
            "struct C {\n    #[cfg(test)]\n    probe: u8,\n}\n"
            "enum E {\n    #[cfg(test)]\n    Probe,\n}\n"
            "impl C {\n    fn run(&self) { std::thread::sleep(BACKOFF); }\n}\n"
        )
        self.assertEqual(rules("crates/x/src/thing.rs", source), [])

    def test_a_bodiless_gated_declaration_leaves_the_next_item_out_of_scope(self) -> None:
        product = "fn product() {\n    thread::sleep(BACKOFF);\n}\n"
        cases = [
            "trait T {\n    #[cfg(test)]\n    fn applies(&self) -> u8;\n}\n",
            "extern \"C\" {\n    #[cfg(test)]\n    fn f();\n}\n",
            "struct S(\n    #[cfg(test)] fn(u8) -> u8,\n);\n",
        ]
        for prefix in cases:
            with self.subTest(prefix=prefix):
                self.assertEqual(rules("crates/x/src/thing.rs", prefix + product), [])

    def test_a_gated_macro_body_is_scanned(self) -> None:
        source = "#[cfg(test)]\nmacro_rules! wait {\n    () => { thread::sleep(D) };\n}\n"
        self.assertEqual(rules("crates/x/src/thing.rs", source), [("timing/sleep", 3)])

    def test_an_inner_cfg_test_makes_the_whole_file_test_code(self) -> None:
        source = "//! Helpers.\n#![cfg(test)]\nfn t() { thread::sleep(D); }\n"
        self.assertEqual(rules("crates/x/src/thing.rs", source), [("timing/sleep", 3)])

    def test_a_test_attribute_outside_the_scope_fails(self) -> None:
        source = parse_source("crates/x/src/a.rs", "fn p() {}\n#[test]\nfn t() {}\n")
        source.scope = own_scope(source)
        self.assertEqual(unscanned_tests({source.path: source}), ["crates/x/src/a.rs:2"])

    def test_module_files_follow_test_scope_within_the_crate(self) -> None:
        sleep = "fn f() { thread::sleep(D); }\n"
        files = {
            "crates/a/src/lib.rs": (
                "#[cfg(test)]\nmod t;\n#[path = \"both.rs\"]\nmod both;\n"
                "#[cfg(test)]\n#[path = \"both.rs\"]\nmod both_again;\n"
            ),
            "crates/a/src/t.rs": "mod inner;\n#[path = \"../../b/src/other.rs\"]\nmod other;\n" + sleep,
            "crates/a/src/t/inner.rs": sleep,
            "crates/a/src/both.rs": sleep,
            "crates/b/src/other.rs": sleep,
        }
        self.assertEqual(flagged_files(files), ["crates/a/src/t.rs", "crates/a/src/t/inner.rs"])

    def test_a_gated_fn_is_scanned_and_the_module_after_it_too(self) -> None:
        source = (
            "#[cfg(test)]\nfn png(x: [u8; 4]) {\n    thread::sleep(D);\n}\n"
            "fn product() { thread::sleep(BACKOFF); }\n"
            "#[cfg(test)]\nmod tests {\n    fn t() { thread::sleep(D); }\n}\n"
        )
        self.assertEqual(
            rules("crates/x/src/thing.rs", source), [("timing/sleep", 3), ("timing/sleep", 8)]
        )

    def test_strings_and_comments_are_not_code(self) -> None:
        source = 'fn t() {\n    let s = "thread::sleep(x)"; // sleep(y)\n    run(r#"sleep(1)"#);\n}\n'
        self.assertEqual(rules(TEST_FILE, source), [])


if __name__ == "__main__":
    unittest.main()
