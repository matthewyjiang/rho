use std::path::Path;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::ServiceName;

// Covers: a sandbox's rho home, or any other than the account's normal one,
// must never install, change or remove the user's one service, whose
// manager is found by uid whatever `$HOME` says.
// Owner: rho's own service, which homes may have it.
#[test]
fn only_the_accounts_normal_rho_home_has_the_service() {
    let account = TempDir::new().unwrap();
    let other = TempDir::new().unwrap();
    for home in [&account, &other] {
        std::fs::create_dir(home.path().join(".rho")).unwrap();
    }
    std::fs::create_dir(account.path().join(".rho/nested")).unwrap();
    let without_rho = TempDir::new().unwrap();
    let real = |path: &Path| path.canonicalize().unwrap();
    let normal = real(&account.path().join(".rho"));
    let cases = [
        ("normal home", normal.clone(), Ok(account.path()), true),
        (
            "another home",
            real(&other.path().join(".rho")),
            Ok(account.path()),
            false,
        ),
        (
            "a home inside it",
            normal.join("nested"),
            Ok(account.path()),
            false,
        ),
        (
            "no normal home",
            normal.clone(),
            Ok(without_rho.path()),
            false,
        ),
        (
            "unknown account",
            normal,
            Err(anyhow::anyhow!("no account")),
            false,
        ),
    ];
    for (case, rho_home, account_home, allowed) in cases {
        let named = ServiceName::for_home(&rho_home, account_home.map(Path::to_owned));
        assert_eq!(named.is_ok(), allowed, "{case}: {named:?}");
    }
}

// Covers: a debug build, which every test runs, must not reach the service
// under its real name, nor any without a name the test chose.
// Owner: rho's own service, which builds may have it.
#[cfg(debug_assertions)]
#[test]
fn a_debug_build_has_only_a_service_named_for_a_test() {
    for (name, allowed) in [
        (None, false),
        (Some(""), false),
        (Some("rho"), false),
        (Some("rho-test-"), false),
        (Some("rho-test-/../rho"), false),
        (Some("rho-test-a1"), true),
    ] {
        assert_eq!(ServiceName::for_test(name).is_ok(), allowed, "{name:?}");
    }
}
