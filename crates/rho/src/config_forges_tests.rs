use pretty_assertions::assert_eq;

use super::{ForgeHost, ForgeProgram};

// Covers: an entry's key is a host as rho compares hosts, so one that could
// never match a pull request's, or that `gh` would read as an option, fails
// the load instead of doing nothing.
// Owner: config forges
#[test]
fn a_forge_is_named_by_its_host_alone_in_lowercase() {
    for host in ["github.com", "ghe.example.com", "git-1.corp", "localhost"] {
        assert_eq!(
            ForgeHost::try_from(host.to_owned()).map(String::from),
            Ok(host.to_owned())
        );
    }
    for host in [
        "",
        "GHE.example.com",
        "https://ghe.example.com",
        "ghe.example.com:8443",
        "ghe.example.com/acme",
        "me@ghe.example.com",
        "--hostname",
        "ghe.example.com.",
    ] {
        assert!(ForgeHost::try_from(host.to_owned()).is_err(), "{host:?}");
    }
}

// Covers: a program is never a path relative to a working directory, which
// would let a repository supply what the daemon runs.
// Owner: config forges
#[test]
fn a_forges_program_is_never_relative_to_a_working_directory() {
    let absolute = std::env::temp_dir().join("gh");
    for (program, expected) in [
        ("gh", ForgeProgram::Named("gh".into())),
        ("~/bin/gh", ForgeProgram::InHome("bin/gh".into())),
        (
            absolute.to_str().unwrap(),
            ForgeProgram::At(absolute.clone()),
        ),
    ] {
        assert_eq!(ForgeProgram::try_from(program.to_owned()), Ok(expected));
    }
    for program in [
        "", "./gh", "bin/gh", "../gh", "gh/", "~", "~/", "~me/gh", "gh;ls", "-gh",
    ] {
        assert!(
            ForgeProgram::try_from(program.to_owned()).is_err(),
            "{program:?}"
        );
    }
}
