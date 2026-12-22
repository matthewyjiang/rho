use pretty_assertions::assert_eq;

use super::{AdapterConfig, ForgeConfig, ForgeHost, ForgeProgram, ForgesConfig};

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

/// `[forges]` as `text` holds it.
fn forges(text: &str) -> Result<ForgesConfig, String> {
    toml_edit::de::from_str(text).map_err(|error| error.to_string())
}

// Covers: an entry has a `gh` or an adapter's `command`, never both or
// neither, and its variables only with a `command`; an adapter's program
// follows the rules of `gh`'s; github.com takes no adapter; and what is
// refused fails the load, a mistyped key included.
// Owner: config forges
#[test]
fn an_entry_is_a_gh_or_an_adapter() {
    let read = forges(
        r#""a.example" = { gh = "gh-work" }
"b.example" = { command = ["~/bin/gitea", "--url", "https://b.example"], env_from_env = { TOKEN = "B_TOKEN" } }"#,
    )
    .unwrap();
    let adapter = AdapterConfig {
        program: ForgeProgram::InHome("bin/gitea".into()),
        args: vec!["--url".to_owned(), "https://b.example".to_owned()],
        env_from_env: [("TOKEN".to_owned(), "B_TOKEN".to_owned())].into(),
    };
    assert_eq!(
        read.iter().collect::<Vec<_>>(),
        [
            (
                "a.example",
                &ForgeConfig::Gh(ForgeProgram::Named("gh-work".to_owned()))
            ),
            ("b.example", &ForgeConfig::Adapter(adapter)),
        ]
    );

    for entry in [
        r#""a.example" = {}"#,
        r#""a.example" = { gh = "gh", command = ["gitea"] }"#,
        r#""a.example" = { gh = "gh", env_from_env = { TOKEN = "TOKEN" } }"#,
        r#""a.example" = { command = [] }"#,
        r#""a.example" = { command = ["./gitea"] }"#,
        r#""a.example" = { command = ["gitea"], env_from_env = { "NOT=ANAME" = "TOKEN" } }"#,
        r#""a.example" = { command = ["gitea"], env = { TOKEN = "t0ken" } }"#,
        r#""github.com" = { command = ["gitea"] }"#,
    ] {
        assert!(forges(entry).is_err(), "{entry}");
    }
}
