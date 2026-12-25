use pretty_assertions::assert_eq;

use super::*;

// Covers: `env` output whose lines continue a value or name no variable,
// such as a function bash exports, reads as the variables alone, less one
// whose value is not UTF-8.
// Owner: user login.
#[test]
fn env_output_reads_as_its_variables() {
    let environment = parse_env(
        b"PATH=/bin\nSPANS=one\ntwo\nBASH_FUNC_f%%=() {  echo\n}\nBAD=a\n\xff\n_=/usr/bin/env\n",
    );

    let variables: Vec<_> = environment.iter().collect();
    assert_eq!(
        variables,
        [
            ("PATH", "/bin"),
            ("SPANS", "one\ntwo"),
            ("_", "/usr/bin/env")
        ]
    );
}

// Covers: a person's terminal or a person's trigger's check that names a
// session, since a command of that session started the daemon whose
// environment stands for the login
// Owner: user login.
#[test]
fn a_login_is_in_no_session() {
    let daemons = [
        ("PATH", "/bin"),
        ("RHO_SESSION_ID", "someone"),
        ("RHO_SESSION_DEPTH", "2"),
        ("RHO_SESSION_SCOPE", "scope"),
    ];
    let daemons = daemons.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let environment = outside_sessions(daemons.into_iter().collect());
    assert_eq!(environment.iter().collect::<Vec<_>>(), [("PATH", "/bin")]);
}

// Covers: the PATH `/etc/environment` gives a login, as pam_env reads it:
// the last PATH line, with `export`, a trailing comment and enclosing
// quotes, none for a file that sets none or an empty one.
// Owner: user login.
#[test]
fn environment_file_path_reads_as_pam_env_does() {
    let cases = [
        (
            "PATH=\"/usr/sbin:/usr/bin\"\nLANG=C\n",
            Some("/usr/sbin:/usr/bin"),
        ),
        ("export PATH='/opt/bin:/bin'", Some("/opt/bin:/bin")),
        ("PATH=/first\n  PATH=/second\n", Some("/second")),
        ("# PATH=/commented\nLANG=C\n", None),
        (
            "PATH=\"/usr/bin:/bin\" # set by the admin\n",
            Some("/usr/bin:/bin"),
        ),
        ("PATH=\"\"\n", None),
        ("", None),
    ];
    for (file, path) in cases {
        assert_eq!(environment_file_path(file).as_deref(), path, "{file:?}");
    }
}
