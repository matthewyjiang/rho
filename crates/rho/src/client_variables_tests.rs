use pretty_assertions::assert_eq;

use super::ClientVariables;

fn variables(pairs: &[(&str, &str)]) -> ClientVariables {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

// Covers: a client's variable is found, replaced and removed under any case
// of its name on Windows, which ignores case in names, as a child started
// there sees it, and under its exact name alone elsewhere. A child is still
// given each variable under the name the client sent.
// Owner: unit (client variables)
#[test]
fn names_match_as_this_os_matches_them() {
    let mut sent = variables(&[
        ("Path", r"C:\agy\bin"),
        ("rho_session_depth", "1"),
        ("HOME", "/home/me"),
    ]);
    let found = ["Path", "PATH", "HOME"].map(|name| sent.get(name).map(str::to_owned));
    sent.insert("RHO_SESSION_DEPTH".to_owned(), "2".to_owned());
    sent.remove("PATH");
    let given: Vec<_> = sent.iter().collect();

    let path = Some(r"C:\agy\bin".to_owned());
    let home = Some("/home/me".to_owned());
    let windows = cfg!(windows);
    assert_eq!(
        (found, given),
        if windows {
            (
                [path.clone(), path, home],
                vec![("HOME", "/home/me"), ("RHO_SESSION_DEPTH", "2")],
            )
        } else {
            (
                [path, None, home],
                vec![
                    ("HOME", "/home/me"),
                    ("Path", r"C:\agy\bin"),
                    ("RHO_SESSION_DEPTH", "2"),
                    ("rho_session_depth", "1"),
                ],
            )
        }
    );
    // Two names Windows takes for one, which only a client of another
    // system can send: a child there sees the later's value.
    let both = variables(&[("PATH", "first"), ("Path", "later")]);
    assert_eq!(
        both.get("PATH"),
        Some(if windows { "later" } else { "first" })
    );
}
