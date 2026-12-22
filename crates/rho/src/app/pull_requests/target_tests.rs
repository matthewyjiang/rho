use pretty_assertions::assert_eq;

use super::*;

fn named(owner: &str, name: &str, number: u32, url: &str) -> Named {
    Named {
        pr: PrId {
            repo: repo(owner, name),
            number,
        },
        url: url.to_owned(),
    }
}

fn repo(owner: &str, name: &str) -> RepoId {
    RepoId {
        host: "git.example.com".to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

// Covers: the URLs the forges people connect show name a pull request, on
// any of its tabs and with an owner that holds `/`, and keep their form less
// a user, query or fragment, which may hold a token; so does the form a
// shorthand's link has. An issue's URL, or a repository named as such a
// word, names none, and neither does one no client may open.
// Owner: PR service
#[test]
fn an_adapter_host_url_names_a_pull_request() {
    let cases = [
        (
            "https://git.example.com/team/app/pulls/12",
            Some(("team", "app", "https://git.example.com/team/app/pulls/12")),
        ),
        (
            "http://me:t0ken@Git.Example.com:3000/team/app/pulls/12/files?token=x#diff",
            Some((
                "team",
                "app",
                "http://Git.Example.com:3000/team/app/pulls/12/files",
            )),
        ),
        (
            "https://git.example.com/a/b/app/-/merge_requests/12",
            Some((
                "a/b",
                "app",
                "https://git.example.com/a/b/app/-/merge_requests/12",
            )),
        ),
        (
            "https://git.example.com/team/app/pull-requests/12",
            Some((
                "team",
                "app",
                "https://git.example.com/team/app/pull-requests/12",
            )),
        ),
        (
            "https://git.example.com/team/pull/pull/12",
            Some(("team", "pull", "https://git.example.com/team/pull/pull/12")),
        ),
        (
            "https://git.example.com/a/b/app#12",
            Some(("a/b", "app", "https://git.example.com/a/b/app#12")),
        ),
        ("https://git.example.com/team/app/issues/12", None),
        ("https://git.example.com/team/pull/12", None),
        ("https://git.example.com/team/app/pulls", None),
        ("https://git.example.com/team/app/pulls/0", None),
        ("https://git.example.com/app#12", None),
        (
            "javascript://git.example.com/%0aalert(1)/app/pulls/12",
            None,
        ),
        ("https://git.example.com/team/a\npp/pulls/12", None),
        ("https://git.example.com/team/a\npp#12", None),
    ];
    for (text, expected) in cases {
        let expected = expected.map(|(owner, name, url)| named(owner, name, 12, url));
        assert_eq!(adapter_url(text), expected, "{text}");
    }
}

// Covers: in a workspace of an adapter's host, a number alone names a pull
// request of its repository, and `owner/name#N` one of that host, not of
// github.com, whose owner may hold `/`.
// Owner: PR service
#[test]
fn a_shorthand_is_read_on_the_workspaces_host() {
    let origin = repo("a/b", "app");
    let own = "https://git.example.com/a/b/app#12";
    let other = "https://git.example.com/c/d/lib#12";
    let cases = [
        ("#12", Some(named("a/b", "app", 12, own))),
        ("12", Some(named("a/b", "app", 12, own))),
        ("c/d/lib#12", Some(named("c/d", "lib", 12, other))),
        ("lib#12", None),
        ("c/d/lib", None),
        ("#0", None),
        ("c/li\nb#12", None),
    ];
    for (text, expected) in cases {
        assert_eq!(shorthand(text, &origin), expected, "{text}");
    }
}
