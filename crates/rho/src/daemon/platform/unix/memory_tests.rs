use std::ffi::OsStr;

use super::threshold_set_by_environment;

// Covers: a mmap threshold the daemon's environment sets, by glibc's
// variable or its tunables, is the person's choice, so the daemon must not
// replace it; any other environment leaves it to the daemon.
// Owner: daemon memory (glibc), which decides whether the daemon sets it.
#[test]
fn only_an_environment_that_sets_the_mmap_threshold_keeps_the_daemon_from_setting_it() {
    for (case, variable, tunables, expected) in [
        ("neither", None, None, false),
        ("the variable", Some("65536"), None, true),
        (
            "a tunable",
            None,
            Some("glibc.malloc.mmap_threshold=65536"),
            true,
        ),
        (
            "a tunable among others",
            None,
            Some("glibc.malloc.arena_max=2:glibc.malloc.mmap_threshold=65536"),
            true,
        ),
        (
            "other tunables only",
            None,
            Some("glibc.malloc.arena_max=2:glibc.malloc.trim_threshold=65536"),
            false,
        ),
    ] {
        assert_eq!(
            threshold_set_by_environment(variable.map(OsStr::new), tunables.map(OsStr::new)),
            expected,
            "{case}"
        );
    }
}
